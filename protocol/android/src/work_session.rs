//! Android Work session bridge over a live mutual-TLS 1.3 ALPN
//! `rubylight-work/1` connection (`nightjar_core::work_connection::connect`),
//! `WindowController`, `work_video`, `work_audio`, `work_input`,
//! `work_clipboard`, and `work_files`.
//!
//! Mirrors the handle-slab pattern in [`crate::workspaces`]: every session is
//! referenced from Java by an opaque monotonically assigned `i64` handle, never
//! a raw pointer or attachment token. Attaching as controller automatically
//! registers a live [`crate::workspaces::WorkspaceRegistration`] so
//! `WorkspacePanel` works without separate plumbing, and tearing down,
//! detaching, revoking, or closing immediately drops that registration along
//! with all held inputs, frames, audio, clipboard, and file transfers.

use std::collections::{BTreeMap, VecDeque};
use std::sync::{Arc, Mutex};
use std::time::Instant;

use jni::JNIEnv;
use jni::objects::{JByteArray, JClass, JLongArray, JShortArray, JString};
use jni::sys::{JNI_FALSE, jboolean, jfloat, jint, jlong, jstring};
use nightjar_core::http::native_api::workstation::{
    WorkstationCapabilities, rotated_switch_binding, valid_resume_binding,
};
use nightjar_core::http::{
    ClientIdentity, Evidence, HostCapabilities, HostClient, pem_decode_certificate,
};
use nightjar_core::video::FrameType;
use nightjar_core::work_audio::{
    Block as AudioBlock, Direction as AudioDirection, PLAYBACK_EXPIRY,
};
use nightjar_core::work_clipboard::{
    Access as ClipboardAccess, Error as ClipboardError, FileEntry as ClipboardFileEntry,
    Format as ClipboardFormat, Item as ClipboardItem, Revision as ClipboardRevision,
};
use nightjar_core::work_connection::{
    ActiveRoutes, Channels, ConnectError, Event as ChannelEvent, PendingDirectFile, Route, Service,
    WorkTlsConfig, connect as connect_work_channels, connect_transport,
};
use nightjar_core::work_files::{
    Direction as FileDirection, Error as FileError, File as WorkFile,
    Negotiation as FileNegotiation, Pending as FilePending, Transfer as FileTransfer,
    VerifiedUpload,
};
use nightjar_core::work_input::{
    PEN_BUTTON_MASK, PEN_FLAG_MASK, PEN_MAX_PRESSURE, PEN_MAX_TILT, PenSample,
};
use nightjar_core::work_picture::{NoPicture, PictureWatch};
use nightjar_core::work_video::{
    Error as VideoError, Front, LayoutRenewal, Negotiation as VideoNegotiation,
    Pending as VideoPending, Video as WorkVideo,
};
use nightjar_core::work_webauthn::{
    CancelReason as WebAuthnCancelReason, MAX_WEBAUTHN_PAYLOAD, Record as WebAuthnRecord,
};
use nightjar_core::workspaces::WorkspaceConnection;
use nightjar_policy::workstation::{
    AttachmentResponse, AttachmentResult, AudioDirection as PolicyAudioDirection, FrameStamp,
    InputId, LossReason, Phase, PresentationId, Role, Scope, WorkOffer,
    windows::{
        Incarnation, PointerAction, Rect, Surface, SurfaceFrame, SurfaceKey, SurfaceKind,
        SurfaceSnapshot, ViewSize, WindowAction, WindowController, WindowId,
    },
};
use serde::{Deserialize, Serialize};
use serde_json::json;

use crate::hosts::base64_encode;
use crate::native_api;
use crate::slab::{MutexSlab, lock};
use crate::workspaces::WorkspaceRegistration;

mod typing;
use typing::Typing;
pub use typing::TypingNote;

static SESSIONS: MutexSlab<WorkSessionState> = MutexSlab::new();

/// Bounded media drain caps so Java can only ever observe fresh workstation
/// media and the native slab never grows without limit.
// Group adjacent video fragments within a single JNI call. Release the session lock
// to let input and teardown run after a bounded burst, even on a busy connection.
const MAX_VIDEO_RECORDS_PER_POLL: usize = 16;
// Java reads up to 33 events before it drains the first picture, and opening a codec holds it
// back for longer. A full queue costs a new negotiation, so it has room for both.
const MAX_VIDEO_QUEUE_FRAMES: usize = 64;
const MAX_VIDEO_QUEUE_BYTES: usize = 24 * 1024 * 1024;
const MAX_SINGLE_VIDEO_FRAME_BYTES: usize = 8 * 1024 * 1024;
const MAX_AUDIO_QUEUE_BLOCKS: usize = 8;
const MAX_CLIPBOARD_IMAGE_SIDE: u32 = 16_384;
const MAX_CLIPBOARD_IMAGE_RGBA_BYTES: usize = 32 * 1024 * 1024;
const MAX_CLIPBOARD_FILE_OFFERS: usize = 16;
const CLIPBOARD_UPLOAD_DESTINATION_ID: u64 = 1;
const MAX_WEBAUTHN_RECORDS_PER_POLL: usize = 8;
const WEBAUTHN_VERSION_V1: u32 = 1;
const MAX_FILE_PREPARATIONS: usize = 64;
const MAX_CANCELLED_FILE_PREPARATIONS: usize = 64;
const MAX_PENDING_FILE_CANCELS: usize = 64;

fn wipe_bytes(bytes: &mut [u8]) {
    // SAFETY: every bit pattern of the initialized byte slice is a valid u64. The
    // disjoint middle is naturally aligned and the two ends retain their byte type.
    let (head, words, tail) = unsafe { bytes.align_to_mut::<u64>() };
    for byte in head.iter_mut().chain(tail) {
        // SAFETY: the unique references cover valid, aligned destinations. Volatile
        // stores keep the compiler from eliding erasure before the allocation is freed.
        unsafe { std::ptr::write_volatile(byte, 0) };
    }
    for word in words {
        // SAFETY: align_to_mut returned aligned, writable words inside the same slice.
        unsafe { std::ptr::write_volatile(word, 0) };
    }
}

fn wipe_audio(samples: &mut [i16]) {
    for sample in samples.iter_mut() {
        unsafe { std::ptr::write_volatile(sample, 0) };
    }
}

/// One encoded video access unit queued for Android's `MediaCodec` drain.
struct QueuedVideoFrame {
    surface: SurfaceKeyDto,
    codec: u8,
    width: u32,
    height: u32,
    /// The window's own size on the PC, width first. In another shape it has bars in the frame.
    window_size: (u32, u32),
    timestamp_us: u64,
    idr: bool,
    revision: u64,
    frame_number: u32,
    bytes: Vec<u8>,
}

impl Drop for QueuedVideoFrame {
    fn drop(&mut self) {
        wipe_bytes(&mut self.bytes);
    }
}

/// One 5 ms stereo playback block queued for Android's `AudioTrack` drain,
/// retaining the local first-byte observation time for freshness checks.
struct QueuedAudioBlock {
    received_at: Instant,
    samples: Vec<i16>,
}

impl Drop for QueuedAudioBlock {
    fn drop(&mut self) {
        wipe_audio(&mut self.samples);
    }
}

/// One incoming authenticated RGBA clipboard image queued for Java's clipboard bridge.
struct QueuedClipboardImage {
    revision: u64,
    width: u32,
    height: u32,
    rgba: Vec<u8>,
}

impl Drop for QueuedClipboardImage {
    fn drop(&mut self) {
        wipe_bytes(&mut self.rgba);
    }
}

/// Non-secret echo fingerprint of an image this device copied to the host.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct ClipboardImageEcho {
    width: u32,
    height: u32,
    hash: u64,
}

fn image_echo_hash(width: u32, height: u32, rgba: &[u8]) -> u64 {
    let mut hash = 0xcbf2_9ce4_8422_2325u64;
    for byte in width
        .to_le_bytes()
        .into_iter()
        .chain(height.to_le_bytes())
        .chain(rgba.iter().copied())
    {
        hash ^= u64::from(byte);
        hash = hash.wrapping_mul(0x0100_0000_01b3);
    }
    hash
}

/// Metadata for one queued incoming clipboard image; bytes are drained separately.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ClipboardImageMetaDto {
    pub revision: u64,
    pub width: u32,
    pub height: u32,
    pub length: usize,
}

/// One display-only clipboard file entry offered over `RWCB` for explicit `RWBN` kind `7` consent.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ClipboardFileEntryDto {
    pub share: u64,
    pub source: u64,
    pub version: u64,
    pub size: u64,
    pub sha256: String,
    pub name: String,
}

/// One incoming clipboard file offer queued until Android explicitly accepts or ignores it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ClipboardFileOfferDto {
    pub revision: u64,
    pub entries: Vec<ClipboardFileEntryDto>,
}

/// One file-transfer progress or state event sent to Java. Contents paths never travel to
/// Java through this queue except the staging path Java supplied itself.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct FileEventDto {
    pub id: u64,
    pub name: String,
    pub direction: String,
    pub state: String,
    pub bytes_done: u64,
    pub total_bytes: u64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub message: Option<String>,
}

/// What a transfer is waiting for on the live Work connection.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ManagedFilePhase {
    Negotiating,
    Downloading,
    Uploading,
    AwaitingAck,
    Finishing,
    AwaitingCommit,
    Resumable,
    Done,
    Failed,
    Cancelled,
}

impl ManagedFilePhase {
    fn is_active(self) -> bool {
        matches!(
            self,
            Self::Negotiating
                | Self::Downloading
                | Self::Uploading
                | Self::AwaitingAck
                | Self::Finishing
                | Self::AwaitingCommit
        )
    }
}

struct ManagedFile {
    id: u64,
    name: String,
    direction: FileDirection,
    file: WorkFile,
    transfer: Option<FileTransfer>,
    stream: Option<[u8; 16]>,
    committed_file: Option<std::fs::File>,
    phase: ManagedFilePhase,
    bytes_done: u64,
}

#[derive(Default)]
struct FilePreparation {
    prepared_upload: Option<(WorkFile, PreparedStagingFile)>,
}

impl ManagedFile {
    fn direction_str(&self) -> &'static str {
        match self.direction {
            FileDirection::Download => "download",
            FileDirection::Upload => "upload",
        }
    }

    fn event(&self, state: &str, message: Option<String>) -> FileEventDto {
        FileEventDto {
            id: self.id,
            name: self.name.clone(),
            direction: self.direction_str().to_owned(),
            state: state.to_owned(),
            bytes_done: self.bytes_done,
            total_bytes: self.file.size,
            message,
        }
    }
}

enum PendingFileKind {
    Direct(PendingDirectFile),
    Resume(PendingDirectFile),
    Clipboard(FileNegotiation),
}

struct PendingFileReply {
    id: u64,
    kind: PendingFileKind,
    cancelled: bool,
    old_stream: Option<[u8; 16]>,
}

struct PendingVideoReply {
    negotiation: VideoNegotiation,
    // Local to Android. Automatic renewals and keyframes never answer a presentation switch.
    presentation_request: Option<u64>,
    workspace: bool,
    /// Workspace video was asked for, even if this is the standard request after a refusal.
    wanted_workspace: bool,
    expected_kind: u8,
    fallback_to_standard: bool,
}

/// Connection parameters retained in memory only to reconnect the same Work session after a
/// transient network loss without dropping paused resumable file bindings.
#[derive(Clone)]
struct ReconnectBase {
    address: String,
    http_port: u16,
    https_port: u16,
    pinned_host_cert_der: Vec<u8>,
    identity: ClientIdentity,
    workspaces_offered: bool,
}

/// What a reconnect takes along to dial the host while its session is unlocked.
struct ReconnectDial {
    base: ReconnectBase,
    config: WorkTlsConfig,
    controller: Arc<Mutex<WindowController>>,
    stamp: FrameStamp,
    continuous: bool,
}

/// One pending host WebAuthn ceremony (sanitized CTAP2 bytes only).
/// CBOR bytes are wiped on drop and never appear in Debug/error output.
struct PendingWebAuthn {
    ceremony_id: [u8; 16],
    rp_id: String,
    timeout_ms: u32,
    cbor: Vec<u8>,
}

impl Drop for PendingWebAuthn {
    fn drop(&mut self) {
        wipe_bytes(&mut self.cbor);
    }
}

impl std::fmt::Debug for PendingWebAuthn {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("PendingWebAuthn")
            .field("ceremony_id", &self.ceremony_id)
            .field("rp_id", &self.rp_id)
            .field("timeout_ms", &self.timeout_ms)
            .field("cbor_len", &self.cbor.len())
            .finish()
    }
}

#[derive(Clone, Copy)]
struct WebAuthnCancelNotice {
    ceremony_id: [u8; 16],
    reason: WebAuthnCancelReason,
}

fn webauthn_cancel_reason_str(reason: WebAuthnCancelReason) -> &'static str {
    match reason {
        WebAuthnCancelReason::UserCancelled => "user_cancelled",
        WebAuthnCancelReason::GrantRevoked => "grant_revoked",
        WebAuthnCancelReason::Disconnected => "disconnected",
        WebAuthnCancelReason::Timeout => "timeout",
        WebAuthnCancelReason::Busy => "busy",
        WebAuthnCancelReason::IsolationLost => "isolation_lost",
    }
}

fn webauthn_close_reason(reason: CloseReason) -> WebAuthnCancelReason {
    match reason {
        CloseReason::Revoked => WebAuthnCancelReason::GrantRevoked,
        CloseReason::IsolationLost => WebAuthnCancelReason::IsolationLost,
        CloseReason::Disconnect
        | CloseReason::Handoff
        | CloseReason::HostEnded
        | CloseReason::ConnectionLost => WebAuthnCancelReason::Disconnected,
    }
}

/// JSON projection for one pending WebAuthn request or host cancellation.
/// CBOR and ceremony IDs are base64; payload bytes are never logged.
#[derive(Clone, Serialize)]
pub struct WebAuthnPollDto {
    pub event: String,
    pub ceremony_id: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub rp_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub timeout_ms: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cbor_b64: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
}

impl std::fmt::Debug for WebAuthnPollDto {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("WebAuthnPollDto")
            .field("event", &self.event)
            .field("ceremony_id", &self.ceremony_id)
            .field("rp_id", &self.rp_id)
            .field("timeout_ms", &self.timeout_ms)
            .finish_non_exhaustive()
    }
}

fn parse_web_authn_ceremony_id(bytes: &[u8]) -> Result<[u8; 16], String> {
    let id: [u8; 16] = bytes
        .try_into()
        .map_err(|_| "invalid WebAuthn ceremony id".to_owned())?;
    if id == [0; 16] {
        return Err("invalid WebAuthn ceremony id".to_owned());
    }
    Ok(id)
}

/// Only the last projection of this handle. Surface geometry is immutable at a
/// given snapshot revision. Focus, grants and presentation can change independently.
struct SurfaceReply {
    header: SessionSnapshotDto,
    presented: u32,
    json: Arc<str>,
}

struct WorkSessionState {
    controller: Arc<Mutex<WindowController>>,
    stamp: FrameStamp,
    role: Role,
    resume_binding: Option<String>,
    scope_raw: String,
    ticket_token: String,
    clock_origin: std::time::Instant,
    channels: Option<Channels>,
    routes: ActiveRoutes,
    video: Option<WorkVideo>,
    video_revision: u64,
    video_workspace: bool,
    pending_video_reply: Option<PendingVideoReply>,
    last_decoded_revision: BTreeMap<SurfaceKey, u64>,
    presented_surfaces: BTreeMap<SurfaceKey, u64>,
    surface_reply: Option<SurfaceReply>,
    audio_playback_enabled: bool,
    audio_mic_enabled: bool,
    clipboard_access: ClipboardAccess,
    clipboard_revision: u64,
    clipboard_copy_pending: bool,
    last_clipboard_text: Option<String>,
    last_clipboard_image: Option<ClipboardImageEcho>,
    incoming_clipboard: Option<ClipboardTextDto>,
    incoming_clipboard_image: Option<QueuedClipboardImage>,
    incoming_clipboard_files: VecDeque<ClipboardFileOfferDto>,
    video_frames: VecDeque<QueuedVideoFrame>,
    video_bytes: usize,
    video_fragment_notified: bool,
    audio_blocks: VecDeque<QueuedAudioBlock>,
    keyframe_requested: bool,
    /// The host stopped a window or refused a layout, and only a new layout can bring the
    /// windows back.
    layout_wanted: bool,
    /// When to ask for it, and whether any window is left.
    layout_renewal: LayoutRenewal,
    /// The window whose pictures go to the decoder. Full desktop shows all it gets.
    front: Front,
    /// The host stopped the window in front.
    front_ended: bool,
    /// Whether the layout to ask for while no window is open is workspace video.
    wanted_workspace: bool,
    /// A window keeps failing and the player doesn't know yet.
    window_failing: bool,
    /// Says why no picture shows.
    picture: PictureWatch,
    typing: Typing,
    /// Goes to Java with the next poll.
    log: Vec<LogLine>,
    file_transfers: BTreeMap<u64, ManagedFile>,
    file_preparations: BTreeMap<u64, FilePreparation>,
    cancelled_file_preparations: VecDeque<u64>,
    pending_file_cancels: VecDeque<[u8; 16]>,
    queued_connection_lost: Option<PollProjection>,
    file_events: VecDeque<FileEventDto>,
    pending_file_reply: Option<PendingFileReply>,
    capabilities: WorkstationCapabilities,
    tablet_granted: bool,
    reconnect_base: Option<ReconnectBase>,
    workspace_registration: Option<WorkspaceRegistration>,
    web_authn_pending: Option<PendingWebAuthn>,
    web_authn_cancel: Option<WebAuthnCancelNotice>,
}

impl WorkSessionState {
    fn workspace_handle(&self) -> i64 {
        self.workspace_registration
            .as_ref()
            .map_or(0, WorkspaceRegistration::handle)
    }

    fn clear_media_queues(&mut self) {
        self.clear_video_queue();
        self.audio_blocks.clear();
        self.incoming_clipboard = None;
        self.incoming_clipboard_image = None;
        self.incoming_clipboard_files.clear();
        self.clipboard_copy_pending = false;
        self.keyframe_requested = false;
        self.layout_wanted = false;
        self.layout_renewal = LayoutRenewal::default();
        self.picture = PictureWatch::default();
    }

    fn clear_video_queue(&mut self) {
        self.video_fragment_notified = false;
        self.video_frames.clear();
        self.video_bytes = 0;
    }

    fn clear_video_presentation(&mut self) {
        self.video_fragment_notified = false;
        self.surface_reply = None;
        self.last_decoded_revision.clear();
        self.presented_surfaces.clear();
    }

    fn clear_audio_queue(&mut self) {
        self.audio_blocks.clear();
    }

    fn purge_stale_audio_blocks(&mut self, now: Instant) {
        self.audio_blocks
            .retain(|block| now.saturating_duration_since(block.received_at) < PLAYBACK_EXPIRY);
    }

    fn enqueue_audio_block_at(&mut self, samples: Vec<i16>, received_at: Instant) {
        let block = QueuedAudioBlock {
            received_at,
            samples,
        };
        if block.samples.is_empty() {
            return;
        }
        let now = Instant::now();
        if received_at > now || now.saturating_duration_since(received_at) >= PLAYBACK_EXPIRY {
            return;
        }
        self.purge_stale_audio_blocks(now);
        while self.audio_blocks.len() >= MAX_AUDIO_QUEUE_BLOCKS {
            if self.audio_blocks.pop_front().is_none() {
                break;
            }
        }
        self.audio_blocks.push_back(block);
    }

    #[cfg(test)]
    fn enqueue_audio_block(&mut self, samples: Vec<i16>) {
        self.enqueue_audio_block_at(samples, Instant::now());
    }

    fn clear_media_and_workspace(&mut self) {
        self.workspace_registration = None;
        self.audio_playback_enabled = false;
        self.audio_mic_enabled = false;
        self.clipboard_access = ClipboardAccess::default();
        self.last_clipboard_text = None;
        self.last_clipboard_image = None;
        self.clear_media_queues();
        self.clear_video_presentation();
        self.file_transfers.clear();
        self.file_preparations.clear();
        self.cancelled_file_preparations.clear();
        self.pending_file_cancels.clear();
        self.queued_connection_lost = None;
        self.file_events.clear();
        self.pending_file_reply = None;
        self.pending_video_reply = None;
        self.web_authn_pending = None;
        self.web_authn_cancel = None;
        self.video = None;
        self.routes.clear();
    }

    /// Drops the pending WebAuthn ceremony locally and stages a cancel notice
    /// for Java so any visible RP ID banner is dismissed immediately.
    fn abort_web_authn_local(&mut self, reason: WebAuthnCancelReason) {
        if let Some(pending) = self.web_authn_pending.take() {
            self.web_authn_cancel = Some(WebAuthnCancelNotice {
                ceremony_id: pending.ceremony_id,
                reason,
            });
        }
    }

    /// Best-effort `RWWA::Cancel` for the pending ceremony plus immediate local clear.
    fn cancel_web_authn(&mut self, reason: WebAuthnCancelReason, notify_java: bool) {
        let Some(pending) = self.web_authn_pending.take() else {
            return;
        };
        let route = self.routes.webauthn.clone();
        if let (Some(channels), Some(route)) = (self.channels.as_mut(), route) {
            let mut controller = lock(&self.controller);
            let _ =
                channels.send_webauthn_cancel(&mut controller, &route, pending.ceremony_id, reason);
        }
        if notify_java {
            self.web_authn_cancel = Some(WebAuthnCancelNotice {
                ceremony_id: pending.ceremony_id,
                reason,
            });
        }
    }

    fn teardown(&mut self, reason: CloseReason) -> CloseReport {
        // Drop the workspace registration BEFORE locking controller so `PANELS`
        // immediately stops serving Java callbacks.
        self.workspace_registration = None;
        let web_authn_cancel_reason = webauthn_close_reason(reason);
        let pending_web_authn = self.web_authn_pending.take();
        self.web_authn_cancel = None;
        let (released_count, phase) = {
            let mut controller = lock(&self.controller);
            let release = controller.emergency_release();
            controller.stop_audio(PolicyAudioDirection::Playback);
            controller.stop_audio(PolicyAudioDirection::Microphone);
            controller.stop_clipboard();
            controller.stop_files();
            self.video = None;
            if let Some(mut channels) = self.channels.take() {
                if let (Some(pending), Some(route)) =
                    (pending_web_authn.as_ref(), self.routes.webauthn.as_ref())
                {
                    let _ = channels.send_webauthn_cancel(
                        &mut controller,
                        route,
                        pending.ceremony_id,
                        web_authn_cancel_reason,
                    );
                }
                channels.close(&mut controller);
            }
            controller.stop_webauthn();
            match reason {
                CloseReason::Disconnect => {
                    let _ = controller.disconnect();
                }
                CloseReason::Handoff => {
                    let _ =
                        controller.handoff(self.stamp.generation, self.stamp.selection_revision);
                }
                CloseReason::HostEnded => {
                    let _ = controller.host_ended();
                }
                CloseReason::ConnectionLost => {
                    let _ = controller.connection_lost();
                }
                CloseReason::Revoked => {
                    let _ = controller.lose(LossReason::Revoked);
                }
                CloseReason::IsolationLost => {
                    let _ = controller.lose(LossReason::IsolationLost);
                }
            }
            (
                release.released.len(),
                phase_str(controller.session().phase()).to_owned(),
            )
        };
        self.audio_playback_enabled = false;
        self.audio_mic_enabled = false;
        self.clipboard_access = ClipboardAccess::default();
        self.last_clipboard_text = None;
        self.last_clipboard_image = None;
        self.clear_media_queues();
        self.clear_video_presentation();
        self.file_transfers.clear();
        self.file_events.clear();
        self.pending_file_reply = None;
        self.pending_video_reply = None;
        self.web_authn_cancel = None;
        self.routes.clear();
        CloseReport {
            closed: true,
            released_count,
            phase,
        }
    }

    fn monotonic_us(&self) -> u64 {
        self.clock_origin
            .elapsed()
            .as_micros()
            .min(u128::from(u64::MAX)) as u64
    }

    /// Feeds one authenticated Work video payload into the attached receiver
    /// and queues any completed picture into the bounded Java drain queue.
    fn feed_video(
        &mut self,
        key: SurfaceKey,
        packet: &[u8],
        now_us: u64,
    ) -> Result<VideoFeedProjection, String> {
        let Some(video) = self.video.as_mut() else {
            return Err("Work video is not attached".to_owned());
        };
        let received = {
            let controller = lock(&self.controller);
            video
                .receive(&controller, key, packet, now_us)
                .map_err(|err| format!("work video receive failed: {err:?}"))?
        };
        if received.ended {
            self.note_ended_window(key, Instant::now());
            return Ok(VideoFeedProjection {
                queued: false,
                request_keyframe: false,
            });
        }
        if !self.video_workspace && !self.front.shows(key) {
            // There is one decoder, and a picture of another window would restart it. When this
            // window comes to the front, a new layout starts it with a full picture.
            return Ok(VideoFeedProjection {
                queued: false,
                request_keyframe: false,
            });
        }
        let mut request_keyframe = received.request_keyframe;
        let mut queued = false;
        if let Some(picture) = received.picture {
            self.picture.arrived(Instant::now());
            let revision = picture.revision();
            let surface_key = picture.surface();
            let surface = SurfaceKeyDto::from(surface_key);
            let present = {
                let mut controller = lock(&self.controller);
                let frames = &mut self.video_frames;
                let total_bytes = &mut self.video_bytes;
                video.present(&mut controller, picture, |track, frame| {
                    let Some(codec) = codec_id(track.format) else {
                        return false;
                    };
                    // The whole picture as the encoder wrote it. Its buffers follow the packets, so
                    // one can begin in the middle of a slice and nothing belongs between them.
                    let bytes = frame.data().to_vec();
                    if bytes.is_empty() || bytes.len() > MAX_SINGLE_VIDEO_FRAME_BYTES {
                        return false;
                    }
                    let queued_frame = QueuedVideoFrame {
                        surface,
                        codec,
                        width: track.video_width,
                        height: track.video_height,
                        window_size: (track.width, track.height),
                        timestamp_us: frame.presentation_time_us,
                        idr: frame.frame_type == FrameType::Idr,
                        revision,
                        frame_number: frame.number,
                        bytes,
                    };
                    push_video_frame(frames, total_bytes, queued_frame)
                })
            };
            match present {
                Ok(()) => {
                    queued = true;
                    self.last_decoded_revision.insert(surface_key, revision);
                }
                Err(_) => {
                    request_keyframe = true;
                    queued = false;
                }
            }
        }
        if request_keyframe {
            self.clear_video_queue();
            self.keyframe_requested = true;
        }
        Ok(VideoFeedProjection {
            queued,
            request_keyframe,
        })
    }

    /// The host stopped a window because it closed, changed its size or can't be encoded.
    /// Only a new layout tells which.
    fn note_ended_window(&mut self, window: SurfaceKey, now: Instant) {
        let controller = lock(&self.controller);
        self.window_failing |= self.layout_renewal.window_ended(window, &controller, now);
        self.layout_wanted = true;
        self.front_ended |= self.video_workspace || self.front.shows(window);
        self.front.ended(window);
        drop(controller);
        self.picture_ended(window, now);
    }

    fn poll_projection(&mut self, event: &str, service: Option<String>) -> PollProjection {
        let now = Instant::now();
        // While Work is paused nobody polls.
        if let Some(why) = self.picture.overdue(now, true) {
            self.log_picture(true, why.line());
        }
        let controller = lock(&self.controller);
        let phase = phase_str(controller.session().phase()).to_owned();
        let old_layout_goes_on =
            self.picture.old_one_goes_on(now) && !self.layout_renewal.none_left(&controller);
        drop(controller);
        let (input_held_back, typing_note) = self.settle_typing(now);
        let one_of_several = self.video.is_some() && !self.video_workspace;
        let (window_shown, windows) =
            (self.front.position().filter(|_| one_of_several)).unwrap_or_default();
        PollProjection {
            event: event.to_owned(),
            service,
            phase,
            workspace_handle: self.workspace_handle(),
            request_keyframe: std::mem::take(&mut self.keyframe_requested),
            window_failing: std::mem::take(&mut self.window_failing),
            no_window: self.layout_renewal.no_window(),
            no_picture: self.picture.why().filter(|_| !old_layout_goes_on),
            log: std::mem::take(&mut self.log),
            windows,
            window_shown,
            video_workspace: self.video.is_some() && self.video_workspace,
            negotiation_pending: channel_negotiation_pending(self),
            presentation_request: None,
            input_held_back,
            typing_note,
        }
    }

    fn log_picture(&mut self, warning: bool, line: &str) {
        self.log.push(LogLine {
            warning,
            line: format!("Work: {line}"),
        });
    }

    fn dispatch_input_id(&mut self, id: InputId) -> Result<(), String> {
        let mut controller = lock(&self.controller);
        if let (Some(channels), Some(route)) = (self.channels.as_mut(), self.routes.input.as_ref())
        {
            channels
                .dispatch(&mut controller, route, id)
                .map_err(|err| format!("input dispatch failed: {err:?}"))
        } else {
            controller
                .dispatch(id)
                .map(|_| ())
                .map_err(|err| format!("local input dispatch failed: {err:?}"))
        }
    }

    fn snapshot_header(&self, controller: &WindowController) -> SessionSnapshotDto {
        SessionSnapshotDto {
            phase: phase_str(controller.session().phase()).to_owned(),
            role: role_str(self.role).to_owned(),
            generation: self.stamp.generation,
            revision: controller.snapshot().map_or(0, |snap| snap.revision),
            workspace_handle: self.workspace_handle(),
            focused: controller.focused().map(SurfaceKeyDto::from),
            held_input_count: controller.held_inputs().len(),
            channels_live: self.channels.is_some(),
            video_live: self.video.is_some(),
            video_workspace: self.video.is_some() && self.video_workspace,
            input_live: self.routes.input.is_some(),
            clipboard_live: self.routes.clipboard.is_some(),
            clipboard_files_read: self.routes.clipboard.is_some()
                && self.clipboard_access.files_read,
            clipboard_files_write: self.routes.clipboard.is_some()
                && self.clipboard_access.files_write,
            pending_video: self.pending_video_reply.is_some(),
            pending_file: self.pending_file_reply.is_some(),
            active_transfers: self.file_transfers.len(),
            surfaces: Vec::new(),
        }
    }

    fn project_surfaces(&self, controller: &WindowController) -> Vec<SurfaceDto> {
        controller.snapshot().map_or_else(Vec::new, |snap| {
            snap.surfaces
                .iter()
                .map(|s| SurfaceDto {
                    window: s.key.window.raw(),
                    incarnation: s.key.incarnation.raw(),
                    kind: surface_kind_str(s.kind).to_owned(),
                    parent: s.parent.map(SurfaceKeyDto::from),
                    modal: s.modal,
                    x: s.bounds.x,
                    y: s.bounds.y,
                    width: s.bounds.width,
                    height: s.bounds.height,
                    scale_pct: s.scale_pct,
                    focused: Some(s.key) == controller.focused(),
                    presented: self.presented_surfaces.contains_key(&s.key),
                })
                .collect()
        })
    }

    fn project_snapshot(&self) -> SessionSnapshotDto {
        let controller = lock(&self.controller);
        let mut snapshot = self.snapshot_header(&controller);
        snapshot.surfaces = self.project_surfaces(&controller);
        snapshot
    }

    fn surface_json(&mut self) -> Arc<str> {
        const _: () =
            assert!(nightjar_policy::workstation::windows::MAX_SURFACES <= u32::BITS as usize);
        let controller = lock(&self.controller);
        let header = self.snapshot_header(&controller);
        let presented = controller.snapshot().map_or(0, |snap| {
            snap.surfaces.iter().enumerate().fold(0, |mask, (i, s)| {
                mask | (u32::from(self.presented_surfaces.contains_key(&s.key)) << i)
            })
        });
        if let Some(reply) = &self.surface_reply
            && reply.header == header
            && reply.presented == presented
        {
            return reply.json.clone();
        }
        let mut snapshot = header.clone();
        snapshot.surfaces = self.project_surfaces(&controller);
        drop(controller);
        let json: Arc<str> = ok_json(Ok(snapshot)).into();
        self.surface_reply = Some(SurfaceReply {
            header,
            presented,
            json: json.clone(),
        });
        json
    }
}

impl Drop for WorkSessionState {
    fn drop(&mut self) {
        self.clear_media_and_workspace();
        if let Some(mut channels) = self.channels.take() {
            let mut controller = lock(&self.controller);
            channels.close(&mut controller);
        }
    }
}

/// Parameters required to open a live Android Work session handle.
pub struct OpenParams {
    pub address: String,
    pub http_port: u16,
    pub https_port: u16,
    pub work_port: u16,
    pub server_certificate_pem: String,
    pub unique_id: String,
    pub client_certificate_der: Vec<u8>,
    pub client_private_key_pkcs8: Vec<u8>,
    pub attachment_token: String,
    pub generation: u64,
    pub role: Role,
    pub scope: String,
    pub workspaces_offered: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct OpenReply {
    pub handle: i64,
    pub workspace_handle: i64,
    pub generation: u64,
    pub role: String,
    pub phase: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CloseReason {
    Disconnect,
    Handoff,
    HostEnded,
    ConnectionLost,
    Revoked,
    IsolationLost,
}

impl CloseReason {
    pub fn parse(raw: &str) -> Self {
        match raw.trim() {
            "handoff" => Self::Handoff,
            "host_ended" => Self::HostEnded,
            "connection_lost" => Self::ConnectionLost,
            "revoked" => Self::Revoked,
            "isolation_lost" => Self::IsolationLost,
            _ => Self::Disconnect,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct CloseReport {
    pub closed: bool,
    pub released_count: usize,
    pub phase: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SurfaceKeyDto {
    pub window: u64,
    pub incarnation: u64,
}

impl From<SurfaceKey> for SurfaceKeyDto {
    fn from(key: SurfaceKey) -> Self {
        Self {
            window: key.window.raw(),
            incarnation: key.incarnation.raw(),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SurfaceDto {
    pub window: u64,
    pub incarnation: u64,
    pub kind: String,
    pub parent: Option<SurfaceKeyDto>,
    pub modal: bool,
    pub x: i32,
    pub y: i32,
    pub width: u32,
    pub height: u32,
    pub scale_pct: u16,
    pub focused: bool,
    #[serde(default)]
    pub presented: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SessionSnapshotDto {
    pub phase: String,
    pub role: String,
    pub generation: u64,
    pub revision: u64,
    pub workspace_handle: i64,
    pub focused: Option<SurfaceKeyDto>,
    pub held_input_count: usize,
    pub channels_live: bool,
    #[serde(default)]
    pub video_live: bool,
    #[serde(default)]
    pub video_workspace: bool,
    #[serde(default)]
    pub input_live: bool,
    #[serde(default)]
    pub clipboard_live: bool,
    #[serde(default)]
    pub clipboard_files_read: bool,
    #[serde(default)]
    pub clipboard_files_write: bool,
    #[serde(default)]
    pub pending_video: bool,
    #[serde(default)]
    pub pending_file: bool,
    pub active_transfers: usize,
    pub surfaces: Vec<SurfaceDto>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReleaseProjection {
    pub released_count: usize,
    pub held_input_count: usize,
}

/// A line about Work for the app's own log, the one in the report that a person can share.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct LogLine {
    pub warning: bool,
    pub line: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PollProjection {
    pub event: String,
    pub service: Option<String>,
    pub phase: String,
    pub workspace_handle: i64,
    #[serde(default)]
    pub request_keyframe: bool,
    /// The host stopped a window again right after it came back. Reported once.
    #[serde(default)]
    pub window_failing: bool,
    /// Work goes on without a window. The next one that opens shows by itself.
    #[serde(default)]
    pub no_window: bool,
    /// Why no picture shows, or why the last one stands still, unless Work only has no window.
    #[serde(default)]
    pub no_picture: Option<NoPicture>,
    /// Each line once.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub log: Vec<LogLine>,
    /// How many windows are open, and which of them is shown, counted from 1. 0 without one.
    #[serde(default)]
    pub windows: usize,
    #[serde(default)]
    pub window_shown: usize,
    #[serde(default)]
    pub video_workspace: bool,
    #[serde(default)]
    pub negotiation_pending: bool,
    /// The Android request whose verified reply this poll consumed, never sent to the PC.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub presentation_request: Option<u64>,
    /// The PC refused or ended the window's input, and now isn't the time to ask for it again.
    #[serde(default)]
    pub input_held_back: bool,
    #[serde(default)]
    pub typing_note: Option<TypingNote>,
}

/// Metadata for one encoded access unit drained into an Android decoder buffer.
/// Bytes are copied into the caller's array and never serialized into JSON.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct VideoFrameMetaDto {
    pub window: u64,
    pub incarnation: u64,
    pub codec: String,
    pub width: u32,
    pub height: u32,
    pub timestamp_us: u64,
    pub idr: bool,
    pub revision: u64,
    pub frame_number: u32,
    pub length: usize,
}

/// Sample count and conservative remaining playout budget for one drained playback block.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct AudioDrainDto {
    pub samples: usize,
    pub remaining_ns: u64,
}

/// One incoming clipboard text item granted by the host; never logged.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ClipboardTextDto {
    pub revision: u64,
    pub text: String,
}

/// Result of feeding one authenticated Work video packet into the receiver.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct VideoFeedProjection {
    pub queued: bool,
    pub request_keyframe: bool,
}

#[derive(Clone, Copy, Debug)]
pub struct PointerInput {
    pub window_id: u64,
    pub incarnation: u64,
    pub view_width: u32,
    pub view_height: u32,
    pub x: f32,
    pub y: f32,
    pub action: PointerAction,
}

#[derive(Deserialize)]
struct SnapshotInput {
    revision: u64,
    #[serde(default)]
    focused: Option<SurfaceKeyDto>,
    #[serde(default)]
    present_frame_revision: Option<u64>,
    surfaces: Vec<SurfaceInput>,
}

#[derive(Deserialize)]
struct SurfaceInput {
    window: u64,
    incarnation: u64,
    kind: String,
    #[serde(default)]
    parent: Option<SurfaceKeyDto>,
    #[serde(default)]
    modal: bool,
    x: i32,
    y: i32,
    width: u32,
    height: u32,
    #[serde(default = "default_scale_pct")]
    scale_pct: u16,
}

fn default_scale_pct() -> u16 {
    100
}

#[derive(Deserialize)]
#[serde(tag = "op", rename_all = "snake_case")]
enum ChannelOp {
    BeginAudio {
        direction: String,
    },
    StopAudio {
        direction: String,
    },
    BeginClipboard {
        read: bool,
        write: bool,
        #[serde(default)]
        files_read: bool,
        #[serde(default)]
        files_write: bool,
        #[serde(default)]
        interleaved: bool,
    },
    StopClipboard,
    CopyText {
        text: String,
    },
    BeginInput {
        window: u64,
        incarnation: u64,
    },
    WindowAction {
        window: u64,
        incarnation: u64,
        action: String,
        #[serde(default)]
        width: u32,
        #[serde(default)]
        height: u32,
    },
    CancelTransfer {
        transfer_id: u64,
    },
    BeginVideo {
        #[serde(default)]
        workspace: bool,
        #[serde(default)]
        presentation_request: Option<u64>,
    },
    ConfirmVideoPresented {
        window: u64,
        incarnation: u64,
        revision: u64,
    },
    VideoSurfaceBlanked {
        #[serde(default)]
        window: u64,
        #[serde(default)]
        incarnation: u64,
    },
    StopVideo,
    RequestKeyframe,
    /// Show the next open window instead of the one on the screen.
    NextWindow,
    /// A window opened that isn't in the layout yet.
    FindWindow,
    /// The person tapped the window in use or came back to it.
    ChooseWindow,
    #[serde(rename = "begin_webauthn")]
    BeginWebAuthn,
    #[serde(rename = "stop_webauthn")]
    StopWebAuthn,
}

fn phase_str(phase: Phase) -> &'static str {
    match phase {
        Phase::Dormant => "dormant",
        Phase::Negotiated => "negotiated",
        Phase::Attaching => "attaching",
        Phase::Attached => "attached",
        Phase::Detached => "detached",
        Phase::Blocked => "blocked",
        Phase::Ended => "ended",
    }
}

fn role_str(role: Role) -> &'static str {
    match role {
        Role::Control => "control",
        Role::Viewer => "viewer",
    }
}

fn parse_role(raw: &str) -> Result<Role, String> {
    match raw.trim() {
        "control" => Ok(Role::Control),
        "viewer" => Ok(Role::Viewer),
        _ => Err("unsupported Work role".to_owned()),
    }
}

fn surface_kind_str(kind: SurfaceKind) -> &'static str {
    match kind {
        SurfaceKind::Monitor => "monitor",
        SurfaceKind::Application => "application",
        SurfaceKind::Dialog => "dialog",
    }
}

fn parse_surface_kind(raw: &str) -> Result<SurfaceKind, String> {
    match raw.trim() {
        "monitor" => Ok(SurfaceKind::Monitor),
        "application" => Ok(SurfaceKind::Application),
        "dialog" => Ok(SurfaceKind::Dialog),
        _ => Err("unsupported surface kind".to_owned()),
    }
}

fn service_str(service: Service) -> &'static str {
    match service {
        Service::Playback => "playback",
        Service::Microphone => "microphone",
        Service::Clipboard => "clipboard",
        Service::Input => "input",
        Service::WebAuthn => "webauthn",
    }
}

fn parse_presentation_id(scope: &str) -> u64 {
    if let Ok(parsed) = scope.trim().parse::<u64>()
        && parsed != 0
    {
        return parsed;
    }
    let mut hash = 0xcbf2_9ce4_8422_2325u64;
    for byte in scope.as_bytes() {
        hash ^= u64::from(*byte);
        hash = hash.wrapping_mul(0x0100_0000_01b3);
    }
    hash.max(1)
}

fn build_workspace_capabilities(workspaces_offered: bool) -> HostCapabilities {
    let evidence = Evidence {
        paired: true,
        native_api_version: 1,
        native_capabilities: true,
        view_permission: true,
        workstation_control_offered: true,
        workstation_workspaces_offered: workspaces_offered,
        ..Evidence::default()
    };
    HostCapabilities::from_evidence(evidence)
}

fn try_register_workspace(
    controller: &Arc<Mutex<WindowController>>,
    stamp: FrameStamp,
    params: &OpenParams,
    identity: Arc<ClientIdentity>,
    pinned_host_cert_der: &[u8],
) -> Option<WorkspaceRegistration> {
    if params.role != Role::Control || !params.workspaces_offered {
        return None;
    }
    let client = HostClient::new(&params.address, params.http_port.max(1), identity)
        .ok()?
        .with_https_port(params.https_port);
    client.pin_server_certificate_der(Some(pinned_host_cert_der.to_vec()));
    let caps = build_workspace_capabilities(true);
    let connection = WorkspaceConnection::bind(
        controller,
        stamp,
        &caps,
        &params.attachment_token,
        client,
        || {},
    )
    .ok()?;
    Some(WorkspaceRegistration::new(Arc::new(connection)))
}

/// Opens a live Android Work session backed by mutual-TLS 1.3 ALPN
/// `rubylight-work/1`, pins it into [`SESSIONS`], and automatically registers
/// a [`WorkspaceRegistration`] when attached as controller with workspace support.
#[cfg(test)]
pub fn open_session(params: OpenParams) -> Result<OpenReply, String> {
    open_session_with_binding(params, None)
}

/// Opens a session while retaining the ticket's optional private resume binding as a local
/// equality hint only. The binding is never serialized, logged or treated as a credential.
pub fn open_session_with_binding(
    params: OpenParams,
    resume_binding: Option<&str>,
) -> Result<OpenReply, String> {
    if params.work_port == 0 {
        return Err("Work TLS port must be nonzero".to_owned());
    }
    if params.generation == 0 {
        return Err("Work generation must be nonzero".to_owned());
    }
    let pinned_host_cert_der = pem_decode_certificate(&params.server_certificate_pem)
        .map_err(|err| format!("invalid pinned host certificate: {err}"))?;
    if pinned_host_cert_der.is_empty() {
        return Err("pinned host certificate is empty".to_owned());
    }
    let identity = ClientIdentity::from_der(
        params.unique_id.clone(),
        params.client_certificate_der.clone(),
        params.client_private_key_pkcs8.clone(),
    )
    .map_err(|err| format!("invalid client identity: {err}"))?;

    let scope = Scope {
        presentation: PresentationId::new(parse_presentation_id(&params.scope)),
        role: params.role,
    };
    let mut controller = WindowController::new();
    controller.negotiate(WorkOffer::Compatible);
    let begin = controller
        .begin_attach(scope)
        .map_err(|err| format!("work attach refused locally: {err:?}"))?;
    let accepted = controller
        .receive_attachment(AttachmentResponse {
            request: begin.request.request,
            selection_revision: begin.request.selection_revision,
            result: AttachmentResult::Affirmative {
                generation: params.generation,
                isolation_verified: true,
                scope,
            },
        })
        .map_err(|err| format!("work attachment rejected locally: {err:?}"))?;
    let stamp = FrameStamp {
        generation: accepted.generation,
        selection_revision: accepted.selection_revision,
        presentation: accepted.scope.presentation,
    };

    let tls_config = WorkTlsConfig::new(
        params.address.clone(),
        params.work_port,
        pinned_host_cert_der.clone(),
        identity.clone(),
        params.attachment_token.clone(),
        params.generation,
        params.role,
    );
    let channels = connect_work_channels(&tls_config, &controller, stamp)
        .map_err(|err| format!("Work TLS 1.3 connection failed: {err}"))?;

    let controller = Arc::new(Mutex::new(controller));
    let workspace_registration = try_register_workspace(
        &controller,
        stamp,
        &params,
        Arc::new(identity),
        &pinned_host_cert_der,
    );
    let workspace_handle = workspace_registration
        .as_ref()
        .map_or(0, WorkspaceRegistration::handle);
    let phase = phase_str(lock(&controller).session().phase()).to_owned();

    let scope_raw = params.scope.clone();
    let ticket_token = params.attachment_token.clone();
    let resume_binding = resume_binding.map(str::to_owned);
    let state = WorkSessionState {
        controller,
        stamp,
        role: params.role,
        resume_binding,
        scope_raw,
        ticket_token,
        clock_origin: std::time::Instant::now(),
        channels: Some(channels),
        routes: ActiveRoutes::default(),
        video: None,
        video_revision: 0,
        video_workspace: false,
        pending_video_reply: None,
        last_decoded_revision: BTreeMap::new(),
        presented_surfaces: BTreeMap::new(),
        surface_reply: None,
        audio_playback_enabled: false,
        audio_mic_enabled: false,
        clipboard_access: ClipboardAccess::default(),
        clipboard_revision: 1,
        clipboard_copy_pending: false,
        last_clipboard_text: None,
        last_clipboard_image: None,
        incoming_clipboard: None,
        incoming_clipboard_image: None,
        incoming_clipboard_files: VecDeque::new(),
        video_frames: VecDeque::new(),
        video_bytes: 0,
        video_fragment_notified: false,
        audio_blocks: VecDeque::new(),
        keyframe_requested: false,
        layout_wanted: false,
        layout_renewal: LayoutRenewal::default(),
        front: Front::default(),
        front_ended: false,
        wanted_workspace: false,
        window_failing: false,
        picture: PictureWatch::default(),
        typing: Typing::default(),
        log: Vec::new(),
        file_transfers: BTreeMap::new(),
        file_preparations: BTreeMap::new(),
        cancelled_file_preparations: VecDeque::new(),
        pending_file_cancels: VecDeque::new(),
        queued_connection_lost: None,
        file_events: VecDeque::new(),
        pending_file_reply: None,
        capabilities: WorkstationCapabilities::default(),
        tablet_granted: false,
        reconnect_base: Some(ReconnectBase {
            address: params.address.clone(),
            http_port: params.http_port,
            https_port: params.https_port,
            pinned_host_cert_der,
            identity: ClientIdentity::from_der(
                params.unique_id.clone(),
                params.client_certificate_der.clone(),
                params.client_private_key_pkcs8.clone(),
            )
            .map_err(|err| format!("invalid client identity: {err}"))?,
            workspaces_offered: params.workspaces_offered,
        }),
        workspace_registration,
        web_authn_pending: None,
        web_authn_cancel: None,
    };
    let handle = SESSIONS.insert(state);

    Ok(OpenReply {
        handle,
        workspace_handle,
        generation: stamp.generation,
        role: role_str(params.role).to_owned(),
        phase,
    })
}

/// Closes and removes a session handle from [`SESSIONS`], immediately releasing
/// all held inputs, clearing video/audio/clipboard/files, closing the TLS
/// transport, and dropping its [`WorkspaceRegistration`].
pub fn close_session(handle: i64, reason: CloseReason) -> Result<CloseReport, String> {
    let report = SESSIONS
        .with(handle, |state| state.teardown(reason))
        .ok_or_else(|| "unknown or closed Work session handle".to_owned())?;
    SESSIONS.remove(handle);
    Ok(report)
}

/// Projects the session's live [`SurfaceSnapshot`] for Android's
/// `WorkWindowSwitcher`, freeform activities, and external display `Presentation`.
pub fn surface_snapshot(handle: i64) -> Result<SessionSnapshotDto, String> {
    SESSIONS
        .with(handle, |state| state.project_snapshot())
        .ok_or_else(|| "unknown or closed Work session handle".to_owned())
}

/// Applies a host [`SurfaceSnapshot`] JSON update (and optional presented frame
/// revision) to `WindowController` and returns the updated projection.
pub fn apply_snapshot_json(handle: i64, snapshot_json: &str) -> Result<SessionSnapshotDto, String> {
    if snapshot_json.len() > 64 * 1024 {
        return Err("surface snapshot exceeds size limit".to_owned());
    }
    let parsed: SnapshotInput = serde_json::from_str(snapshot_json)
        .map_err(|_| "invalid surface snapshot JSON".to_owned())?;
    let mut surfaces = Vec::with_capacity(parsed.surfaces.len());
    for item in parsed.surfaces {
        let kind = parse_surface_kind(&item.kind)?;
        surfaces.push(Surface {
            key: SurfaceKey::new(
                WindowId::new(item.window),
                Incarnation::new(item.incarnation),
            ),
            kind,
            parent: item
                .parent
                .map(|p| SurfaceKey::new(WindowId::new(p.window), Incarnation::new(p.incarnation))),
            modal: item.modal,
            bounds: Rect {
                x: item.x,
                y: item.y,
                width: item.width,
                height: item.height,
            },
            scale_pct: item.scale_pct.clamp(50, 500),
        });
    }
    let focused = parsed
        .focused
        .map(|f| SurfaceKey::new(WindowId::new(f.window), Incarnation::new(f.incarnation)));

    SESSIONS
        .with(handle, |state| {
            let mut controller = lock(&state.controller);
            let snapshot = SurfaceSnapshot {
                stamp: state.stamp,
                revision: parsed.revision,
                surfaces: surfaces.clone(),
                focused,
            };
            controller
                .apply_snapshot(snapshot)
                .map_err(|err| format!("surface snapshot rejected: {err:?}"))?;
            if let Some(frame_rev) = parsed.present_frame_revision {
                let target = focused.or_else(|| surfaces.first().map(|s| s.key));
                if let Some(surface) = target {
                    controller
                        .accept_surface_frame(SurfaceFrame {
                            stamp: state.stamp,
                            snapshot_revision: parsed.revision,
                            surface,
                            revision: frame_rev,
                        })
                        .map_err(|err| format!("surface frame rejected: {err:?}"))?;
                }
            }
            drop(controller);
            state
                .presented_surfaces
                .retain(|key, _| surfaces.iter().any(|s| s.key == *key));
            let sync_failed = if let Some(channels) = state.channels.as_mut() {
                let mut controller = lock(&state.controller);
                if channels.sync(&mut controller).is_err() {
                    channels.close(&mut controller);
                    true
                } else {
                    false
                }
            } else {
                false
            };
            if sync_failed {
                retire_transport_for_resume(state);
                state.abort_web_authn_local(WebAuthnCancelReason::Disconnected);
                state.routes.clear();
                state.workspace_registration = None;
            }
            Ok(state.project_snapshot())
        })
        .ok_or_else(|| "unknown or closed Work session handle".to_owned())?
}

/// Routes surface focus through `WindowController::focus_surface`.
pub fn focus_surface(
    handle: i64,
    window_id: u64,
    incarnation: u64,
) -> Result<SessionSnapshotDto, String> {
    let key = SurfaceKey::new(WindowId::new(window_id), Incarnation::new(incarnation));
    SESSIONS
        .with(handle, |state| {
            {
                let mut controller = lock(&state.controller);
                controller
                    .focus_surface(key)
                    .map_err(|err| format!("focus surface refused: {err:?}"))?;
            }
            Ok(state.project_snapshot())
        })
        .ok_or_else(|| "unknown or closed Work session handle".to_owned())?
}

/// Sends a HID keyboard event over the live `work_input` TLS route, or keeps it until there is one.
pub fn send_key(handle: i64, code: u32, down: bool) -> Result<bool, String> {
    SESSIONS
        .with(handle, |state| state.send_key(code, down).map(|()| true))
        .ok_or_else(|| "unknown or closed Work session handle".to_owned())?
}

/// Sends a pointer, touch, or stylus event targeting a surface over the live `work_input` TLS
/// route, or keeps it until there is one.
pub fn send_pointer(handle: i64, input: PointerInput) -> Result<bool, String> {
    let surface = SurfaceKey::new(
        WindowId::new(input.window_id),
        Incarnation::new(input.incarnation),
    );
    let view = ViewSize {
        width: input.view_width,
        height: input.view_height,
    };
    SESSIONS
        .with(handle, |state| {
            state
                .send_pointer(surface, view, (input.x, input.y), input.action)
                .map(|()| true)
        })
        .ok_or_else(|| "unknown or closed Work session handle".to_owned())?
}

/// Triggers local `ReleaseInput` immediately: releases all held keys and
/// pointer buttons through `WindowController::emergency_release()`, stops
/// active audio and clipboard consents, and syncs live TLS routes while keeping
/// the Work session attached.
pub fn release_input(handle: i64) -> Result<ReleaseProjection, String> {
    SESSIONS
        .with(handle, |state| {
            state.leave_typing(Instant::now());
            let (released_count, held_input_count) = {
                let mut controller = lock(&state.controller);
                let release = controller.emergency_release();
                controller.stop_audio(PolicyAudioDirection::Playback);
                controller.stop_audio(PolicyAudioDirection::Microphone);
                controller.stop_clipboard();
                (release.released.len(), controller.held_inputs().len())
            };
            state.audio_playback_enabled = false;
            state.audio_mic_enabled = false;
            state.clipboard_access = ClipboardAccess::default();
            state.last_clipboard_text = None;
            state.last_clipboard_image = None;
            state.clear_audio_queue();
            // Input stopped, but the same picture is still on screen. An idle desktop may
            // never send another frame. Blanking or replacing the video clears its confirmation.
            state.clear_video_queue();
            state.incoming_clipboard = None;
            state.incoming_clipboard_image = None;
            state.incoming_clipboard_files.clear();
            state.clipboard_copy_pending = false;
            state.cancel_web_authn(WebAuthnCancelReason::UserCancelled, true);
            if let Some(input_route) = state.routes.input.take()
                && let Some(channels) = state.channels.as_mut()
            {
                let mut controller = lock(&state.controller);
                let _ = channels.stop(&mut controller, &input_route);
            }
            let sync_failed = if let Some(channels) = state.channels.as_mut() {
                let mut controller = lock(&state.controller);
                if channels.sync(&mut controller).is_err() {
                    channels.close(&mut controller);
                    true
                } else {
                    false
                }
            } else {
                false
            };
            if sync_failed {
                retire_transport_for_resume(state);
                state.abort_web_authn_local(WebAuthnCancelReason::Disconnected);
                state.routes.clear();
                state.workspace_registration = None;
            }
            ReleaseProjection {
                released_count,
                held_input_count,
            }
        })
        .ok_or_else(|| "unknown or closed Work session handle".to_owned())
}

/// Drains up to [`MAX_WEBAUTHN_RECORDS_PER_POLL`] authenticated host `RWWA`
/// records for the active WebAuthn route into the single bounded pending slot.
fn drain_web_authn_records(state: &mut WorkSessionState, route: &Route) {
    let mut accepted: Option<PendingWebAuthn> = None;
    let mut rejected_busy: Vec<[u8; 16]> = Vec::new();
    let mut host_cancel: Option<WebAuthnCancelNotice> = None;
    {
        let Some(channels) = state.channels.as_mut() else {
            return;
        };
        let mut controller = lock(&state.controller);
        for _ in 0..MAX_WEBAUTHN_RECORDS_PER_POLL {
            let record = match channels.take_webauthn(&controller, route) {
                Ok(Some(record)) => record,
                Ok(None) | Err(_) => break,
            };
            match record {
                WebAuthnRecord::Request {
                    ceremony_id,
                    rp_id,
                    timeout_ms,
                    cbor,
                } => {
                    if state.web_authn_pending.is_some() || accepted.is_some() {
                        rejected_busy.push(ceremony_id);
                    } else {
                        accepted = Some(PendingWebAuthn {
                            ceremony_id,
                            rp_id,
                            timeout_ms,
                            cbor: cbor.to_vec(),
                        });
                    }
                }
                WebAuthnRecord::Cancel {
                    ceremony_id,
                    reason,
                } => {
                    if state
                        .web_authn_pending
                        .as_ref()
                        .is_some_and(|pending| pending.ceremony_id == ceremony_id)
                    {
                        if let Some(pending) = state.web_authn_pending.take() {
                            host_cancel = Some(WebAuthnCancelNotice {
                                ceremony_id: pending.ceremony_id,
                                reason,
                            });
                        }
                    } else if accepted
                        .as_ref()
                        .is_some_and(|pending| pending.ceremony_id == ceremony_id)
                    {
                        accepted = None;
                        host_cancel = Some(WebAuthnCancelNotice {
                            ceremony_id,
                            reason,
                        });
                    }
                }
                WebAuthnRecord::Response { .. } | WebAuthnRecord::Version { .. } => {}
            }
        }
        for ceremony_id in rejected_busy {
            let _ = channels.send_webauthn_cancel(
                &mut controller,
                route,
                ceremony_id,
                WebAuthnCancelReason::Busy,
            );
        }
    }
    if let Some(cancel) = host_cancel {
        if accepted
            .as_ref()
            .is_some_and(|pending| pending.ceremony_id == cancel.ceremony_id)
        {
            accepted = None;
        }
        state.web_authn_cancel = Some(cancel);
    }
    if let Some(pending) = accepted {
        state.web_authn_pending = Some(pending);
    }
}

/// Polls the single pending WebAuthn ceremony (or a host cancellation notice)
/// without blocking. Returns `None` when idle. CBOR is base64 and never logged.
pub fn poll_web_authn(handle: i64) -> Result<Option<WebAuthnPollDto>, String> {
    SESSIONS
        .with(handle, |state| {
            if let Some(cancel) = state.web_authn_cancel.take() {
                return Ok(Some(WebAuthnPollDto {
                    event: "cancel".to_owned(),
                    ceremony_id: base64_encode(&cancel.ceremony_id),
                    rp_id: None,
                    timeout_ms: None,
                    cbor_b64: None,
                    reason: Some(webauthn_cancel_reason_str(cancel.reason).to_owned()),
                }));
            }
            let Some(pending) = state.web_authn_pending.as_ref() else {
                return Ok(None);
            };
            Ok(Some(WebAuthnPollDto {
                event: "request".to_owned(),
                ceremony_id: base64_encode(&pending.ceremony_id),
                rp_id: Some(pending.rp_id.clone()),
                timeout_ms: Some(pending.timeout_ms),
                cbor_b64: Some(base64_encode(&pending.cbor)),
                reason: None,
            }))
        })
        .ok_or_else(|| "unknown or closed Work session handle".to_owned())?
}

/// Sends the signed sanitized CTAP2 response for the single pending WebAuthn
/// ceremony, immediately consuming the slot even when sending fails.
pub fn respond_web_authn(
    handle: i64,
    ceremony_id: &[u8],
    cbor_response: &[u8],
) -> Result<bool, String> {
    let ceremony_id = parse_web_authn_ceremony_id(ceremony_id)?;
    if cbor_response.is_empty() || cbor_response.len() > MAX_WEBAUTHN_PAYLOAD {
        return Err("invalid WebAuthn response payload".to_owned());
    }
    SESSIONS
        .with(handle, |state| {
            let Some(pending) = state.web_authn_pending.as_ref() else {
                return Err("no WebAuthn ceremony is pending".to_owned());
            };
            if pending.ceremony_id != ceremony_id {
                return Err("WebAuthn ceremony id mismatch".to_owned());
            }
            let route = state.routes.webauthn.clone();
            state.web_authn_pending = None;
            if state
                .web_authn_cancel
                .is_some_and(|cancel| cancel.ceremony_id == ceremony_id)
            {
                state.web_authn_cancel = None;
            }
            let Some(route) = route else {
                return Err("Work WebAuthn route is not active".to_owned());
            };
            let result = {
                let Some(channels) = state.channels.as_mut() else {
                    return Err("Work TLS channels are not connected".to_owned());
                };
                let mut controller = lock(&state.controller);
                channels.send_webauthn_response(
                    &mut controller,
                    &route,
                    ceremony_id,
                    0,
                    cbor_response,
                )
            };
            result
                .map(|()| true)
                .map_err(|err| format!("WebAuthn response failed: {err:?}"))
        })
        .ok_or_else(|| "unknown or closed Work session handle".to_owned())?
}

/// Sends an explicit `RWWA::Cancel` for the single pending WebAuthn ceremony
/// and immediately clears the slot.
pub fn cancel_web_authn(handle: i64, ceremony_id: &[u8]) -> Result<bool, String> {
    let ceremony_id = parse_web_authn_ceremony_id(ceremony_id)?;
    SESSIONS
        .with(handle, |state| {
            let Some(pending) = state.web_authn_pending.as_ref() else {
                return Ok(false);
            };
            if pending.ceremony_id != ceremony_id {
                return Err("WebAuthn ceremony id mismatch".to_owned());
            }
            let route = state.routes.webauthn.clone();
            state.web_authn_pending = None;
            if state
                .web_authn_cancel
                .is_some_and(|cancel| cancel.ceremony_id == ceremony_id)
            {
                state.web_authn_cancel = None;
            }
            if let (Some(channels), Some(route)) = (state.channels.as_mut(), route) {
                let mut controller = lock(&state.controller);
                let _ = channels.send_webauthn_cancel(
                    &mut controller,
                    &route,
                    ceremony_id,
                    WebAuthnCancelReason::UserCancelled,
                );
            }
            Ok(true)
        })
        .ok_or_else(|| "unknown or closed Work session handle".to_owned())?
}

/// Emits one bounded file-transfer event for Java's Files view.
fn emit_file_event(state: &mut WorkSessionState, event: FileEventDto) {
    const MAX_FILE_EVENTS: usize = 512;
    while state.file_events.len() >= MAX_FILE_EVENTS {
        state.file_events.pop_front();
    }
    state.file_events.push_back(event);
}

fn file_error_message(error: FileError) -> String {
    match error {
        FileError::Invalid => "file transfer request is invalid".to_owned(),
        FileError::Denied => "file transfer was denied".to_owned(),
        FileError::Stale => "file transfer is stale".to_owned(),
        FileError::Unavailable => "file transfer storage is unavailable".to_owned(),
        FileError::Conflict => "file transfer is already in progress".to_owned(),
        FileError::Integrity => "file transfer integrity check failed".to_owned(),
        FileError::Publication => "upload_publication_failed".to_owned(),
    }
}

fn parse_sha256_hex(raw: &str) -> Result<[u8; 32], String> {
    let text = raw.trim();
    if text.len() != 64 {
        return Err("file sha256 must be 64 hexadecimal characters".to_owned());
    }
    let mut out = [0u8; 32];
    let bytes = text.as_bytes();
    for i in 0..32 {
        let hi = hex_nibble(bytes[i * 2])?;
        let lo = hex_nibble(bytes[i * 2 + 1])?;
        out[i] = (hi << 4) | lo;
    }
    Ok(out)
}

fn hex_nibble(byte: u8) -> Result<u8, String> {
    match byte {
        b'0'..=b'9' => Ok(byte - b'0'),
        b'a'..=b'f' => Ok(byte - b'a' + 10),
        b'A'..=b'F' => Ok(byte - b'A' + 10),
        _ => Err("file sha256 must be hexadecimal".to_owned()),
    }
}

fn format_sha256_hex(bytes: &[u8; 32]) -> String {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut out = String::with_capacity(64);
    for &b in bytes {
        out.push(HEX[(b >> 4) as usize] as char);
        out.push(HEX[(b & 0x0f) as usize] as char);
    }
    out
}

fn negotiation_busy(state: &mut WorkSessionState) -> bool {
    if state.pending_video_reply.is_some() || state.pending_file_reply.is_some() {
        return true;
    }
    let Some(channels) = state.channels.as_mut() else {
        return false;
    };
    let transport = channels.transport();
    transport.awaiting_reply() || transport.clipboard_write_pending()
}

fn channels_transport_live(state: &mut WorkSessionState) -> bool {
    let Some(channels) = state.channels.as_mut() else {
        return false;
    };
    channels.transport().connection_id().strong_count() > 0
}

fn queue_pending_file_cancel(state: &mut WorkSessionState, stream: [u8; 16]) {
    if stream == [0; 16] || state.pending_file_cancels.contains(&stream) {
        return;
    }
    if state.pending_file_cancels.len() >= MAX_PENDING_FILE_CANCELS {
        state.pending_file_cancels.pop_front();
    }
    state.pending_file_cancels.push_back(stream);
}

fn remember_cancelled_file_preparation(state: &mut WorkSessionState, id: u64) {
    if state.cancelled_file_preparations.contains(&id) {
        return;
    }
    if state.cancelled_file_preparations.len() >= MAX_CANCELLED_FILE_PREPARATIONS {
        state.cancelled_file_preparations.pop_front();
    }
    state.cancelled_file_preparations.push_back(id);
}

fn consume_cancelled_file_preparation(state: &mut WorkSessionState, id: u64) -> bool {
    let Some(index) = state
        .cancelled_file_preparations
        .iter()
        .position(|candidate| *candidate == id)
    else {
        return false;
    };
    state.cancelled_file_preparations.remove(index);
    true
}

fn reserve_file_preparation(
    state: &mut WorkSessionState,
    id: u64,
    reuse_prepared: bool,
) -> Result<bool, String> {
    if state.file_transfers.contains_key(&id) {
        return Err("a file transfer with this id already exists".to_owned());
    }
    if consume_cancelled_file_preparation(state, id) {
        return Err("file transfer was cancelled".to_owned());
    }
    if let Some(existing) = state.file_preparations.get(&id) {
        if reuse_prepared && existing.prepared_upload.is_some() {
            return Ok(true);
        }
        return Err("a file transfer with this id already exists".to_owned());
    }
    if state.file_preparations.len() >= MAX_FILE_PREPARATIONS {
        return Err("too many file preparations are in progress".to_owned());
    }
    state
        .file_preparations
        .insert(id, FilePreparation::default());
    Ok(false)
}

fn preparation_was_cancelled(state: &WorkSessionState, id: u64) -> bool {
    state.cancelled_file_preparations.contains(&id) || !state.file_preparations.contains_key(&id)
}

fn retire_failed_file_stream(state: &mut WorkSessionState, stream: Option<[u8; 16]>) -> bool {
    let Some(stream) = stream.filter(|stream| *stream != [0; 16]) else {
        return false;
    };
    if !state.capabilities.file_cancel {
        return state.channels.is_some();
    }
    if state.channels.is_none() {
        queue_pending_file_cancel(state, stream);
        return false;
    }
    if !channels_transport_live(state) {
        queue_pending_file_cancel(state, stream);
        return true;
    }
    let result = {
        let channels = state.channels.as_mut().expect("checked channels");
        channels.cancel_file_stream(&mut lock(&state.controller), stream)
    };
    match result {
        Ok(()) => false,
        Err(_) => {
            queue_pending_file_cancel(state, stream);
            true
        }
    }
}

fn drain_pending_file_cancels(state: &mut WorkSessionState) -> bool {
    if state.pending_file_cancels.is_empty()
        || !state.capabilities.file_cancel
        || state.channels.is_none()
    {
        return false;
    }
    loop {
        let Some(stream) = state.pending_file_cancels.front().copied() else {
            return false;
        };
        if !channels_transport_live(state) {
            return true;
        }
        let result = {
            let channels = state.channels.as_mut().expect("checked channels");
            channels.cancel_file_stream(&mut lock(&state.controller), stream)
        };
        match result {
            Ok(()) => {
                state.pending_file_cancels.pop_front();
            }
            Err(_) => return true,
        }
    }
}

fn channel_negotiation_pending(state: &mut WorkSessionState) -> bool {
    if state.pending_video_reply.is_some() {
        return true;
    }
    state
        .channels
        .as_mut()
        .is_some_and(|channels| channels.transport().awaiting_reply())
}

fn begin_video_locked(
    state: &mut WorkSessionState,
    workspace: bool,
    presentation_request: Option<u64>,
) -> Result<(), String> {
    if state.channels.is_none() {
        return Err("Work TLS channels are not connected".to_owned());
    }
    if negotiation_busy(state) {
        // A keyframe or file request can start between the UI check and this lock.
        if presentation_request.is_some() {
            return Err("negotiation_pending".to_owned());
        }
        return Err("Work channel negotiation is already in progress".to_owned());
    }
    // Host listener refuses RWBN kind 5/6 while Service::Input is bound.
    state.stop_input();
    state.video_revision = state.video_revision.saturating_add(1).max(1);
    let revision = state.video_revision;
    let window_end = state.capabilities.window_end;
    let try_workspace =
        workspace && state.role == Role::Control && state.workspace_registration.is_some();

    let channels = state
        .channels
        .as_mut()
        .ok_or_else(|| "Work TLS channels are not connected".to_owned())?;
    let mut controller = lock(&state.controller);
    let (negotiation, bytes, used_workspace) = if try_workspace {
        let pending = VideoPending::new(&mut controller, state.stamp, revision)
            .map_err(|err| format!("work video reservation failed: {err:?}"))?
            .with_window_end(window_end);
        let tls = channels
            .transport()
            .binding()
            .map_err(|err| format!("Work TLS binding unavailable: {err:?}"))?;
        match pending.negotiate(&controller, tls, true) {
            Ok((neg, bytes)) => (neg, bytes, true),
            Err(_) => {
                let fallback = VideoPending::new(&mut controller, state.stamp, revision)
                    .map_err(|err| format!("work video reservation failed: {err:?}"))?
                    .with_window_end(window_end);
                let tls = channels
                    .transport()
                    .binding()
                    .map_err(|err| format!("Work TLS binding unavailable: {err:?}"))?;
                let (neg, bytes) = fallback
                    .negotiate(&controller, tls, false)
                    .map_err(|err| format!("work video negotiation failed: {err:?}"))?;
                (neg, bytes, false)
            }
        }
    } else {
        let pending = VideoPending::new(&mut controller, state.stamp, revision)
            .map_err(|err| format!("work video reservation failed: {err:?}"))?
            .with_window_end(window_end);
        let tls = channels
            .transport()
            .binding()
            .map_err(|err| format!("Work TLS binding unavailable: {err:?}"))?;
        let (neg, bytes) = pending
            .negotiate(&controller, tls, false)
            .map_err(|err| format!("work video negotiation failed: {err:?}"))?;
        (neg, bytes, false)
    };
    channels
        .transport()
        .send(&bytes)
        .map_err(|err| format!("work video send failed: {err:?}"))?;
    drop(controller);
    state.keyframe_requested = false;
    state.layout_wanted = false;
    state.front_ended = false;
    if !used_workspace {
        state.video_workspace = false;
    }
    state.pending_video_reply = Some(PendingVideoReply {
        negotiation,
        presentation_request,
        workspace: used_workspace,
        wanted_workspace: workspace,
        expected_kind: if used_workspace { 6 } else { 5 },
        // Workspace video that already worked is only refused for the moment.
        fallback_to_standard: used_workspace && !state.video_workspace,
    });
    Ok(())
}

fn sync_local_routes_with_channels(state: &mut WorkSessionState) {
    let Some(channels) = state.channels.as_mut() else {
        state.routes.clear();
        return;
    };
    let transport = channels.transport();
    if transport.route(Service::Playback).is_none() {
        state.routes.playback = None;
        state.audio_playback_enabled = false;
    }
    if transport.route(Service::Microphone).is_none() {
        state.routes.microphone = None;
        state.audio_mic_enabled = false;
    }
    if transport.route(Service::Clipboard).is_none() {
        state.routes.clipboard = None;
        state.clipboard_access = ClipboardAccess::default();
        state.clipboard_copy_pending = false;
        state.incoming_clipboard = None;
        state.incoming_clipboard_image = None;
        state.incoming_clipboard_files.clear();
    }
    if transport.route(Service::Input).is_none() {
        state.routes.input = None;
    }
    if transport.route(Service::WebAuthn).is_none() {
        state.routes.webauthn = None;
    }
}

fn finish_pending_video_reply(
    state: &mut WorkSessionState,
    reply: &[u8],
) -> (&'static str, Option<String>) {
    let Some(expected_kind) = state
        .pending_video_reply
        .as_ref()
        .map(|pending| pending.expected_kind)
    else {
        return ("other", None);
    };
    if reply.get(5) != Some(&expected_kind) {
        return ("other", None);
    }
    let Some(pending) = state.pending_video_reply.take() else {
        return ("other", None);
    };
    let accepted = {
        let Some(channels) = state.channels.as_mut() else {
            return refuse_video(state, pending.wanted_workspace, VideoError::Unavailable);
        };
        let Ok(tls) = channels.transport().binding() else {
            return refuse_video(state, pending.wanted_workspace, VideoError::Unavailable);
        };
        let mut controller = lock(&state.controller);
        pending.negotiation.accept(&mut controller, tls, reply)
    };
    match accepted {
        Ok((video, _release)) => {
            state.video = Some(video);
            // Only a verified workspace video reply (RWBN kind 6) may set `video_workspace`;
            // a standard video bind or fallback (RWBN kind 5) never reports workspace/desktop.
            state.video_workspace = pending.workspace;
            state.clear_video_queue();
            state.clear_video_presentation();
            // It starts with a keyframe: what the old one still asked for would only restart it.
            state.keyframe_requested = false;
            state.window_failing |= state
                .layout_renewal
                .accepted(&lock(&state.controller), Instant::now());
            // A decoder that fails asks again and again. The report that a person can share has room
            // for few lines, so another yes before the first picture is no news there.
            let waiting = state.picture.is_due();
            if state.picture.agreed(Instant::now()) && !waiting {
                state.log_picture(false, "the PC agreed to show it");
            }
            state
                .front
                .accepted(&lock(&state.controller), Instant::now());
            state.windows_listed();
            if let Some(channels) = state.channels.as_mut() {
                let mut controller = lock(&state.controller);
                let _ = channels.sync(&mut controller);
            }
            sync_local_routes_with_channels(state);
            ("video_bound", Some("video".to_owned()))
        }
        Err(error) => {
            if pending.fallback_to_standard && begin_video_locked(state, false, None).is_ok() {
                if let Some(standard) = state.pending_video_reply.as_mut() {
                    standard.wanted_workspace = pending.wanted_workspace;
                }
                return ("video_retrying", Some("video".to_owned()));
            }
            refuse_video(state, pending.wanted_workspace, error)
        }
    }
}

/// The host refused a layout, or its answer is no use here. The connection stays, with its sound,
/// clipboard and files. A host before 8.1 closes it itself, which the next read shows.
fn refuse_video(
    state: &mut WorkSessionState,
    wanted_workspace: bool,
    error: VideoError,
) -> (&'static str, Option<String>) {
    let no_window = {
        let controller = lock(&state.controller);
        state.layout_renewal.refused(&controller, Instant::now())
    };
    let why = if error == VideoError::Denied {
        NoPicture::Refused
    } else {
        NoPicture::UselessAnswer
    };
    // The PC always has a desktop. Only app windows can all be closed.
    if why == NoPicture::Refused && no_window && state.scope_raw != "desktop" {
        state.picture.no_window();
    } else if state.picture.failed(why) {
        let line = format!(
            "{} (request {}, {error:?})",
            why.line(),
            state.video_revision
        );
        state.log_picture(true, &line);
    }
    // A standalone snapshot can already have superseded the old binding.
    let shows_windows = state
        .video
        .as_ref()
        .and_then(WorkVideo::track_presentation_state)
        .is_some();
    state.keyframe_requested = false;
    if no_window || !shows_windows {
        state.clear_video_queue();
        state.clear_video_presentation();
    }
    if state.role == Role::Control && (no_window || shows_windows) {
        state.layout_wanted = true;
        state.wanted_workspace = wanted_workspace;
        return ("video_waiting", Some("video".to_owned()));
    }
    // Nobody asks again.
    state.picture.no_window();
    state.video = None;
    state.video_workspace = false;
    ("refused", Some("video".to_owned()))
}

fn maybe_send_keyframe_request(state: &mut WorkSessionState) -> bool {
    if !state.keyframe_requested || state.channels.is_none() || state.video.is_none() {
        return false;
    }
    if negotiation_busy(state) {
        return false;
    }
    begin_video_locked(state, state.video_workspace, None).is_ok()
}

/// Ask for a new layout after the host stopped a window, less and less often while a
/// window keeps failing. Every request briefly releases input. Without any window keep
/// asking for the next one.
fn maybe_renew_layout(state: &mut WorkSessionState, now: Instant) {
    let no_window = state.layout_renewal.no_window();
    // A layout releases input. Only the end of the window in front may interrupt somebody who
    // holds a key or a finger down.
    let held = !lock(&state.controller).held_inputs().is_empty();
    if held && !no_window && !state.front_ended {
        return;
    }
    let another_window = state.video.is_some()
        && !state.video_workspace
        && !negotiation_busy(state)
        && state.front.ask(now);
    if another_window {
        let _ = begin_video_locked(state, false, None);
        return;
    }
    if !state.layout_wanted || !(no_window || state.video.is_some()) || negotiation_busy(state) {
        return;
    }
    if state.layout_renewal.ask(now) {
        let workspace = if no_window {
            state.wanted_workspace
        } else {
            state.video_workspace
        };
        let _ = begin_video_locked(state, workspace, None);
    }
}

fn mark_file_failed(state: &mut WorkSessionState, id: u64, message: String) -> Option<[u8; 16]> {
    let entry = state.file_transfers.get_mut(&id)?;
    let stream = entry
        .transfer
        .as_ref()
        .and_then(FileTransfer::paired_stream)
        .or(entry.stream);
    entry.transfer = None;
    entry.stream = None;
    entry.committed_file = None;
    entry.phase = ManagedFilePhase::Failed;
    let event = entry.event("failed", Some(message));
    emit_file_event(state, event);
    stream
}

fn fail_file(state: &mut WorkSessionState, id: u64, message: String) -> Option<PollProjection> {
    let stream = mark_file_failed(state, id, message);
    if retire_failed_file_stream(state, stream) && state.channels.is_some() {
        return Some(handle_connection_lost(state));
    }
    None
}

fn fail_resume_locked(state: &mut WorkSessionState, transfer_id: u64, message: String) {
    let stream = state.file_transfers.get(&transfer_id).and_then(|entry| {
        entry
            .transfer
            .as_ref()
            .and_then(FileTransfer::paired_stream)
            .or(entry.stream)
    });
    let _ = mark_file_failed(state, transfer_id, message);
    if retire_failed_file_stream(state, stream) && state.channels.is_some() {
        let projection = handle_connection_lost(state);
        state.queued_connection_lost = Some(projection);
    }
}

/// Result of advancing an active file transfer inside poll_session.
enum FileStep {
    Event(FileEventDto),
    Done(FileEventDto),
}

enum PendingFileReplyOutcome {
    Unmatched,
    Handled,
    ConnectionLost(PollProjection),
}

fn pump_upload_next(state: &mut WorkSessionState, id: u64) -> Result<(), String> {
    {
        let channels = state
            .channels
            .as_mut()
            .ok_or_else(|| "Work TLS channels are not connected".to_owned())?;
        let controller = lock(&state.controller);
        let session = controller.session();
        let entry = state
            .file_transfers
            .get_mut(&id)
            .ok_or_else(|| "unknown file transfer".to_owned())?;
        if entry.direction != FileDirection::Upload {
            return Err("file transfer is not an upload".to_owned());
        }
        let transfer = entry
            .transfer
            .as_mut()
            .ok_or_else(|| "file transfer is not negotiated".to_owned())?;
        let finishing = entry.bytes_done >= entry.file.size;
        let record = if finishing {
            entry.phase = ManagedFilePhase::Finishing;
            transfer.finish(session).map_err(file_error_message)?
        } else {
            entry.phase = ManagedFilePhase::AwaitingAck;
            transfer.upload(session).map_err(file_error_message)?
        };
        channels
            .transport()
            .send(&record)
            .map_err(|error| format!("file send failed: {error:?}"))?;
        if finishing {
            entry.phase = ManagedFilePhase::AwaitingCommit;
        }
    }
    Ok(())
}

fn finish_pending_file_reply(
    state: &mut WorkSessionState,
    reply: &[u8],
) -> PendingFileReplyOutcome {
    let Some(pending) = state.pending_file_reply.as_ref() else {
        return PendingFileReplyOutcome::Unmatched;
    };
    let expected_kind = match pending.kind {
        PendingFileKind::Clipboard(_) => 7,
        PendingFileKind::Resume(_) => 8,
        PendingFileKind::Direct(_) => 11,
    };
    if reply.get(5) != Some(&expected_kind) {
        return PendingFileReplyOutcome::Unmatched;
    }
    let Some(pending) = state.pending_file_reply.take() else {
        return PendingFileReplyOutcome::Unmatched;
    };
    let id = pending.id;
    let old_stream = pending.old_stream;
    if pending.cancelled {
        let negotiation = match pending.kind {
            PendingFileKind::Direct(request) | PendingFileKind::Resume(request) => {
                request.into_negotiation()
            }
            PendingFileKind::Clipboard(negotiation) => negotiation,
        };
        let cancelled = state.channels.as_mut().is_some_and(|channels| {
            channels
                .cancel_pending_file(&mut lock(&state.controller), negotiation, reply)
                .is_ok()
        });
        let live = state.channels.is_some() && channels_transport_live(state);
        if !cancelled || !live {
            return PendingFileReplyOutcome::ConnectionLost(handle_connection_lost(state));
        }
        return PendingFileReplyOutcome::Handled;
    }
    let Some(channels) = state.channels.as_mut() else {
        let _ = mark_file_failed(state, id, "Work TLS channels are not connected".to_owned());
        return PendingFileReplyOutcome::ConnectionLost(handle_connection_lost(state));
    };
    let accepted = {
        let mut controller = lock(&state.controller);
        match pending.kind {
            PendingFileKind::Direct(direct) => {
                channels.finish_direct_file(&mut controller, direct, reply)
            }
            PendingFileKind::Resume(resumed) => {
                channels.finish_resume_file(&mut controller, resumed, reply)
            }
            PendingFileKind::Clipboard(negotiation) => {
                channels.finish_clipboard_file(&mut controller, negotiation, reply)
            }
        }
    };
    match accepted {
        Ok(transfer) => {
            let offset = transfer.offset();
            let stream = transfer.paired_stream();
            let (is_upload, already_at_eof) = state
                .file_transfers
                .get(&id)
                .map(|entry| {
                    (
                        entry.direction == FileDirection::Upload,
                        offset >= entry.file.size,
                    )
                })
                .unwrap_or((false, false));
            if let Some(entry) = state.file_transfers.get_mut(&id) {
                entry.transfer = Some(transfer);
                entry.stream = stream;
                entry.bytes_done = offset;
                entry.phase = match entry.direction {
                    FileDirection::Download => ManagedFilePhase::Downloading,
                    FileDirection::Upload => ManagedFilePhase::Uploading,
                };
                let event = entry.event("active", None);
                emit_file_event(state, event);
            }
            if is_upload {
                if let Err(message) = pump_upload_next(state, id)
                    && let Some(projection) = fail_file(state, id, message)
                {
                    return PendingFileReplyOutcome::ConnectionLost(projection);
                }
            } else if already_at_eof {
                // Empty downloads and resumed downloads already at EOF must immediately send
                // Finish because the host awaits the client's Finish rather than sending chunks.
                let finish_res: Result<(), String> = (|| {
                    let channels = state
                        .channels
                        .as_mut()
                        .ok_or_else(|| "Work TLS channels are not connected".to_owned())?;
                    let controller = lock(&state.controller);
                    let entry = state
                        .file_transfers
                        .get_mut(&id)
                        .ok_or_else(|| "unknown file transfer".to_owned())?;
                    let transfer = entry
                        .transfer
                        .as_mut()
                        .ok_or_else(|| "file transfer is not negotiated".to_owned())?;
                    let finish = transfer
                        .finish(controller.session())
                        .map_err(file_error_message)?;
                    channels
                        .transport()
                        .send(&finish)
                        .map_err(|error| format!("file finish send failed: {error:?}"))?;
                    entry.phase = ManagedFilePhase::AwaitingCommit;
                    Ok(())
                })();
                if let Err(message) = finish_res
                    && let Some(projection) = fail_file(state, id, message)
                {
                    return PendingFileReplyOutcome::ConnectionLost(projection);
                }
            }
            PendingFileReplyOutcome::Handled
        }
        Err(error) => {
            let mut lost = false;
            if old_stream.is_some()
                && retire_failed_file_stream(state, old_stream)
                && state.channels.is_some()
            {
                lost = true;
            }
            if state.channels.is_some() && !channels_transport_live(state) {
                lost = true;
            }
            let _ = mark_file_failed(state, id, file_error_message(error));
            if lost {
                PendingFileReplyOutcome::ConnectionLost(handle_connection_lost(state))
            } else {
                PendingFileReplyOutcome::Handled
            }
        }
    }
}

fn step_active_file(
    state: &mut WorkSessionState,
    id: u64,
    bytes: &[u8],
) -> Result<FileStep, String> {
    let controller = lock(&state.controller);
    let session = controller.session();
    let channels = state
        .channels
        .as_mut()
        .ok_or_else(|| "Work TLS channels are not connected".to_owned())?;
    let entry = state
        .file_transfers
        .get_mut(&id)
        .ok_or_else(|| "unknown file transfer".to_owned())?;
    let phase = entry.phase;
    match phase {
        ManagedFilePhase::Downloading => {
            let transfer = entry
                .transfer
                .as_mut()
                .ok_or_else(|| "file transfer is not negotiated".to_owned())?;
            let ack = transfer
                .download(session, bytes)
                .map_err(file_error_message)?;
            channels
                .transport()
                .send(&ack)
                .map_err(|error| format!("file ack send failed: {error:?}"))?;
            entry.bytes_done = transfer.offset();
            let done = entry.bytes_done >= entry.file.size;
            if done {
                let finish = transfer.finish(session).map_err(file_error_message)?;
                channels
                    .transport()
                    .send(&finish)
                    .map_err(|error| format!("file finish send failed: {error:?}"))?;
                entry.phase = ManagedFilePhase::AwaitingCommit;
            }
            Ok(FileStep::Event(entry.event("active", None)))
        }
        ManagedFilePhase::AwaitingAck => {
            let transfer = entry
                .transfer
                .as_mut()
                .ok_or_else(|| "file transfer is not negotiated".to_owned())?;
            transfer
                .acknowledge(session, bytes)
                .map_err(file_error_message)?;
            entry.bytes_done = transfer.offset();
            entry.phase = ManagedFilePhase::Uploading;
            Ok(FileStep::Event(entry.event("active", None)))
        }
        ManagedFilePhase::Finishing | ManagedFilePhase::AwaitingCommit => {
            let transfer = entry
                .transfer
                .take()
                .ok_or_else(|| "file transfer is not negotiated".to_owned())?;
            let saved = transfer
                .commit(session, bytes)
                .map_err(file_error_message)?;
            if entry.direction == FileDirection::Download {
                let mut handle =
                    saved.ok_or_else(|| "committed download handle was unavailable".to_owned())?;
                handle
                    .sync_all()
                    .map_err(|_| "failed to flush downloaded file".to_owned())?;
                std::io::Seek::seek(&mut handle, std::io::SeekFrom::Start(0))
                    .map_err(|_| "failed to rewind downloaded file handle".to_owned())?;
                entry.committed_file = Some(handle);
            } else {
                drop(saved);
            }
            entry.phase = ManagedFilePhase::Done;
            entry.bytes_done = entry.file.size;
            entry.stream = None;
            Ok(FileStep::Done(entry.event("done", None)))
        }
        _ => Err("file transfer is not awaiting data".to_owned()),
    }
}

fn handle_file_data_record(state: &mut WorkSessionState, bytes: &[u8]) -> PendingFileReplyOutcome {
    if !bytes.starts_with(b"RWFT") {
        return PendingFileReplyOutcome::Unmatched;
    }
    let next_id = state
        .file_transfers
        .iter()
        .find(|(_, entry)| {
            matches!(
                entry.phase,
                ManagedFilePhase::Downloading
                    | ManagedFilePhase::AwaitingAck
                    | ManagedFilePhase::Finishing
                    | ManagedFilePhase::AwaitingCommit
            )
        })
        .map(|(id, _)| *id);
    let Some(id) = next_id else {
        return PendingFileReplyOutcome::Unmatched;
    };
    match step_active_file(state, id, bytes) {
        Ok(FileStep::Event(event)) => {
            let pump = state
                .file_transfers
                .get(&id)
                .is_some_and(|entry| entry.phase == ManagedFilePhase::Uploading);
            emit_file_event(state, event);
            if pump
                && let Err(message) = pump_upload_next(state, id)
                && let Some(projection) = fail_file(state, id, message)
            {
                return PendingFileReplyOutcome::ConnectionLost(projection);
            }
            PendingFileReplyOutcome::Handled
        }
        Ok(FileStep::Done(event)) => {
            emit_file_event(state, event);
            PendingFileReplyOutcome::Handled
        }
        Err(message) => match fail_file(state, id, message) {
            Some(projection) => PendingFileReplyOutcome::ConnectionLost(projection),
            None => PendingFileReplyOutcome::Handled,
        },
    }
}

fn mark_transfers_resumable(state: &mut WorkSessionState, failure: &str) {
    let mut resumable = Vec::new();
    for entry in state.file_transfers.values_mut() {
        match entry.phase {
            ManagedFilePhase::Negotiating => {
                entry.transfer = None;
                entry.stream = None;
                entry.phase = ManagedFilePhase::Failed;
                resumable.push(entry.event("failed", Some(failure.to_owned())));
            }
            ManagedFilePhase::Resumable
            | ManagedFilePhase::Done
            | ManagedFilePhase::Failed
            | ManagedFilePhase::Cancelled => {}
            _ => {
                entry.phase = ManagedFilePhase::Resumable;
                if let Some(transfer) = entry.transfer.as_ref() {
                    entry.bytes_done = transfer.offset();
                }
                resumable.push(entry.event("resumable", None));
            }
        }
    }
    for event in resumable {
        emit_file_event(state, event);
    }
}

// A successful write is not a receipt. Keep only the opaque stream IDs until
// reconnect has checked that the new ticket continues this controller's work.
fn retire_transport_for_resume(state: &mut WorkSessionState) {
    if let Some(channels) = state.channels.take()
        && state.capabilities.file_cancel
        && state.role == Role::Control
    {
        for stream in channels.into_unconfirmed_file_cancels() {
            queue_pending_file_cancel(state, stream);
        }
    }
}

fn pause_for_resume(state: &mut WorkSessionState, deliberate: bool) -> PollProjection {
    retire_transport_for_resume(state);
    state.leave_typing(Instant::now());
    {
        let mut controller = lock(&state.controller);
        if deliberate {
            let _ = controller.disconnect();
        } else {
            let _ = controller.connection_lost();
        }
    }
    state.workspace_registration = None;
    state.video = None;
    state.video_workspace = false;
    state.pending_video_reply = None;
    state.clear_video_presentation();
    state.audio_playback_enabled = false;
    state.audio_mic_enabled = false;
    state.clipboard_access = ClipboardAccess::default();
    state.last_clipboard_text = None;
    state.last_clipboard_image = None;
    state.clear_media_queues();
    if let Some(pending) = state.pending_file_reply.take()
        && state.capabilities.file_cancel
        && let Some(old_stream) = pending.old_stream
    {
        queue_pending_file_cancel(state, old_stream);
    }
    state.file_preparations.clear();
    state.queued_connection_lost = None;
    state.web_authn_pending = None;
    state.web_authn_cancel = None;
    state.routes.clear();
    mark_transfers_resumable(
        state,
        if deliberate {
            "Disconnected before the transfer started"
        } else {
            "Connection lost before the transfer started"
        },
    );
    let phase = phase_str(lock(&state.controller).session().phase()).to_owned();
    PollProjection {
        event: if deliberate {
            "disconnected".to_owned()
        } else {
            "connection_lost".to_owned()
        },
        service: None,
        phase,
        workspace_handle: 0,
        request_keyframe: false,
        window_failing: false,
        no_window: false,
        no_picture: None,
        log: std::mem::take(&mut state.log),
        windows: 0,
        window_shown: 0,
        video_workspace: false,
        negotiation_pending: false,
        presentation_request: None,
        input_held_back: false,
        typing_note: None,
    }
}

/// Closes the live TLS channels after a transient disconnect while keeping the session handle
/// and paused file bindings available for an explicit reconnect and resume.
fn handle_connection_lost(state: &mut WorkSessionState) -> PollProjection {
    pause_for_resume(state, false)
}

/// Deliberate disconnect keeps the controller history and paused file handles until a later
/// explicit ticket resumes the same continuity. Revoked/ended/handoff sessions still close.
pub fn suspend_session(handle: i64) -> Result<SessionSnapshotDto, String> {
    SESSIONS
        .with(handle, |state| {
            if state.channels.is_some() {
                let _ = pause_for_resume(state, true);
            }
            Ok(state.project_snapshot())
        })
        .ok_or_else(|| "unknown or closed Work session handle".to_owned())?
}

// Even a valid RWVD record without a completed picture is a video event. Yield
// the first one before reading ahead, or a buffered file/control reply can hide
// the whole video run. Only consecutive fragments after that notice may batch.
fn continue_video_poll(notified: &mut bool, proj: &VideoFeedProjection, count: usize) -> bool {
    let was_notified = *notified;
    *notified = !proj.queued && !proj.request_keyframe;
    was_notified && *notified && count < MAX_VIDEO_RECORDS_PER_POLL
}

/// Non-blockingly polls the live TLS 1.3 `Channels`. Playback blocks are
/// drained into a bounded local queue for Android's `AudioTrack`, incoming
/// clipboard text and RGBA images are staged for the granted clipboard bridge,
/// file transfer replies and chunks are pumped, and if the host closed the
/// socket the session retains paused file bindings for an explicit reconnect.
#[allow(clippy::too_many_lines)]
pub fn poll_session(handle: i64) -> Result<PollProjection, String> {
    SESSIONS
        .with(handle, |state| {
            if state.channels.is_none() {
                if let Some(projection) = state.queued_connection_lost.take() {
                    return Ok(projection);
                }
                return Ok(state.poll_projection("none", None));
            }
            if state.clipboard_copy_pending {
                let clip_route = state.routes.clipboard.clone();
                if let (Some(channels), Some(route)) =
                    (state.channels.as_mut(), clip_route.as_ref())
                {
                    let mut controller = lock(&state.controller);
                    match channels.flush_clipboard(&mut controller, route) {
                        Ok(true) => state.clipboard_copy_pending = false,
                        Ok(false) => {}
                        Err(_) => {
                            state.clipboard_copy_pending = false;
                        }
                    }
                } else {
                    state.clipboard_copy_pending = false;
                }
            }
            let _ = maybe_send_keyframe_request(state);
            maybe_renew_layout(state, Instant::now());
            let expected = (state.clipboard_access.read || state.clipboard_access.files_read)
                .then(|| ClipboardRevision::new(state.clipboard_revision))
                .flatten();
            let mut pasted: Option<ClipboardItem> = None;
            let mut video_records = 0;
            // A dry read, a non-video record or a failure ends the run.
            let mut notified = std::mem::take(&mut state.video_fragment_notified);
            let recv_result = loop {
                let received = {
                    let channels = state
                        .channels
                        .as_mut()
                        .ok_or_else(|| "unknown or closed Work session handle".to_owned())?;
                    let mut controller = lock(&state.controller);
                    channels.receive(
                        &mut controller,
                        expected,
                        |rev, item| {
                            pasted = Some(item);
                            ClipboardRevision::new(rev.get().saturating_add(1))
                                .ok_or(ClipboardError::Stale)
                        },
                        false,
                    )
                };
                // A video fragment needs no Java action. Stop immediately for a complete
                // picture, a keyframe request, a different event, or a stale packet. A
                // control event following fragments is still delivered in this same call.
                let Ok(Some(ChannelEvent::Other(bytes))) = &received else {
                    break received;
                };
                if !bytes.starts_with(b"RWVD") {
                    break received;
                }
                let Some((window, incarnation, payload)) =
                    parse_rwvd(bytes, state.stamp.generation)
                else {
                    return Ok(state.poll_projection("other", None));
                };
                let key = SurfaceKey::new(WindowId::new(window), Incarnation::new(incarnation));
                let Ok(proj) = state.feed_video(key, payload, state.monotonic_us()) else {
                    return Ok(state.poll_projection("other", None));
                };
                video_records += 1;
                if proj.request_keyframe {
                    let _ = maybe_send_keyframe_request(state);
                }
                if !continue_video_poll(&mut notified, &proj, video_records) {
                    state.video_fragment_notified = notified;
                    return Ok(state.poll_projection("video", None));
                }
            };
            match recv_result {
                Ok(None) => {
                    let event = if video_records == 0 { "none" } else { "video" };
                    Ok(state.poll_projection(event, None))
                }
                Ok(Some(ev)) => {
                    if let Some(mut item) = pasted {
                        state.clipboard_revision = state.clipboard_revision.saturating_add(1);
                        match item {
                            ClipboardItem::Text(ref text) => {
                                let echo =
                                    state.last_clipboard_text.as_deref() == Some(text.as_str());
                                if !echo && !text.is_empty() {
                                    state.incoming_clipboard = Some(ClipboardTextDto {
                                        revision: state.clipboard_revision,
                                        text: text.clone(),
                                    });
                                }
                                state.last_clipboard_text = Some(text.clone());
                            }
                            ClipboardItem::Image {
                                width,
                                height,
                                ref mut rgba,
                            } => {
                                let mut bytes = std::mem::take(rgba);
                                if state.capabilities.clipboard_image {
                                    let hash = image_echo_hash(width, height, &bytes);
                                    let echo = state.last_clipboard_image
                                        == Some(ClipboardImageEcho {
                                            width,
                                            height,
                                            hash,
                                        });
                                    if !echo {
                                        state.incoming_clipboard_image =
                                            Some(QueuedClipboardImage {
                                                revision: state.clipboard_revision,
                                                width,
                                                height,
                                                rgba: bytes,
                                            });
                                    } else {
                                        wipe_bytes(&mut bytes);
                                    }
                                    state.last_clipboard_image = Some(ClipboardImageEcho {
                                        width,
                                        height,
                                        hash,
                                    });
                                } else {
                                    wipe_bytes(&mut bytes);
                                }
                            }
                            ClipboardItem::Files(ref entries) => {
                                if state.clipboard_access.files_read && !entries.is_empty() {
                                    let mapped: Vec<ClipboardFileEntryDto> = entries
                                        .iter()
                                        .map(|entry| ClipboardFileEntryDto {
                                            share: entry.share,
                                            source: entry.source,
                                            version: entry.version,
                                            size: entry.size,
                                            sha256: format_sha256_hex(&entry.sha256),
                                            name: entry.name.clone(),
                                        })
                                        .collect();
                                    while state.incoming_clipboard_files.len()
                                        >= MAX_CLIPBOARD_FILE_OFFERS
                                    {
                                        state.incoming_clipboard_files.pop_front();
                                    }
                                    state.incoming_clipboard_files.push_back(
                                        ClipboardFileOfferDto {
                                            revision: state.clipboard_revision,
                                            entries: mapped,
                                        },
                                    );
                                }
                            }
                        }
                    }
                    let (event, service) = match ev {
                        ChannelEvent::Bound(route) => {
                            let svc = route.service();
                            state.routes.set(route, None);
                            match svc {
                                Service::Playback => state.audio_playback_enabled = true,
                                Service::Microphone => state.audio_mic_enabled = true,
                                Service::Clipboard => {}
                                Service::Input => {
                                    if !state.input_arrived(Instant::now()) {
                                        let service = Some(service_str(svc).to_owned());
                                        return Ok(state.poll_projection("stopped", service));
                                    }
                                }
                                Service::WebAuthn => {
                                    let route = state.routes.webauthn.clone();
                                    if let (Some(channels), Some(route)) =
                                        (state.channels.as_mut(), route)
                                    {
                                        let mut controller = lock(&state.controller);
                                        let _ = channels.send_webauthn_version(
                                            &mut controller,
                                            &route,
                                            WEBAUTHN_VERSION_V1,
                                        );
                                    }
                                }
                            }
                            ("bound", Some(service_str(svc).to_owned()))
                        }
                        ChannelEvent::Stopped(route) => {
                            let svc = route.service();
                            // An answer that came too late has a route that never was in use.
                            let used = state.routes.input.as_ref() == Some(&route);
                            state.routes.clear_matching(&route);
                            match svc {
                                Service::Playback => {
                                    state.audio_playback_enabled = false;
                                    state.clear_audio_queue();
                                }
                                Service::Microphone => state.audio_mic_enabled = false,
                                Service::Clipboard => {
                                    state.clipboard_access = ClipboardAccess::default();
                                    state.clipboard_copy_pending = false;
                                    state.last_clipboard_text = None;
                                    state.last_clipboard_image = None;
                                    state.incoming_clipboard = None;
                                    state.incoming_clipboard_image = None;
                                    state.incoming_clipboard_files.clear();
                                }
                                Service::Input => {
                                    let _ = lock(&state.controller).emergency_release();
                                    if used {
                                        state.input_ended(Instant::now());
                                    }
                                }
                                Service::WebAuthn => {
                                    state.abort_web_authn_local(WebAuthnCancelReason::Disconnected);
                                }
                            }
                            ("stopped", Some(service_str(svc).to_owned()))
                        }
                        ChannelEvent::Refused(svc) => {
                            match svc {
                                Service::Playback => {
                                    state.audio_playback_enabled = false;
                                    state.clear_audio_queue();
                                }
                                Service::Microphone => state.audio_mic_enabled = false,
                                Service::Clipboard => {
                                    state.clipboard_access = ClipboardAccess::default();
                                    state.clipboard_copy_pending = false;
                                    state.last_clipboard_text = None;
                                    state.last_clipboard_image = None;
                                    state.incoming_clipboard = None;
                                    state.incoming_clipboard_image = None;
                                    state.incoming_clipboard_files.clear();
                                }
                                Service::Input => state.input_refused(Instant::now()),
                                Service::WebAuthn => {
                                    state.abort_web_authn_local(WebAuthnCancelReason::Disconnected);
                                }
                            }
                            ("refused", Some(service_str(svc).to_owned()))
                        }
                        ChannelEvent::Received(route) => {
                            let svc = route.service();
                            let mut playback: Option<(Vec<i16>, Instant)> = None;
                            if svc == Service::Playback
                                && state.audio_playback_enabled
                                && let Some(channels) = state.channels.as_mut()
                            {
                                let controller = lock(&state.controller);
                                let _ = channels.play_with_started(
                                    &controller,
                                    &route,
                                    |pcm, started| {
                                        playback = Some((pcm.to_vec(), started));
                                        Ok(())
                                    },
                                );
                            }
                            if let Some((pcm, started)) = playback {
                                state.enqueue_audio_block_at(pcm, started);
                            }
                            if svc == Service::WebAuthn {
                                drain_web_authn_records(state, &route);
                            }
                            ("received", Some(service_str(svc).to_owned()))
                        }
                        ChannelEvent::Superseded => ("superseded", None),
                        ChannelEvent::Other(bytes) => match (bytes.get(..4), bytes.get(5)) {
                            (Some(b"RWBN"), Some(5 | 6)) => {
                                let request = state
                                    .pending_video_reply
                                    .as_ref()
                                    .and_then(|pending| pending.presentation_request);
                                let (event, service) = finish_pending_video_reply(state, &bytes);
                                let mut poll = state.poll_projection(event, service);
                                if event != "other" {
                                    poll.presentation_request = request;
                                }
                                return Ok(poll);
                            }
                            (Some(b"RWBN"), Some(7 | 8 | 11)) => {
                                match finish_pending_file_reply(state, &bytes) {
                                    PendingFileReplyOutcome::Handled => ("file", None),
                                    PendingFileReplyOutcome::Unmatched => ("other", None),
                                    PendingFileReplyOutcome::ConnectionLost(projection) => {
                                        return Ok(projection);
                                    }
                                }
                            }
                            (Some(b"RWFT"), _) => match handle_file_data_record(state, &bytes) {
                                PendingFileReplyOutcome::Handled => ("file", None),
                                PendingFileReplyOutcome::Unmatched => ("other", None),
                                PendingFileReplyOutcome::ConnectionLost(projection) => {
                                    return Ok(projection);
                                }
                            },
                            _ => ("other", None),
                        },
                    };
                    Ok(state.poll_projection(event, service))
                }
                Err(_) => Ok(handle_connection_lost(state)),
            }
        })
        .ok_or_else(|| "unknown or closed Work session handle".to_owned())?
}

/// Dispatches a typed channel lifecycle control command (`work_audio`,
/// `work_clipboard`, `work_input`, `work_video`, `work_files`, or window action)
/// over the live Work session handle.
pub fn control_channel(handle: i64, op_json: &str) -> Result<SessionSnapshotDto, String> {
    if op_json.len() > 32 * 1024 {
        return Err("channel command exceeds size limit".to_owned());
    }
    let op: ChannelOp =
        serde_json::from_str(op_json).map_err(|_| "invalid Work channel command".to_owned())?;
    SESSIONS
        .with(handle, |state| {
            match op {
                ChannelOp::BeginAudio { direction } => {
                    let dir = parse_audio_direction(&direction)?;
                    if dir == AudioDirection::Microphone && !state.capabilities.microphone {
                        return Err(
                            "host does not advertise isolated microphone support".to_owned()
                        );
                    }
                    let channels = state
                        .channels
                        .as_mut()
                        .ok_or_else(|| "Work TLS channels are not connected".to_owned())?;
                    let mut controller = lock(&state.controller);
                    channels
                        .begin_audio(&mut controller, dir)
                        .map_err(|err| format!("begin audio failed: {err:?}"))?;
                    match dir {
                        AudioDirection::Playback => state.audio_playback_enabled = true,
                        AudioDirection::Microphone => state.audio_mic_enabled = true,
                    }
                }
                ChannelOp::StopAudio { direction } => {
                    let dir = parse_audio_direction(&direction)?;
                    {
                        let mut controller = lock(&state.controller);
                        controller.stop_audio(match dir {
                            AudioDirection::Playback => PolicyAudioDirection::Playback,
                            AudioDirection::Microphone => PolicyAudioDirection::Microphone,
                        });
                    }
                    match dir {
                        AudioDirection::Playback => {
                            state.audio_playback_enabled = false;
                            state.clear_audio_queue();
                        }
                        AudioDirection::Microphone => state.audio_mic_enabled = false,
                    }
                    if let Some(channels) = state.channels.as_mut() {
                        let mut controller = lock(&state.controller);
                        let _ = channels.sync(&mut controller);
                    }
                }
                ChannelOp::BeginClipboard {
                    read,
                    write,
                    files_read,
                    files_write,
                    interleaved,
                } => {
                    let channels = state
                        .channels
                        .as_mut()
                        .ok_or_else(|| "Work TLS channels are not connected".to_owned())?;
                    let access = ClipboardAccess {
                        read,
                        write,
                        files_read,
                        files_write,
                    };
                    let baseline = ClipboardRevision::new(state.clipboard_revision.max(1))
                        .ok_or_else(|| "invalid clipboard revision".to_owned())?;
                    let mut controller = lock(&state.controller);
                    let res = if interleaved {
                        channels.begin_interleaved_clipboard(&mut controller, access, baseline)
                    } else {
                        channels.begin_clipboard(&mut controller, access, baseline)
                    };
                    res.map_err(|err| format!("begin clipboard failed: {err:?}"))?;
                    state.clipboard_access = access;
                }
                ChannelOp::StopClipboard => {
                    let mut controller = lock(&state.controller);
                    controller.stop_clipboard();
                    state.clipboard_access = ClipboardAccess::default();
                    state.clipboard_copy_pending = false;
                    state.last_clipboard_text = None;
                    state.last_clipboard_image = None;
                    state.incoming_clipboard = None;
                    state.incoming_clipboard_image = None;
                    state.incoming_clipboard_files.clear();
                    if let Some(channels) = state.channels.as_mut() {
                        let _ = channels.sync(&mut controller);
                    }
                }
                ChannelOp::CopyText { text } => {
                    copy_clipboard_text_locked(state, text)?;
                }
                ChannelOp::BeginInput {
                    window,
                    incarnation,
                } => {
                    if negotiation_busy(state) {
                        return Err("Work channel negotiation is already in progress".to_owned());
                    }
                    let key = SurfaceKey::new(WindowId::new(window), Incarnation::new(incarnation));
                    if state.video.is_some() && !state.presented_surfaces.contains_key(&key) {
                        return Err("surface has not confirmed a rendered video frame".to_owned());
                    }
                    let channels = state
                        .channels
                        .as_mut()
                        .ok_or_else(|| "Work TLS channels are not connected".to_owned())?;
                    let mut controller = lock(&state.controller);
                    channels
                        .begin_input(&mut controller, key)
                        .map_err(|err| format!("begin input failed: {err:?}"))?;
                }
                ChannelOp::WindowAction {
                    window,
                    incarnation,
                    action,
                    width,
                    height,
                } => {
                    let key = SurfaceKey::new(WindowId::new(window), Incarnation::new(incarnation));
                    let win_action = match action.as_str() {
                        "resize" => WindowAction::Resize { width, height },
                        "minimize" => WindowAction::Minimize,
                        "close" => WindowAction::Close,
                        _ => return Err("unsupported window action".to_owned()),
                    };
                    let id = {
                        let mut controller = lock(&state.controller);
                        controller
                            .queue_action(key, win_action)
                            .map_err(|err| format!("window action refused: {err:?}"))?
                    };
                    let mut controller = lock(&state.controller);
                    controller
                        .dispatch(id)
                        .map_err(|err| format!("window action dispatch failed: {err:?}"))?;
                }
                ChannelOp::CancelTransfer { transfer_id } => {
                    cancel_file_locked(state, transfer_id);
                }
                ChannelOp::BeginVideo {
                    workspace,
                    presentation_request,
                } => {
                    begin_video_locked(state, workspace, presentation_request)?;
                }
                ChannelOp::ConfirmVideoPresented {
                    window,
                    incarnation,
                    revision,
                } => {
                    if window == 0 || incarnation == 0 || revision == 0 {
                        return Err("invalid video presentation confirmation".to_owned());
                    }
                    if state.video.is_none() {
                        return Err("Work video is not attached".to_owned());
                    }
                    let key = SurfaceKey::new(WindowId::new(window), Incarnation::new(incarnation));
                    let valid_rev = state
                        .last_decoded_revision
                        .get(&key)
                        .is_some_and(|&decoded| revision <= decoded);
                    if !valid_rev {
                        return Err("video presentation revision has not been decoded".to_owned());
                    }
                    let in_snapshot = lock(&state.controller)
                        .snapshot()
                        .is_some_and(|snap| snap.surfaces.iter().any(|s| s.key == key));
                    if !in_snapshot {
                        return Err("presented surface is not in the current snapshot".to_owned());
                    }
                    state.presented_surfaces.insert(key, revision);
                    state.picture_shown(key);
                    if let Some(took) = state.picture.shown(Instant::now()) {
                        let line =
                            format!("first picture {} ms after the PC's yes", took.as_millis());
                        state.log_picture(false, &line);
                    }
                }
                ChannelOp::VideoSurfaceBlanked {
                    window,
                    incarnation,
                } => {
                    if window == 0 || incarnation == 0 {
                        state.presented_surfaces.clear();
                    } else {
                        let key =
                            SurfaceKey::new(WindowId::new(window), Incarnation::new(incarnation));
                        state.presented_surfaces.remove(&key);
                    }
                    let stop_input = if window == 0 || incarnation == 0 {
                        true
                    } else {
                        let key =
                            SurfaceKey::new(WindowId::new(window), Incarnation::new(incarnation));
                        lock(&state.controller).focused() == Some(key)
                    };
                    if stop_input {
                        state.stop_input();
                    }
                }
                ChannelOp::StopVideo => {
                    state.video = None;
                    state.pending_video_reply = None;
                    state.clear_video_queue();
                    state.clear_video_presentation();
                    state.keyframe_requested = false;
                    let mut controller = lock(&state.controller);
                    let _ = controller.stop_video();
                    if let Some(channels) = state.channels.as_mut() {
                        let _ = channels.sync(&mut controller);
                    }
                }
                ChannelOp::RequestKeyframe => {
                    state.clear_video_queue();
                    state.keyframe_requested = true;
                    let _ = maybe_send_keyframe_request(state);
                }
                ChannelOp::NextWindow => state.front.choose_next(Instant::now()),
                ChannelOp::FindWindow => state.front.find_new(),
                ChannelOp::ChooseWindow => state.choose_window(Instant::now()),
                ChannelOp::BeginWebAuthn => {
                    let channels = state
                        .channels
                        .as_mut()
                        .ok_or_else(|| "Work TLS channels are not connected".to_owned())?;
                    let mut controller = lock(&state.controller);
                    channels
                        .begin_webauthn(&mut controller)
                        .map_err(|err| format!("begin WebAuthn failed: {err:?}"))?;
                    drop(controller);
                    state.web_authn_cancel = None;
                }
                ChannelOp::StopWebAuthn => {
                    let route = state.routes.webauthn.take();
                    let pending = state.web_authn_pending.take();
                    if let Some(pending) = pending.as_ref() {
                        state.web_authn_cancel = Some(WebAuthnCancelNotice {
                            ceremony_id: pending.ceremony_id,
                            reason: WebAuthnCancelReason::UserCancelled,
                        });
                    }
                    let mut controller = lock(&state.controller);
                    if let Some(channels) = state.channels.as_mut() {
                        if let (Some(pending), Some(route)) = (pending.as_ref(), route.as_ref()) {
                            let _ = channels.send_webauthn_cancel(
                                &mut controller,
                                route,
                                pending.ceremony_id,
                                WebAuthnCancelReason::UserCancelled,
                            );
                        }
                        controller.stop_webauthn();
                        let _ = channels.sync(&mut controller);
                    } else {
                        controller.stop_webauthn();
                    }
                }
            }
            Ok(state.project_snapshot())
        })
        .ok_or_else(|| "unknown or closed Work session handle".to_owned())?
}

/// Queues a picture for Java's decoder, or returns `false` when the full queue has no room for
/// it. Room comes only from pictures that a later keyframe of their surface replaces. Giving
/// up any other picture would hand the decoder deltas whose reference it never saw.
fn push_video_frame(
    frames: &mut VecDeque<QueuedVideoFrame>,
    total_bytes: &mut usize,
    frame: QueuedVideoFrame,
) -> bool {
    if frame.bytes.is_empty() || frame.bytes.len() > MAX_SINGLE_VIDEO_FRAME_BYTES {
        return false;
    }
    let full = |frames: &VecDeque<QueuedVideoFrame>, total_bytes: usize| {
        frames.len() >= MAX_VIDEO_QUEUE_FRAMES
            || total_bytes.saturating_add(frame.bytes.len()) > MAX_VIDEO_QUEUE_BYTES
    };
    if full(frames, *total_bytes) {
        let mut restarted: Vec<SurfaceKeyDto> = Vec::new();
        restarted.extend(frame.idr.then_some(frame.surface));
        for index in (0..frames.len()).rev() {
            let (surface, idr) = (frames[index].surface, frames[index].idr);
            if restarted.contains(&surface) {
                // The removed picture is wiped by `QueuedVideoFrame::drop`.
                if let Some(replaced) = frames.remove(index) {
                    *total_bytes = total_bytes.saturating_sub(replaced.bytes.len());
                }
            } else if idr {
                restarted.push(surface);
            }
        }
        if full(frames, *total_bytes) {
            return false;
        }
    }
    *total_bytes = total_bytes.saturating_add(frame.bytes.len());
    frames.push_back(frame);
    true
}

fn codec_id(format: u32) -> Option<u8> {
    const VIDEO_FORMAT_MASK_H264: u32 = 0x000F;
    const VIDEO_FORMAT_MASK_H265: u32 = 0x0F00;
    const VIDEO_FORMAT_MASK_AV1: u32 = 0xF000;
    if format & VIDEO_FORMAT_MASK_H264 != 0 {
        Some(1)
    } else if format & VIDEO_FORMAT_MASK_H265 != 0 {
        Some(2)
    } else if format & VIDEO_FORMAT_MASK_AV1 != 0 {
        Some(3)
    } else {
        None
    }
}

fn codec_str(codec: u8) -> &'static str {
    match codec {
        1 => "h264",
        2 => "hevc",
        3 => "av1",
        _ => "unknown",
    }
}

/// Parses the 32-byte host-to-client `RWVD` record header on the live Work TLS
/// socket and returns `(window, incarnation, payload)`. Reserved bytes,
/// version, generation and zero identifiers are all rejected.
fn parse_rwvd(bytes: &[u8], generation: u64) -> Option<(u64, u64, &[u8])> {
    const HEADER: usize = 32;
    if bytes.len() <= HEADER
        || !bytes.starts_with(b"RWVD")
        || bytes[4] != 1
        || bytes[5] != 0
        || bytes[6] != 0
        || bytes[7] != 0
    {
        return None;
    }
    let record_generation = u64::from_le_bytes(bytes[8..16].try_into().ok()?);
    let window = u64::from_le_bytes(bytes[16..24].try_into().ok()?);
    let incarnation = u64::from_le_bytes(bytes[24..32].try_into().ok()?);
    if generation == 0 || record_generation != generation || window == 0 || incarnation == 0 {
        return None;
    }
    let payload = &bytes[HEADER..];
    if payload.is_empty() {
        return None;
    }
    Some((window, incarnation, payload))
}

/// Initiates authenticated `RWBN` kind `5` / `6` Work video negotiation on the live transport.
pub fn begin_video(handle: i64, workspace: bool) -> Result<SessionSnapshotDto, String> {
    SESSIONS
        .with(handle, |state| {
            begin_video_locked(state, workspace, None)?;
            Ok(state.project_snapshot())
        })
        .ok_or_else(|| "unknown or closed Work session handle".to_owned())?
}

/// Binds a negotiated [`WorkVideo`] receiver directly in unit tests.
#[cfg(test)]
pub fn attach_video(handle: i64, video: WorkVideo) -> Result<(), String> {
    SESSIONS
        .with(handle, |state| {
            state.video = Some(video);
            state.clear_video_queue();
            state.clear_video_presentation();
            Ok(())
        })
        .ok_or_else(|| "unknown or closed Work session handle".to_owned())?
}

/// Feeds one authenticated Work video packet into the attached receiver and
/// queues the resulting encoded access unit for Java's `MediaCodec` drain.
/// Queued deltas are dropped immediately when an independent picture is needed.
pub fn feed_video_packet(
    handle: i64,
    window_id: u64,
    incarnation: u64,
    packet: &[u8],
    now_us: u64,
) -> Result<VideoFeedProjection, String> {
    let key = SurfaceKey::new(WindowId::new(window_id), Incarnation::new(incarnation));
    SESSIONS
        .with(handle, |state| state.feed_video(key, packet, now_us))
        .ok_or_else(|| "unknown or closed Work session handle".to_owned())?
}

fn frame_meta(frame: &QueuedVideoFrame) -> VideoFrameMetaDto {
    VideoFrameMetaDto {
        window: frame.surface.window,
        incarnation: frame.surface.incarnation,
        codec: codec_str(frame.codec).to_owned(),
        width: frame.width,
        height: frame.height,
        timestamp_us: frame.timestamp_us,
        idr: frame.idr,
        revision: frame.revision,
        frame_number: frame.frame_number,
        length: frame.bytes.len(),
    }
}

/// Returns the metadata of the oldest queued encoded video access unit without
/// draining it, so Java can size its reusable drain buffer exactly.
pub fn peek_video_frame(handle: i64) -> Result<Option<VideoFrameMetaDto>, String> {
    SESSIONS
        .with(handle, |state| {
            Ok(state.video_frames.front().map(frame_meta))
        })
        .ok_or_else(|| "unknown or closed Work session handle".to_owned())?
}

/// Copies the oldest queued encoded video access unit into `out` and returns
/// its metadata, or `None` when no frame is queued. The queued native bytes are
/// wiped as soon as they are copied.
pub fn drain_video_frame(handle: i64, out: &mut [u8]) -> Result<Option<VideoFrameMetaDto>, String> {
    SESSIONS
        .with(handle, |state| {
            let Some(front) = state.video_frames.front() else {
                return Ok(None);
            };
            if out.len() < front.bytes.len() {
                return Err("video drain buffer too small".to_owned());
            }
            let frame = state
                .video_frames
                .pop_front()
                .ok_or_else(|| "no queued video frame".to_owned())?;
            state.video_bytes = state.video_bytes.saturating_sub(frame.bytes.len());
            out[..frame.bytes.len()].copy_from_slice(&frame.bytes);
            let meta = frame_meta(&frame);
            // `frame` is dropped here, wiping its private native bytes.
            Ok(Some(meta))
        })
        .ok_or_else(|| "unknown or closed Work session handle".to_owned())?
}

fn playback_remaining_ns(now: Instant, received_at: Instant) -> u64 {
    let elapsed = now.saturating_duration_since(received_at);
    PLAYBACK_EXPIRY
        .saturating_sub(elapsed)
        .as_nanos()
        .min(u128::from(u64::MAX)) as u64
}

/// Copies the oldest queued 5 ms stereo playback block into the caller's
/// destination and reports its conservative remaining playout budget. Expired
/// blocks are dropped and wiped without invoking `copy`.
fn drain_audio_block_with(
    handle: i64,
    capacity: usize,
    copy: impl FnOnce(&[i16]) -> Result<(), String>,
) -> Result<(usize, u64), String> {
    SESSIONS
        .with(handle, |state| {
            let now = Instant::now();
            state.purge_stale_audio_blocks(now);
            let Some(front) = state.audio_blocks.front() else {
                return Ok((0, 0));
            };
            if capacity < front.samples.len() {
                return Err("audio drain buffer too small".to_owned());
            }
            let remaining_ns = playback_remaining_ns(now, front.received_at);
            if remaining_ns == 0 {
                // Defensive: never emit a block whose budget is already spent.
                state.audio_blocks.pop_front();
                return Ok((0, 0));
            }
            copy(&front.samples)?;
            let block = state
                .audio_blocks
                .pop_front()
                .ok_or_else(|| "no queued audio block".to_owned())?;
            let count = block.samples.len();
            // `block` is dropped here, wiping its private native samples.
            Ok((count, remaining_ns))
        })
        .ok_or_else(|| "unknown or closed Work session handle".to_owned())?
}

/// Copies the oldest queued 5 ms stereo playback block into `out` and returns
/// its sample count, or 0 when no block is queued or all queued blocks expired.
pub fn drain_audio_block(handle: i64, out: &mut [i16]) -> Result<usize, String> {
    let result = drain_audio_block_with(handle, out.len(), |samples| {
        out[..samples.len()].copy_from_slice(samples);
        Ok(())
    })
    .map(|(count, _remaining_ns)| count);
    let Ok(count) = result else {
        return result;
    };
    if count == 0 {
        wipe_audio(out);
    }
    result
}

/// Notes a deliberate local clipboard change that did not travel to the host (for
/// example copying a one-use browser invitation code). Discards older queued inbound
/// text and RGBA images while preserving explicit clipboard file offers and echo
/// markers, and advances the local clipboard ordering revision so later inbound
/// items are accepted while already-polled older revisions remain stale. Never sends
/// clipboard content or reads the local clipboard.
pub fn note_local_clipboard_change(handle: i64) -> Result<u64, String> {
    SESSIONS
        .with(handle, |state| {
            state.incoming_clipboard = None;
            state.incoming_clipboard_image = None;
            state.clipboard_revision = state.clipboard_revision.saturating_add(1);
            Ok(state.clipboard_revision)
        })
        .ok_or_else(|| "unknown or closed Work session handle".to_owned())?
}

/// Takes the most recent granted incoming clipboard text item, if any.
pub fn poll_clipboard(handle: i64) -> Result<Option<ClipboardTextDto>, String> {
    SESSIONS
        .with(handle, |state| {
            if !state.clipboard_access.read {
                state.incoming_clipboard = None;
                return Ok(None);
            }
            Ok(state.incoming_clipboard.take())
        })
        .ok_or_else(|| "unknown or closed Work session handle".to_owned())?
}

fn copy_clipboard_text_locked(state: &mut WorkSessionState, text: String) -> Result<(), String> {
    ClipboardItem::Text(text.clone())
        .validate()
        .map_err(|_| "clipboard text is invalid or exceeds the 1 MiB limit".to_owned())?;
    if !state.clipboard_access.write {
        return Err("Work clipboard write access is not granted".to_owned());
    }
    let (Some(channels), Some(route)) = (state.channels.as_mut(), state.routes.clipboard.as_ref())
    else {
        return Err("Work clipboard route is not active".to_owned());
    };
    let next_rev = state.clipboard_revision.saturating_add(1);
    let rev =
        ClipboardRevision::new(next_rev).ok_or_else(|| "invalid clipboard revision".to_owned())?;
    let mut payload = Some(ClipboardItem::Text(text.clone()));
    let mut controller = lock(&state.controller);
    let interleaved = route.interleaved();
    let res = if interleaved {
        channels.queue_copy(
            &mut controller,
            route,
            rev,
            ClipboardFormat::Text,
            |_, _| {
                payload
                    .take()
                    .ok_or(nightjar_core::work_clipboard::Error::Unavailable)
            },
        )
    } else {
        channels.copy(
            &mut controller,
            route,
            rev,
            ClipboardFormat::Text,
            |_, _| {
                payload
                    .take()
                    .ok_or(nightjar_core::work_clipboard::Error::Unavailable)
            },
        )
    };
    res.map_err(|err| format!("clipboard copy failed: {err:?}"))?;
    if interleaved {
        match channels.flush_clipboard(&mut controller, route) {
            Ok(true) => state.clipboard_copy_pending = false,
            Ok(false) => state.clipboard_copy_pending = true,
            Err(_) => state.clipboard_copy_pending = false,
        }
    }
    state.clipboard_revision = next_rev;
    // Remember what we sent so an echoed paste is never written back locally.
    state.last_clipboard_text = Some(text);
    Ok(())
}

/// Drains the next granted incoming clipboard file offer for explicit user consent (`RWBN` kind `7`).
pub fn poll_clipboard_file_offer(handle: i64) -> Result<Option<ClipboardFileOfferDto>, String> {
    SESSIONS
        .with(handle, |state| {
            if !state.clipboard_access.files_read {
                state.incoming_clipboard_files.clear();
                return Ok(None);
            }
            Ok(state.incoming_clipboard_files.pop_front())
        })
        .ok_or_else(|| "unknown or closed Work session handle".to_owned())?
}

/// Announces one or more client-selected files over the active granted clipboard route (`RWCB`
/// `Files`) before negotiating `RWBN` kind `7` clipboard upload transfers.
pub fn copy_clipboard_files(
    handle: i64,
    entries_dto: Vec<ClipboardFileEntryDto>,
) -> Result<SessionSnapshotDto, String> {
    if entries_dto.is_empty() {
        return Err("clipboard file offer must contain at least one entry".to_owned());
    }
    let mut entries = Vec::with_capacity(entries_dto.len());
    for dto in entries_dto {
        entries.push(ClipboardFileEntry {
            share: dto.share,
            source: dto.source,
            version: dto.version,
            size: dto.size,
            sha256: parse_sha256_hex(&dto.sha256)?,
            name: dto.name,
        });
    }
    let offered_sources: Vec<u64> = entries.iter().map(|entry| entry.source).collect();
    let item = ClipboardItem::Files(entries);
    item.validate()
        .map_err(|_| "clipboard file offer entries are invalid".to_owned())?;
    SESSIONS
        .with(handle, |state| {
            if !state.clipboard_access.files_write {
                return Err("Work clipboard file write access is not granted".to_owned());
            }
            if offered_sources
                .iter()
                .any(|source| state.cancelled_file_preparations.contains(source))
            {
                return Err("file transfer was cancelled".to_owned());
            }
            let (Some(channels), Some(route)) =
                (state.channels.as_mut(), state.routes.clipboard.as_ref())
            else {
                return Err("Work clipboard route is not active".to_owned());
            };
            let next_rev = state.clipboard_revision.saturating_add(1);
            let rev = ClipboardRevision::new(next_rev)
                .ok_or_else(|| "invalid clipboard revision".to_owned())?;
            let mut payload = Some(item);
            let mut controller = lock(&state.controller);
            let interleaved = route.interleaved();
            let res = if interleaved {
                channels.queue_copy(
                    &mut controller,
                    route,
                    rev,
                    ClipboardFormat::Files,
                    |_, _| {
                        payload
                            .take()
                            .ok_or(nightjar_core::work_clipboard::Error::Unavailable)
                    },
                )
            } else {
                channels.copy(
                    &mut controller,
                    route,
                    rev,
                    ClipboardFormat::Files,
                    |_, _| {
                        payload
                            .take()
                            .ok_or(nightjar_core::work_clipboard::Error::Unavailable)
                    },
                )
            };
            res.map_err(|err| format!("clipboard file offer copy failed: {err:?}"))?;
            if interleaved {
                match channels.flush_clipboard(&mut controller, route) {
                    Ok(true) => state.clipboard_copy_pending = false,
                    Ok(false) => state.clipboard_copy_pending = true,
                    Err(_) => state.clipboard_copy_pending = false,
                }
            }
            state.clipboard_revision = next_rev;
            Ok(state.project_snapshot())
        })
        .ok_or_else(|| "unknown or closed Work session handle".to_owned())?
}

/// Copies local clipboard text to the host through the active granted
/// clipboard route, suppressing its later echo.
pub fn copy_clipboard_text(handle: i64, text: &str) -> Result<SessionSnapshotDto, String> {
    SESSIONS
        .with(handle, |state| {
            copy_clipboard_text_locked(state, text.to_owned())?;
            Ok(state.project_snapshot())
        })
        .ok_or_else(|| "unknown or closed Work session handle".to_owned())?
}

fn cancel_file_locked(state: &mut WorkSessionState, transfer_id: u64) {
    let pending_matches = state
        .pending_file_reply
        .as_ref()
        .is_some_and(|pending| pending.id == transfer_id);
    // Cancel any reservation made before upload hashing/announcement/binding.
    // Unknown ids still get a bounded tombstone so queued Java workers cannot
    // announce or bind after an earlier user cancellation.
    let had_preparation = state.file_preparations.remove(&transfer_id).is_some();
    if had_preparation || (!state.file_transfers.contains_key(&transfer_id) && !pending_matches) {
        remember_cancelled_file_preparation(state, transfer_id);
    }
    let entry_snapshot = state.file_transfers.get(&transfer_id).map(|entry| {
        let stream = entry
            .transfer
            .as_ref()
            .and_then(FileTransfer::paired_stream)
            .or(entry.stream);
        (entry.phase, entry.transfer.is_some(), stream)
    });
    let entry_was_active = entry_snapshot.is_some_and(|(phase, _, _)| phase.is_active());
    let entry_resumable_with_binding = entry_snapshot.is_some_and(|(phase, paired, stream)| {
        phase == ManagedFilePhase::Resumable && (paired || stream.is_some())
    });
    let host_job = pending_matches || entry_was_active || entry_resumable_with_binding;
    let mut cancelled_remote = false;
    let mut transport_lost = false;
    if !pending_matches && host_job {
        let stream = entry_snapshot.and_then(|(_, _, stream)| stream);
        if state.capabilities.file_cancel
            && let Some(stream) = stream
        {
            if state.channels.is_none() {
                queue_pending_file_cancel(state, stream);
            } else if channels_transport_live(state) {
                let result = {
                    let channels = state.channels.as_mut().expect("checked channels");
                    channels.cancel_file_stream(&mut lock(&state.controller), stream)
                };
                match result {
                    Ok(()) => cancelled_remote = true,
                    Err(_) => {
                        queue_pending_file_cancel(state, stream);
                        transport_lost = true;
                    }
                }
            } else {
                queue_pending_file_cancel(state, stream);
                transport_lost = true;
            }
        }
    }
    if let Some(entry) = state.file_transfers.get_mut(&transfer_id) {
        entry.transfer = None;
        entry.stream = None;
        entry.committed_file = None;
        entry.phase = ManagedFilePhase::Cancelled;
        let event = entry.event("cancelled", None);
        emit_file_event(state, event);
    }
    let mut pending_waiting = false;
    if pending_matches {
        let old_stream = state
            .pending_file_reply
            .as_ref()
            .and_then(|pending| pending.old_stream);
        let mut reset = false;
        if old_stream.is_some()
            && retire_failed_file_stream(state, old_stream)
            && state.channels.is_some()
        {
            reset = true;
        }
        if !reset
            && state.capabilities.file_cancel
            && state.channels.is_some()
            && channels_transport_live(state)
        {
            if let Some(pending) = state.pending_file_reply.as_mut() {
                // Keep the negotiation slot reserved until its authenticated
                // reply arrives. No file I/O may follow a local cancellation.
                pending.cancelled = true;
            }
            pending_waiting = true;
        } else {
            state.pending_file_reply = None;
            if reset || (host_job && state.channels.is_some()) {
                transport_lost = true;
            }
        }
    } else if host_job && !cancelled_remote && state.channels.is_some() {
        // A legacy host cannot retire an individual route. Avoid issuing
        // a second transfer on a connection that may still have one.
        transport_lost = true;
    }
    if pending_waiting {
        return;
    }
    if transport_lost && state.channels.is_some() {
        let projection = handle_connection_lost(state);
        state.queued_connection_lost = Some(projection);
        return;
    }
    let keep_files = state.file_transfers.values().any(|entry| {
        entry.transfer.is_some()
            || entry.phase == ManagedFilePhase::Resumable
            || entry.phase == ManagedFilePhase::Negotiating
    });
    if !keep_files {
        lock(&state.controller).stop_files();
    }
}

/// Applies the host-advertised workstation capabilities and this device's live Tablet grant to
/// the session. Wheel, pen, clipboard image, download, microphone and desktop gates are enforced
/// in Rust as well as in Java.
pub fn set_capabilities(
    handle: i64,
    capabilities: WorkstationCapabilities,
    tablet_granted: bool,
) -> Result<SessionSnapshotDto, String> {
    SESSIONS
        .with(handle, |state| {
            state.capabilities = capabilities;
            state.tablet_granted = tablet_granted;
            if !capabilities.clipboard_image {
                state.incoming_clipboard_image = None;
            }
            if !capabilities.microphone {
                state.audio_mic_enabled = false;
                lock(&state.controller).stop_audio(PolicyAudioDirection::Microphone);
            }
            let route = state.routes.input.clone();
            let mic_route = if !capabilities.microphone {
                state.routes.microphone.take()
            } else {
                None
            };
            if let Some(channels) = state.channels.as_mut() {
                channels.set_capabilities(capabilities);
                let mut controller = lock(&state.controller);
                if (!capabilities.pen_input || !tablet_granted)
                    && let Some(route) = route
                {
                    let _ = channels.release_pen(&mut controller, &route);
                }
                if let Some(mic_route) = mic_route {
                    let _ = channels.stop(&mut controller, &mic_route);
                }
                let _ = channels.sync(&mut controller);
            }
            if state.capabilities.file_cancel && drain_pending_file_cancels(state) {
                let projection = handle_connection_lost(state);
                state.queued_connection_lost = Some(projection);
            }
            Ok(state.project_snapshot())
        })
        .ok_or_else(|| "unknown or closed Work session handle".to_owned())?
}

/// Sends one native scroll wheel event (`RWIP` kind `7`) over the active input route,
/// verifying that the explicit 64-bit `(window_id, incarnation)` matches the focused
/// (and, while video is active, confirmed-presented) surface.
pub fn send_wheel(
    handle: i64,
    window_id: u64,
    incarnation: u64,
    x: i32,
    y: i32,
    dx: i32,
    dy: i32,
) -> Result<bool, String> {
    if window_id == 0 || incarnation == 0 {
        return Err("wheel target surface id and incarnation must be nonzero".to_owned());
    }
    let target = SurfaceKey::new(WindowId::new(window_id), Incarnation::new(incarnation));
    let x = u32::try_from(x).map_err(|_| "wheel x coordinate is out of range".to_owned())?;
    let y = u32::try_from(y).map_err(|_| "wheel y coordinate is out of range".to_owned())?;
    let dx = i16::try_from(dx).map_err(|_| "wheel horizontal delta is out of range".to_owned())?;
    let dy = i16::try_from(dy).map_err(|_| "wheel vertical delta is out of range".to_owned())?;
    if dx == 0 && dy == 0 {
        return Ok(true);
    }
    SESSIONS
        .with(handle, |state| {
            if !state.capabilities.wheel_input {
                return Err("host does not advertise wheel input support".to_owned());
            }
            {
                let controller = lock(&state.controller);
                if controller.focused() != Some(target) {
                    return Err("wheel target surface does not match focused surface".to_owned());
                }
            }
            if state.video.is_some() && !state.presented_surfaces.contains_key(&target) {
                return Err("focused surface has not confirmed a rendered frame".to_owned());
            }
            let route = state
                .routes
                .input
                .clone()
                .ok_or_else(|| "Work input route is not active".to_owned())?;
            let channels = state
                .channels
                .as_mut()
                .ok_or_else(|| "Work TLS channels are not connected".to_owned())?;
            let mut controller = lock(&state.controller);
            channels
                .send_wheel(&mut controller, &route, x, y, dx, dy)
                .map_err(|err| format!("wheel input failed: {err:?}"))?;
            Ok(true)
        })
        .ok_or_else(|| "unknown or closed Work session handle".to_owned())?
}

/// Sends one native stylus/pen sample (`RWIP` kind `8`) over the active input route. Requires
/// both the host `pen_input` capability, the live Tablet peripheral grant, and an explicit 64-bit
/// `(window_id, incarnation)` matching the focused (and confirmed-presented) surface.
pub fn send_pen(
    handle: i64,
    window_id: u64,
    incarnation: u64,
    sample: PenSample,
) -> Result<bool, String> {
    if window_id == 0 || incarnation == 0 {
        return Err("pen target surface id and incarnation must be nonzero".to_owned());
    }
    let target = SurfaceKey::new(WindowId::new(window_id), Incarnation::new(incarnation));
    if sample.pressure > PEN_MAX_PRESSURE {
        return Err("pen pressure is out of range".to_owned());
    }
    if !(-PEN_MAX_TILT..=PEN_MAX_TILT).contains(&sample.tilt_x)
        || !(-PEN_MAX_TILT..=PEN_MAX_TILT).contains(&sample.tilt_y)
    {
        return Err("pen tilt is out of range".to_owned());
    }
    if sample.buttons & !PEN_BUTTON_MASK != 0 || sample.flags & !PEN_FLAG_MASK != 0 {
        return Err("pen button or flag mask is invalid".to_owned());
    }
    SESSIONS
        .with(handle, |state| {
            if !state.capabilities.pen_input {
                return Err("host does not advertise pen input support".to_owned());
            }
            if !state.tablet_granted {
                return Err("Tablet peripheral grant is required for pen input".to_owned());
            }
            if state.keep_pen(target, &sample) {
                return Ok(true);
            }
            {
                let controller = lock(&state.controller);
                if controller.focused() != Some(target) {
                    return Err("pen target surface does not match focused surface".to_owned());
                }
            }
            if state.video.is_some() && !state.presented_surfaces.contains_key(&target) {
                return Err("focused surface has not confirmed a rendered frame".to_owned());
            }
            let route = state
                .routes
                .input
                .clone()
                .ok_or_else(|| "Work input route is not active".to_owned())?;
            let channels = state
                .channels
                .as_mut()
                .ok_or_else(|| "Work TLS channels are not connected".to_owned())?;
            let mut controller = lock(&state.controller);
            channels
                .send_pen(&mut controller, &route, sample)
                .map_err(|err| format!("pen input failed: {err:?}"))?;
            Ok(true)
        })
        .ok_or_else(|| "unknown or closed Work session handle".to_owned())?
}

/// Releases a locally held stylus/pen contact with a clean zero-pressure lift record.
pub fn release_pen(handle: i64) -> Result<bool, String> {
    SESSIONS
        .with(handle, |state| {
            state.pen_left();
            let Some(route) = state.routes.input.clone() else {
                return Ok(false);
            };
            let Some(channels) = state.channels.as_mut() else {
                return Ok(false);
            };
            let mut controller = lock(&state.controller);
            channels
                .release_pen(&mut controller, &route)
                .map_err(|err| format!("pen release failed: {err:?}"))
        })
        .ok_or_else(|| "unknown or closed Work session handle".to_owned())?
}

/// Returns metadata for the pending incoming RGBA clipboard image, if the host advertised
/// `clipboard_image` and read access is granted.
pub fn peek_clipboard_image(handle: i64) -> Result<Option<ClipboardImageMetaDto>, String> {
    SESSIONS
        .with(handle, |state| {
            if !state.clipboard_access.read || !state.capabilities.clipboard_image {
                state.incoming_clipboard_image = None;
                return Ok(None);
            }
            Ok(state
                .incoming_clipboard_image
                .as_ref()
                .map(|image| ClipboardImageMetaDto {
                    revision: image.revision,
                    width: image.width,
                    height: image.height,
                    length: image.rgba.len(),
                }))
        })
        .ok_or_else(|| "unknown or closed Work session handle".to_owned())?
}

/// Copies the pending incoming RGBA clipboard image into `out` and clears it from native memory.
pub fn drain_clipboard_image(
    handle: i64,
    out: &mut [u8],
) -> Result<Option<ClipboardImageMetaDto>, String> {
    SESSIONS
        .with(handle, |state| {
            if !state.clipboard_access.read || !state.capabilities.clipboard_image {
                state.incoming_clipboard_image = None;
                return Ok(None);
            }
            let Some(front) = state.incoming_clipboard_image.as_ref() else {
                return Ok(None);
            };
            if out.len() < front.rgba.len() {
                return Err("clipboard image drain buffer too small".to_owned());
            }
            let image = state
                .incoming_clipboard_image
                .take()
                .ok_or_else(|| "no queued clipboard image".to_owned())?;
            out[..image.rgba.len()].copy_from_slice(&image.rgba);
            Ok(Some(ClipboardImageMetaDto {
                revision: image.revision,
                width: image.width,
                height: image.height,
                length: image.rgba.len(),
            }))
        })
        .ok_or_else(|| "unknown or closed Work session handle".to_owned())?
}

/// Copies one locally selected RGBA image to the host through the granted clipboard route.
pub fn copy_clipboard_image(
    handle: i64,
    width: u32,
    height: u32,
    rgba: &[u8],
) -> Result<SessionSnapshotDto, String> {
    copy_clipboard_image_owned(handle, width, height, rgba.to_vec())
}

fn expected_clipboard_image_len(width: u32, height: u32) -> Result<usize, String> {
    if width == 0
        || height == 0
        || width > MAX_CLIPBOARD_IMAGE_SIDE
        || height > MAX_CLIPBOARD_IMAGE_SIDE
    {
        return Err("clipboard image dimensions are out of range".to_owned());
    }
    let bytes = u64::from(width)
        .checked_mul(u64::from(height))
        .and_then(|px| px.checked_mul(4))
        .ok_or_else(|| "clipboard image dimensions overflow".to_owned())?;
    let len = usize::try_from(bytes)
        .map_err(|_| "clipboard image exceeds platform size limit".to_owned())?;
    if len == 0 || len > MAX_CLIPBOARD_IMAGE_RGBA_BYTES {
        return Err("clipboard image exceeds the 32 MiB limit".to_owned());
    }
    Ok(len)
}

fn copy_clipboard_image_owned(
    handle: i64,
    width: u32,
    height: u32,
    mut rgba: Vec<u8>,
) -> Result<SessionSnapshotDto, String> {
    let expected_len = match expected_clipboard_image_len(width, height) {
        Ok(len) => len,
        Err(err) => {
            wipe_bytes(&mut rgba);
            return Err(err);
        }
    };
    if rgba.len() != expected_len {
        wipe_bytes(&mut rgba);
        return Err("clipboard image pixel length does not match dimensions".to_owned());
    }
    let echo = ClipboardImageEcho {
        width,
        height,
        hash: image_echo_hash(width, height, &rgba),
    };
    let item = ClipboardItem::Image {
        width,
        height,
        rgba,
    };
    if item.validate().is_err() {
        return Err("clipboard image dimensions or pixel length are invalid".to_owned());
    }
    SESSIONS
        .with(handle, |state| {
            if !state.capabilities.clipboard_image {
                return Err("host does not advertise clipboard image support".to_owned());
            }
            if !state.clipboard_access.write {
                return Err("Work clipboard write access is not granted".to_owned());
            }
            let (Some(channels), Some(route)) =
                (state.channels.as_mut(), state.routes.clipboard.as_ref())
            else {
                return Err("Work clipboard route is not active".to_owned());
            };
            let next_rev = state.clipboard_revision.saturating_add(1);
            let rev = ClipboardRevision::new(next_rev)
                .ok_or_else(|| "invalid clipboard revision".to_owned())?;
            let mut payload = Some(item);
            let read = |_: ClipboardRevision, _: ClipboardFormat| {
                payload
                    .take()
                    .ok_or(nightjar_core::work_clipboard::Error::Unavailable)
            };
            let mut controller = lock(&state.controller);
            let interleaved = route.interleaved();
            let result = if interleaved {
                channels.queue_copy(&mut controller, route, rev, ClipboardFormat::Image, read)
            } else {
                channels.copy(&mut controller, route, rev, ClipboardFormat::Image, read)
            };
            result.map_err(|err| format!("clipboard image copy failed: {err:?}"))?;
            if interleaved {
                match channels.flush_clipboard(&mut controller, route) {
                    Ok(true) => state.clipboard_copy_pending = false,
                    Ok(false) => state.clipboard_copy_pending = true,
                    Err(_) => state.clipboard_copy_pending = false,
                }
            }
            state.clipboard_revision = next_rev;
            state.last_clipboard_image = Some(echo);
            Ok(state.project_snapshot())
        })
        .ok_or_else(|| "unknown or closed Work session handle".to_owned())?
}

struct BeginFileSpec<'a> {
    id: u64,
    direction: &'a str,
    share: u64,
    source: u64,
    version: u64,
    destination: u64,
    size: u64,
    sha256_hex: &'a str,
    policy_revision: u64,
    staging_path: &'a str,
    name: &'a str,
}

/// Begins one direct shared-folder transfer (`RWBN` kind `11`) using the host's typed selection
/// identifiers and a Java-owned staging file path.
#[allow(clippy::too_many_arguments)]
pub fn begin_direct_file(
    handle: i64,
    id: u64,
    direction: &str,
    share: u64,
    source: u64,
    version: u64,
    destination: u64,
    size: u64,
    sha256_hex: &str,
    policy_revision: u64,
    staging_path: &str,
    name: &str,
) -> Result<SessionSnapshotDto, String> {
    begin_direct_file_spec(
        handle,
        BeginFileSpec {
            id,
            direction,
            share,
            source,
            version,
            destination,
            size,
            sha256_hex,
            policy_revision,
            staging_path,
            name,
        },
    )
}

enum PreparedStagingFile {
    Download(std::fs::File),
    Upload(VerifiedUpload),
}

#[cfg(test)]
thread_local! {
    static TEST_UPLOAD_HASH_HOOK: std::cell::RefCell<Option<Box<dyn FnMut()>>> =
        std::cell::RefCell::new(None);
}

fn prepare_staging_file(
    direction: FileDirection,
    file: WorkFile,
    staging_path: &str,
) -> Result<PreparedStagingFile, String> {
    let std_file = std::fs::OpenOptions::new()
        .read(true)
        .write(direction == FileDirection::Download)
        .open(staging_path)
        .map_err(|_| "could not open the file staging path".to_owned())?;
    match direction {
        FileDirection::Download => Ok(PreparedStagingFile::Download(std_file)),
        FileDirection::Upload => {
            #[cfg(test)]
            TEST_UPLOAD_HASH_HOOK.with(|slot| {
                if let Some(hook) = slot.borrow_mut().as_mut() {
                    hook();
                }
            });
            let verified = VerifiedUpload::prepare(file, std_file).map_err(file_error_message)?;
            Ok(PreparedStagingFile::Upload(verified))
        }
    }
}

fn begin_direct_file_spec(
    handle: i64,
    spec: BeginFileSpec<'_>,
) -> Result<SessionSnapshotDto, String> {
    if spec.id == 0 || spec.policy_revision == 0 || spec.staging_path.is_empty() {
        return Err("file transfer id, policy revision or staging path is missing".to_owned());
    }
    let direction = match spec.direction.trim() {
        "download" => FileDirection::Download,
        "upload" => FileDirection::Upload,
        _ => return Err("unsupported file transfer direction".to_owned()),
    };
    let sha256 = parse_sha256_hex(spec.sha256_hex)?;
    let display = if spec.name.trim().is_empty() {
        "file".to_owned()
    } else {
        spec.name.to_owned()
    };
    let file = WorkFile {
        direction,
        share: spec.share,
        source: spec.source,
        version: spec.version,
        destination: spec.destination,
        size: spec.size,
        sha256,
    };
    file.validate().map_err(file_error_message)?;
    // Fast O(1) session pre-check and reservation under the lock before opening or hashing.
    SESSIONS
        .with(handle, |state| {
            if !state.pending_file_cancels.is_empty() {
                return Err("pending file cancellations must be delivered first".to_owned());
            }
            if negotiation_busy(state)
                || state
                    .file_transfers
                    .values()
                    .any(|entry| entry.phase.is_active())
            {
                return Err("finish or cancel the active file transfer first".to_owned());
            }
            if direction == FileDirection::Download && !state.capabilities.files_download {
                return Err("host does not advertise file download support".to_owned());
            }
            if state.channels.is_none() {
                return Err("Work TLS channels are not connected".to_owned());
            }
            reserve_file_preparation(state, spec.id, false)?;
            Ok(())
        })
        .ok_or_else(|| "unknown or closed Work session handle".to_owned())??;
    // Open and compute/verify full-file SHA-256 OUTSIDE SESSIONS.with so concurrent JNI calls
    // (video, input, clipboard, cancel, poll) are never blocked during large-file hashing.
    let prepared = match prepare_staging_file(direction, file, spec.staging_path) {
        Ok(prepared) => prepared,
        Err(error) => {
            let _ = SESSIONS.with(handle, |state| {
                state.file_preparations.remove(&spec.id);
            });
            return Err(error);
        }
    };
    SESSIONS
        .with(handle, |state| {
            if preparation_was_cancelled(state, spec.id) {
                state.file_preparations.remove(&spec.id);
                return Err("file transfer was cancelled".to_owned());
            }
            let checked = (|| -> Result<(), String> {
                if !state.pending_file_cancels.is_empty() {
                    return Err("pending file cancellations must be delivered first".to_owned());
                }
                if negotiation_busy(state)
                    || state
                        .file_transfers
                        .values()
                        .any(|entry| entry.phase.is_active())
                {
                    return Err("finish or cancel the active file transfer first".to_owned());
                }
                if direction == FileDirection::Download && !state.capabilities.files_download {
                    return Err("host does not advertise file download support".to_owned());
                }
                Ok(())
            })();
            if let Err(error) = checked {
                state.file_preparations.remove(&spec.id);
                return Err(error);
            }
            state.file_preparations.remove(&spec.id);
            let pending = {
                let channels = state
                    .channels
                    .as_mut()
                    .ok_or_else(|| "Work TLS channels are not connected".to_owned())?;
                let mut controller = lock(&state.controller);
                let pending = match prepared {
                    PreparedStagingFile::Download(std_file) => {
                        FilePending::new(controller.session(), state.stamp, file, std_file)
                    }
                    PreparedStagingFile::Upload(verified) => FilePending::new_verified_upload(
                        controller.session(),
                        state.stamp,
                        verified,
                    ),
                }
                .map_err(file_error_message)?;
                channels
                    .begin_direct_file(&mut controller, pending, spec.policy_revision)
                    .map_err(file_error_message)?
            };
            let entry = ManagedFile {
                id: spec.id,
                name: display,
                direction,
                file,
                transfer: None,
                stream: None,
                committed_file: None,
                phase: ManagedFilePhase::Negotiating,
                bytes_done: 0,
            };
            let event = entry.event("negotiating", None);
            state.file_transfers.insert(spec.id, entry);
            emit_file_event(state, event);
            state.pending_file_reply = Some(PendingFileReply {
                id: spec.id,
                cancelled: false,
                old_stream: None,
                kind: PendingFileKind::Direct(pending),
            });
            Ok(state.project_snapshot())
        })
        .ok_or_else(|| "unknown or closed Work session handle".to_owned())?
}

/// Begins one clipboard-offered file transfer (`RWBN` kind `7`) with explicit local consent.
/// Enforces `destination_id == source` for clipboard downloads and `destination_id == 1` for
/// clipboard uploads.
#[allow(clippy::too_many_arguments)]
pub fn begin_clipboard_file(
    handle: i64,
    id: u64,
    direction: &str,
    share: u64,
    source: u64,
    version: u64,
    destination: u64,
    size: u64,
    sha256_hex: &str,
    staging_path: &str,
    name: &str,
) -> Result<SessionSnapshotDto, String> {
    if id == 0 || staging_path.is_empty() {
        return Err("clipboard file transfer id or staging path is missing".to_owned());
    }
    let direction = match direction.trim() {
        "download" => FileDirection::Download,
        "upload" => FileDirection::Upload,
        _ => return Err("unsupported file transfer direction".to_owned()),
    };
    match direction {
        FileDirection::Download if destination != source => {
            return Err("clipboard download destination must equal source id".to_owned());
        }
        FileDirection::Upload if destination != CLIPBOARD_UPLOAD_DESTINATION_ID => {
            return Err("clipboard upload destination must be 1".to_owned());
        }
        _ => {}
    }
    let sha256 = parse_sha256_hex(sha256_hex)?;
    let display = if name.trim().is_empty() {
        "file".to_owned()
    } else {
        name.to_owned()
    };
    let file = WorkFile {
        direction,
        share,
        source,
        version,
        destination,
        size,
        sha256,
    };
    file.validate().map_err(file_error_message)?;
    let has_prepared = SESSIONS
        .with(handle, |state| {
            if !state.pending_file_cancels.is_empty() {
                return Err("pending file cancellations must be delivered first".to_owned());
            }
            if negotiation_busy(state)
                || state
                    .file_transfers
                    .values()
                    .any(|entry| entry.phase.is_active())
            {
                return Err("finish or cancel the active file transfer first".to_owned());
            }
            if state.routes.clipboard.is_none() {
                return Err("Work clipboard route is not active".to_owned());
            }
            match direction {
                FileDirection::Download if !state.clipboard_access.files_read => {
                    return Err("Work clipboard file read access is not granted".to_owned());
                }
                FileDirection::Upload if !state.clipboard_access.files_write => {
                    return Err("Work clipboard file write access is not granted".to_owned());
                }
                _ => {}
            }
            if state.channels.is_none() {
                return Err("Work TLS channels are not connected".to_owned());
            }
            reserve_file_preparation(state, id, true)
        })
        .ok_or_else(|| "unknown or closed Work session handle".to_owned())??;
    // Open and compute/verify full-file SHA-256 OUTSIDE SESSIONS.with so concurrent JNI calls
    // (video, input, clipboard, cancel, poll) are never blocked during large-file hashing.
    let prepared = if has_prepared {
        None
    } else {
        match prepare_staging_file(direction, file, staging_path) {
            Ok(prepared) => Some(prepared),
            Err(error) => {
                let _ = SESSIONS.with(handle, |state| {
                    state.file_preparations.remove(&id);
                });
                return Err(error);
            }
        }
    };
    SESSIONS
        .with(handle, |state| {
            if preparation_was_cancelled(state, id) {
                state.file_preparations.remove(&id);
                return Err("file transfer was cancelled".to_owned());
            }
            let checked = (|| -> Result<(), String> {
                if !state.pending_file_cancels.is_empty() {
                    return Err("pending file cancellations must be delivered first".to_owned());
                }
                if negotiation_busy(state)
                    || state
                        .file_transfers
                        .values()
                        .any(|entry| entry.phase.is_active())
                {
                    return Err("finish or cancel the active file transfer first".to_owned());
                }
                if state.routes.clipboard.is_none() {
                    return Err("Work clipboard route is not active".to_owned());
                }
                match direction {
                    FileDirection::Download if !state.clipboard_access.files_read => {
                        return Err("Work clipboard file read access is not granted".to_owned());
                    }
                    FileDirection::Upload if !state.clipboard_access.files_write => {
                        return Err("Work clipboard file write access is not granted".to_owned());
                    }
                    _ => {}
                }
                Ok(())
            })();
            if let Err(error) = checked {
                state.file_preparations.remove(&id);
                return Err(error);
            }
            let preparation = match state.file_preparations.remove(&id) {
                Some(preparation) => preparation,
                None => return Err("file transfer was cancelled".to_owned()),
            };
            let prepared = match (prepared, preparation.prepared_upload) {
                (Some(local), _) => local,
                (None, Some((prepared_file, prepared_upload))) => {
                    if prepared_file != file {
                        return Err("file transfer preparation no longer matches".to_owned());
                    }
                    prepared_upload
                }
                (None, None) => return Err("file transfer is not prepared".to_owned()),
            };
            let negotiation = {
                let channels = state
                    .channels
                    .as_mut()
                    .ok_or_else(|| "Work TLS channels are not connected".to_owned())?;
                let controller = lock(&state.controller);
                let pending = match prepared {
                    PreparedStagingFile::Download(std_file) => {
                        FilePending::new(controller.session(), state.stamp, file, std_file)
                    }
                    PreparedStagingFile::Upload(verified) => FilePending::new_verified_upload(
                        controller.session(),
                        state.stamp,
                        verified,
                    ),
                }
                .map_err(file_error_message)?;
                let tls = channels
                    .transport()
                    .binding()
                    .map_err(|_| "Work TLS binding unavailable".to_owned())?;
                let (negotiation, bytes) = pending
                    .negotiate(controller.session(), tls)
                    .map_err(file_error_message)?;
                channels
                    .transport()
                    .send(&bytes)
                    .map_err(|err| format!("clipboard file negotiation send failed: {err:?}"))?;
                negotiation
            };
            let entry = ManagedFile {
                id,
                name: display,
                direction,
                file,
                transfer: None,
                stream: None,
                committed_file: None,
                phase: ManagedFilePhase::Negotiating,
                bytes_done: 0,
            };
            let event = entry.event("negotiating", None);
            state.file_transfers.insert(id, entry);
            emit_file_event(state, event);
            state.pending_file_reply = Some(PendingFileReply {
                id,
                cancelled: false,
                old_stream: None,
                kind: PendingFileKind::Clipboard(negotiation),
            });
            Ok(state.project_snapshot())
        })
        .ok_or_else(|| "unknown or closed Work session handle".to_owned())?
}

/// Opens and hashes one clipboard upload staging file off-lock under the same
/// cancellation reservation used by `begin_clipboard_file`, so Java can check
/// for cancellation before announcing the `RWCB` file offer.
#[allow(clippy::too_many_arguments)]
pub fn prepare_clipboard_upload(
    handle: i64,
    id: u64,
    share: u64,
    source: u64,
    version: u64,
    destination: u64,
    size: u64,
    sha256_hex: &str,
    staging_path: &str,
    name: &str,
) -> Result<SessionSnapshotDto, String> {
    if id == 0 || staging_path.is_empty() {
        return Err("clipboard file transfer id or staging path is missing".to_owned());
    }
    if destination != CLIPBOARD_UPLOAD_DESTINATION_ID {
        return Err("clipboard upload destination must be 1".to_owned());
    }
    let sha256 = parse_sha256_hex(sha256_hex)?;
    let _ = name;
    let file = WorkFile {
        direction: FileDirection::Upload,
        share,
        source,
        version,
        destination,
        size,
        sha256,
    };
    file.validate().map_err(file_error_message)?;
    SESSIONS
        .with(handle, |state| {
            if !state.pending_file_cancels.is_empty() {
                return Err("pending file cancellations must be delivered first".to_owned());
            }
            if negotiation_busy(state)
                || state
                    .file_transfers
                    .values()
                    .any(|entry| entry.phase.is_active())
            {
                return Err("finish or cancel the active file transfer first".to_owned());
            }
            if state.routes.clipboard.is_none() {
                return Err("Work clipboard route is not active".to_owned());
            }
            if !state.clipboard_access.files_write {
                return Err("Work clipboard file write access is not granted".to_owned());
            }
            if state.channels.is_none() {
                return Err("Work TLS channels are not connected".to_owned());
            }
            reserve_file_preparation(state, id, false)?;
            Ok(())
        })
        .ok_or_else(|| "unknown or closed Work session handle".to_owned())??;
    let prepared = match prepare_staging_file(FileDirection::Upload, file, staging_path) {
        Ok(prepared) => prepared,
        Err(error) => {
            let _ = SESSIONS.with(handle, |state| {
                state.file_preparations.remove(&id);
            });
            return Err(error);
        }
    };
    SESSIONS
        .with(handle, |state| {
            if preparation_was_cancelled(state, id) {
                state.file_preparations.remove(&id);
                return Err("file transfer was cancelled".to_owned());
            }
            let checked = (|| -> Result<(), String> {
                if !state.pending_file_cancels.is_empty() {
                    return Err("pending file cancellations must be delivered first".to_owned());
                }
                if negotiation_busy(state)
                    || state
                        .file_transfers
                        .values()
                        .any(|entry| entry.phase.is_active())
                {
                    return Err("finish or cancel the active file transfer first".to_owned());
                }
                if state.routes.clipboard.is_none() {
                    return Err("Work clipboard route is not active".to_owned());
                }
                if !state.clipboard_access.files_write {
                    return Err("Work clipboard file write access is not granted".to_owned());
                }
                Ok(())
            })();
            if let Err(error) = checked {
                state.file_preparations.remove(&id);
                return Err(error);
            }
            let PreparedStagingFile::Upload(verified) = prepared else {
                state.file_preparations.remove(&id);
                return Err("clipboard upload preparation is invalid".to_owned());
            };
            let Some(preparation) = state.file_preparations.get_mut(&id) else {
                return Err("file transfer was cancelled".to_owned());
            };
            preparation.prepared_upload = Some((file, PreparedStagingFile::Upload(verified)));
            Ok(state.project_snapshot())
        })
        .ok_or_else(|| "unknown or closed Work session handle".to_owned())?
}

/// Completes a pending direct-file negotiation with the authenticated host reply bytes.
pub fn finish_direct_file(
    handle: i64,
    transfer_id: u64,
    reply: &[u8],
) -> Result<SessionSnapshotDto, String> {
    SESSIONS
        .with(handle, |state| {
            let matches = state.pending_file_reply.as_ref().is_some_and(|pending| {
                pending.id == transfer_id && matches!(pending.kind, PendingFileKind::Direct(_))
            });
            if !matches {
                return Err("no matching direct file negotiation is pending".to_owned());
            }
            match finish_pending_file_reply(state, reply) {
                PendingFileReplyOutcome::Unmatched => {
                    Err("no matching direct file negotiation is pending".to_owned())
                }
                PendingFileReplyOutcome::Handled | PendingFileReplyOutcome::ConnectionLost(_) => {
                    Ok(state.project_snapshot())
                }
            }
        })
        .ok_or_else(|| "unknown or closed Work session handle".to_owned())?
}

/// Starts resuming a paused transfer (`RWBN` kind `8`) after a reconnect.
/// For uploads, full-file SHA-256 verification and prefix-hash reconstruction run
/// outside the session mutex so concurrent JNI calls are never blocked.
pub fn begin_resume_file(handle: i64, transfer_id: u64) -> Result<SessionSnapshotDto, String> {
    // Phase 1 (O(1) under lock): validate resumable state and clone upload handle if needed.
    let probe = SESSIONS
        .with(
            handle,
            |state| -> Result<Option<nightjar_core::work_files::ResumeUploadProbe>, String> {
                if state.channels.is_none() {
                    return Err("Work TLS channels are not connected".to_owned());
                }
                if !state.pending_file_cancels.is_empty() {
                    return Err("pending file cancellations must be delivered first".to_owned());
                }
                if negotiation_busy(state)
                    || state
                        .file_transfers
                        .values()
                        .any(|entry| entry.phase.is_active())
                {
                    return Err("finish or cancel the active file transfer first".to_owned());
                }
                let prepared = {
                    let entry = state
                        .file_transfers
                        .get(&transfer_id)
                        .ok_or_else(|| "unknown file transfer".to_owned())?;
                    if entry.phase != ManagedFilePhase::Resumable {
                        return Err("file transfer is not resumable".to_owned());
                    }
                    let transfer = entry
                        .transfer
                        .as_ref()
                        .ok_or_else(|| "file transfer binding is no longer available".to_owned())?;
                    transfer.prepare_resume_upload()
                };
                match prepared {
                    Ok(probe) => Ok(probe),
                    Err(error) => {
                        let message = file_error_message(error);
                        fail_resume_locked(state, transfer_id, message.clone());
                        Err(message)
                    }
                }
            },
        )
        .ok_or_else(|| "unknown or closed Work session handle".to_owned())??;

    // Phase 2 (off-lock): hash and verify the full upload file without holding the session mutex.
    let verified_upload = match probe {
        Some(probe) => match probe.verify_off_lock() {
            Ok(verified) => Some(verified),
            Err(error) => {
                let message = file_error_message(error);
                let _ = SESSIONS.with(handle, |state| {
                    fail_resume_locked(state, transfer_id, message.clone());
                });
                return Err(message);
            }
        },
        None => None,
    };

    // Phase 3 (O(1) under lock): re-verify session state and initiate RWBN kind 8 negotiation.
    SESSIONS
        .with(handle, |state| {
            if !state.pending_file_cancels.is_empty() {
                return Err("pending file cancellations must be delivered first".to_owned());
            }
            if negotiation_busy(state)
                || state
                    .file_transfers
                    .values()
                    .any(|entry| entry.phase.is_active())
            {
                return Err("finish or cancel the active file transfer first".to_owned());
            }
            let phase = state
                .file_transfers
                .get(&transfer_id)
                .map(|entry| entry.phase)
                .ok_or_else(|| "unknown file transfer".to_owned())?;
            if phase != ManagedFilePhase::Resumable {
                return Err("file transfer is not resumable".to_owned());
            }
            let old_stream = state.file_transfers.get(&transfer_id).and_then(|entry| {
                entry
                    .transfer
                    .as_ref()
                    .and_then(FileTransfer::paired_stream)
                    .or(entry.stream)
            });
            let outcome: Result<PendingDirectFile, String> = (|| {
                let channels = state
                    .channels
                    .as_mut()
                    .ok_or_else(|| "Work TLS channels are not connected".to_owned())?;
                let entry = state
                    .file_transfers
                    .get_mut(&transfer_id)
                    .ok_or_else(|| "unknown file transfer".to_owned())?;
                let Some(transfer) = entry.transfer.take() else {
                    return Err("file transfer binding is no longer available".to_owned());
                };
                let mut controller = lock(&state.controller);
                let pending = transfer
                    .resume_verified(controller.session(), state.stamp, verified_upload)
                    .map_err(file_error_message)?;
                channels
                    .begin_resume_file(&mut controller, pending)
                    .map_err(file_error_message)
            })();
            let pending = match outcome {
                Ok(pending) => pending,
                Err(message) => {
                    fail_resume_locked(state, transfer_id, message.clone());
                    return Err(message);
                }
            };
            if let Some(entry) = state.file_transfers.get_mut(&transfer_id) {
                entry.phase = ManagedFilePhase::Negotiating;
                let event = entry.event("negotiating", None);
                emit_file_event(state, event);
            }
            state.pending_file_reply = Some(PendingFileReply {
                id: transfer_id,
                cancelled: false,
                old_stream,
                kind: PendingFileKind::Resume(pending),
            });
            Ok(state.project_snapshot())
        })
        .ok_or_else(|| "unknown or closed Work session handle".to_owned())?
}

/// Completes a pending resumed-file negotiation with the authenticated host reply bytes.
pub fn finish_resume_file(
    handle: i64,
    transfer_id: u64,
    reply: &[u8],
) -> Result<SessionSnapshotDto, String> {
    SESSIONS
        .with(handle, |state| {
            let matches = state.pending_file_reply.as_ref().is_some_and(|pending| {
                pending.id == transfer_id && matches!(pending.kind, PendingFileKind::Resume(_))
            });
            if !matches {
                return Err("no matching resumed file negotiation is pending".to_owned());
            }
            match finish_pending_file_reply(state, reply) {
                PendingFileReplyOutcome::Unmatched => {
                    Err("no matching resumed file negotiation is pending".to_owned())
                }
                PendingFileReplyOutcome::Handled | PendingFileReplyOutcome::ConnectionLost(_) => {
                    Ok(state.project_snapshot())
                }
            }
        })
        .ok_or_else(|| "unknown or closed Work session handle".to_owned())?
}

/// Cancels one active, resumable or negotiating file transfer and releases its binding.
pub fn cancel_file(handle: i64, transfer_id: u64) -> Result<SessionSnapshotDto, String> {
    SESSIONS
        .with(handle, |state| {
            cancel_file_locked(state, transfer_id);
            Ok(state.project_snapshot())
        })
        .ok_or_else(|| "unknown or closed Work session handle".to_owned())?
}

/// Advances one upload chunk pump tick and returns whether a record was sent.
pub fn pump_file(handle: i64) -> Result<bool, String> {
    SESSIONS
        .with(handle, |state| {
            let id = state
                .file_transfers
                .iter()
                .find(|(_, entry)| entry.phase == ManagedFilePhase::Uploading)
                .map(|(id, _)| *id);
            let Some(id) = id else {
                return Ok(false);
            };
            if let Err(message) = pump_upload_next(state, id) {
                if let Some(projection) = fail_file(state, id, message) {
                    state.queued_connection_lost = Some(projection);
                }
                return Err("file upload pump failed".to_owned());
            }
            Ok(true)
        })
        .ok_or_else(|| "unknown or closed Work session handle".to_owned())?
}

/// Drains the next file-transfer progress or state event for Java.
pub fn poll_file_event(handle: i64) -> Result<Option<FileEventDto>, String> {
    SESSIONS
        .with(handle, |state| Ok(state.file_events.pop_front()))
        .ok_or_else(|| "unknown or closed Work session handle".to_owned())?
}

/// Transfers ownership of a duplicated OS file descriptor (`FD_CLOEXEC`) for a committed,
/// SHA-256-verified download so Java adopts the exact verified handle via
/// `ParcelFileDescriptor.adoptFd(fd)` without reopening any filesystem path.
// Android/Unix POSIX file descriptor handoff via F_DUPFD_CLOEXEC.
#[cfg(unix)]
pub fn take_committed_download_fd(handle: i64, transfer_id: u64) -> Result<i32, String> {
    use std::os::fd::AsRawFd;
    if transfer_id == 0 {
        return Err("file transfer id must be nonzero".to_owned());
    }
    SESSIONS
        .with(handle, |state| {
            let entry = state
                .file_transfers
                .get_mut(&transfer_id)
                .ok_or_else(|| "unknown file transfer".to_owned())?;
            if entry.direction != FileDirection::Download || entry.phase != ManagedFilePhase::Done {
                return Err("file transfer is not a committed download".to_owned());
            }
            let file = entry
                .committed_file
                .take()
                .ok_or_else(|| "committed download handle is unavailable".to_owned())?;
            // SAFETY: `file` is a valid owned `std::fs::File` whose descriptor stays open until
            // `drop(file)` below. `F_DUPFD_CLOEXEC` creates a fresh independent descriptor owned
            // exclusively by the caller (`ParcelFileDescriptor.adoptFd`).
            let dup_fd = unsafe { libc::fcntl(file.as_raw_fd(), libc::F_DUPFD_CLOEXEC, 0) };
            drop(file);
            if dup_fd < 0 {
                return Err("failed to duplicate committed download file descriptor".to_owned());
            }
            Ok(dup_fd)
        })
        .ok_or_else(|| "unknown or closed Work session handle".to_owned())?
}

// Non-Unix host builds do not provide POSIX file descriptor adoption.
#[cfg(not(unix))]
pub fn take_committed_download_fd(_handle: i64, _transfer_id: u64) -> Result<i32, String> {
    Err("committed download fd handoff requires a Unix/Android target".to_owned())
}

fn continuation_generation(previous: u64, next: u64) -> bool {
    next != 0 && (next == previous || previous.checked_add(1) == Some(next))
}

fn continuity_matches(
    state: &WorkSessionState,
    generation: u64,
    role: Role,
    scope_raw: &str,
    resume_binding: Option<&str>,
    attachment_token: &str,
) -> bool {
    let phase = lock(&state.controller).session().phase();
    if state.role != Role::Control
        || role != Role::Control
        || phase != Phase::Detached
        || state.scope_raw != scope_raw
        || !continuation_generation(state.stamp.generation, generation)
        || state.ticket_token == attachment_token
    {
        return false;
    }
    match (state.resume_binding.as_deref(), resume_binding) {
        (Some(previous), Some(current)) => {
            valid_resume_binding(previous) && valid_resume_binding(current) && previous == current
        }
        // Older hosts offer no proof across a generation boundary.
        (None, None) => state.stamp.generation == generation,
        _ => false,
    }
}

/// Applies one host-confirmed real Apps/Desktop presentation switch to the live session.
/// The host keeps the same attachment token and generation while changing the authoritative
/// scope and rotating the private resume binding. The local `PresentationId` stays stable so
/// paused file bindings and authorized reattachments continue across the switch.
pub fn apply_confirmed_presentation_switch(
    handle: i64,
    attachment_token: &str,
    generation: u64,
    role_raw: &str,
    scope_raw: &str,
    resume_binding: Option<&str>,
) -> Result<SessionSnapshotDto, String> {
    let role = parse_role(role_raw)?;
    SESSIONS
        .with(handle, |state| {
            let live_phase = lock(&state.controller).session().phase();
            if attachment_token.is_empty()
                || generation == 0
                || generation != state.stamp.generation
                || role != Role::Control
                || state.role != Role::Control
                || state.ticket_token != attachment_token
                || !matches!(scope_raw, "apps" | "desktop")
                || scope_raw == state.scope_raw
                || state.channels.is_none()
                || live_phase != Phase::Attached
                || !rotated_switch_binding(state.resume_binding.as_deref(), resume_binding)
            {
                return Err(
                    "work presentation switch does not match the authorized live attachment"
                        .to_owned(),
                );
            }
            // Keep state.stamp.presentation stable: the local presentation identity is not
            // derived from the host scope label and must survive the switch and reattach.
            state.scope_raw = scope_raw.to_owned();
            state.resume_binding = resume_binding.map(str::to_owned);
            state.ticket_token = attachment_token.to_owned();
            Ok(state.project_snapshot())
        })
        .ok_or_else(|| "unknown or closed Work session handle".to_owned())?
}

/// Reattaches a previously opened session handle to a fresh host attachment ticket after a
/// transient network loss, preserving only explicitly resumable file bindings and requiring fresh
/// video presentation before input or services resume.
#[cfg(test)]
#[allow(clippy::too_many_arguments)]
pub fn reconnect_session(
    handle: i64,
    work_port: u16,
    attachment_token: &str,
    generation: u64,
    role_raw: &str,
    scope_raw: &str,
) -> Result<OpenReply, String> {
    reconnect_session_with_binding(
        handle,
        work_port,
        attachment_token,
        generation,
        role_raw,
        scope_raw,
        None,
    )
}

/// Reattaches with the optional private resume binding from the fresh authenticated ticket.
#[allow(clippy::too_many_arguments)]
pub fn reconnect_session_with_binding(
    handle: i64,
    work_port: u16,
    attachment_token: &str,
    generation: u64,
    role_raw: &str,
    scope_raw: &str,
    resume_binding: Option<&str>,
) -> Result<OpenReply, String> {
    if work_port == 0 || generation == 0 || attachment_token.is_empty() {
        return Err("invalid Work reconnect ticket".to_owned());
    }
    let role = parse_role(role_raw)?;
    let unknown = || "unknown or closed Work session handle".to_owned();
    let dial = SESSIONS
        .with(handle, |state| {
            if state.channels.is_some() {
                return Err("Work session is already connected".to_owned());
            }
            let base = state
                .reconnect_base
                .clone()
                .ok_or_else(|| "Work reconnect parameters are unavailable".to_owned())?;
            let continuous = continuity_matches(
                state,
                generation,
                role,
                scope_raw,
                resume_binding,
                attachment_token,
            );
            if !continuous {
                // Discard retained controller history and paused file bindings on any
                // continuity mismatch; staged files are purged by the Java state layer.
                state.workspace_registration = None;
                state.file_transfers.clear();
                state.file_preparations.clear();
                state.cancelled_file_preparations.clear();
                state.pending_file_cancels.clear();
                state.queued_connection_lost = None;
                state.file_events.clear();
                state.pending_file_reply = None;
                let mut fresh = WindowController::new();
                fresh.negotiate(WorkOffer::Compatible);
                state.controller = Arc::new(Mutex::new(fresh));
            }
            let presentation = if continuous {
                state.stamp.presentation
            } else {
                PresentationId::new(parse_presentation_id(scope_raw))
            };
            let scope = Scope { presentation, role };
            let mut controller = lock(&state.controller);
            let begin = controller
                .begin_attach(scope)
                .map_err(|err| format!("work reattach refused locally: {err:?}"))?;
            let accepted = controller
                .receive_attachment(AttachmentResponse {
                    request: begin.request.request,
                    selection_revision: begin.request.selection_revision,
                    result: AttachmentResult::Affirmative {
                        generation,
                        isolation_verified: true,
                        scope,
                    },
                })
                .map_err(|err| format!("work reattachment rejected locally: {err:?}"))?;
            let stamp = FrameStamp {
                generation: accepted.generation,
                selection_revision: accepted.selection_revision,
                presentation: accepted.scope.presentation,
            };
            drop(controller);
            let config = WorkTlsConfig::new(
                base.address.clone(),
                work_port,
                base.pinned_host_cert_der.clone(),
                base.identity.clone(),
                attachment_token,
                generation,
                role,
            );
            Ok(ReconnectDial {
                base,
                config,
                controller: state.controller.clone(),
                stamp,
                continuous,
            })
        })
        .ok_or_else(unknown)??;
    // Dial with the session unlocked. Android's interface thread asks this handle on every status
    // update, and closes it when the user leaves: behind a dial that waits out its timeouts it
    // would stand still for ten seconds.
    let failed = |err: ConnectError| format!("Work TLS 1.3 reconnect failed: {err}");
    let transport = connect_transport(&dial.config).map_err(failed)?;
    SESSIONS
        .with(handle, |state| {
            let ReconnectDial {
                base,
                controller,
                stamp,
                continuous,
                ..
            } = dial;
            if state.channels.is_some() || !Arc::ptr_eq(&state.controller, &controller) {
                return Err("Work session changed while it reconnected".to_owned());
            }
            let mut channels = Channels::attach(transport, &lock(&state.controller), stamp)
                .map_err(|err| failed(ConnectError::Bind(err)))?;
            channels.set_capabilities(state.capabilities);
            let open_params = OpenParams {
                address: base.address.clone(),
                http_port: base.http_port,
                https_port: base.https_port,
                work_port,
                server_certificate_pem: String::new(),
                unique_id: base.identity.unique_id().to_owned(),
                client_certificate_der: Vec::new(),
                client_private_key_pkcs8: Vec::new(),
                attachment_token: attachment_token.to_owned(),
                generation,
                role,
                scope: scope_raw.to_owned(),
                workspaces_offered: base.workspaces_offered,
            };
            let workspace_registration = try_register_workspace(
                &state.controller,
                stamp,
                &open_params,
                Arc::new(base.identity),
                &base.pinned_host_cert_der,
            );
            state.stamp = stamp;
            state.role = role;
            state.resume_binding = resume_binding.map(str::to_owned);
            state.scope_raw = scope_raw.to_owned();
            state.ticket_token = attachment_token.to_owned();
            state.channels = Some(channels);
            state.workspace_registration = workspace_registration;
            state.video = None;
            state.video_workspace = false;
            state.video_revision = 0;
            state.pending_video_reply = None;
            state.clear_video_presentation();
            state.routes.clear();
            state.clipboard_access = ClipboardAccess::default();
            state.last_clipboard_text = None;
            state.last_clipboard_image = None;
            state.clear_media_queues();
            state.pending_file_reply = None;
            state.file_preparations.clear();
            state.queued_connection_lost = None;
            if continuous {
                state.file_transfers.retain(|_, entry| {
                    entry.phase == ManagedFilePhase::Resumable && entry.transfer.is_some()
                });
                // Deliver retained offline cancellations before new file activity.
                if drain_pending_file_cancels(state) {
                    let _ = handle_connection_lost(state);
                    return Err("Work file cancellation failed after reconnect".to_owned());
                }
            } else {
                state.file_transfers.clear();
                state.cancelled_file_preparations.clear();
                state.pending_file_cancels.clear();
            }
            state.web_authn_pending = None;
            state.web_authn_cancel = None;
            let phase = phase_str(lock(&state.controller).session().phase()).to_owned();
            Ok(OpenReply {
                handle,
                workspace_handle: state.workspace_handle(),
                generation: stamp.generation,
                role: role_str(role).to_owned(),
                phase,
            })
        })
        .ok_or_else(unknown)?
}

/// Sends one captured 5 ms microphone PCM block over the active `work_audio`
/// microphone route.
pub fn send_microphone_pcm(handle: i64, pcm: &[i16]) -> Result<(), String> {
    let block = AudioBlock::new(AudioDirection::Microphone, pcm)
        .map_err(|err| format!("invalid microphone block: {err:?}"))?;
    SESSIONS
        .with(handle, |state| {
            if !state.capabilities.microphone || !state.audio_mic_enabled {
                return Err("Work microphone capture is not enabled".to_owned());
            }
            let (Some(channels), Some(route)) =
                (state.channels.as_mut(), state.routes.microphone.as_ref())
            else {
                return Err("Work microphone route is not active".to_owned());
            };
            let mut controller = lock(&state.controller);
            channels
                .microphone(&mut controller, route, || Ok(block))
                .map_err(|err| format!("microphone send failed: {err:?}"))
        })
        .ok_or_else(|| "unknown or closed Work session handle".to_owned())?
}

fn parse_audio_direction(raw: &str) -> Result<AudioDirection, String> {
    match raw.trim() {
        "playback" => Ok(AudioDirection::Playback),
        "microphone" => Ok(AudioDirection::Microphone),
        _ => Err("unsupported audio direction".to_owned()),
    }
}

fn jlong_id_u64(raw: jlong, label: &str) -> Result<u64, String> {
    let value = raw as u64;
    if value == 0 {
        Err(format!("{label} must be nonzero"))
    } else {
        Ok(value)
    }
}

fn drain_clipboard_image_envelope(
    handle: i64,
    capacity: Option<usize>,
    write: impl FnOnce(&[u8]) -> bool,
) -> String {
    let Some(capacity) = capacity else {
        return ok_json::<Option<ClipboardImageMetaDto>>(Err(
            "missing clipboard image drain buffer".to_owned(),
        ));
    };
    let result = SESSIONS
        .with(handle, |state| {
            if !state.clipboard_access.read || !state.capabilities.clipboard_image {
                state.incoming_clipboard_image = None;
                return Ok(None);
            }
            let Some(front) = state.incoming_clipboard_image.as_ref() else {
                return Ok(None);
            };
            if capacity < front.rgba.len() {
                return Err("clipboard image drain buffer too small".to_owned());
            }
            if !write(&front.rgba) {
                return Err("could not copy clipboard image into buffer".to_owned());
            }
            let image = state
                .incoming_clipboard_image
                .take()
                .ok_or_else(|| "no queued clipboard image".to_owned())?;
            Ok(Some(ClipboardImageMetaDto {
                revision: image.revision,
                width: image.width,
                height: image.height,
                length: image.rgba.len(),
            }))
        })
        .unwrap_or_else(|| Err("unknown or closed Work session handle".to_owned()));
    ok_json(result)
}

fn ok_json<T: Serialize>(result: Result<T, String>) -> String {
    match result {
        Ok(value) => json!({ "ok": value }).to_string(),
        Err(message) => json!({ "error": message }).to_string(),
    }
}

fn return_jstring(env: &JNIEnv, text: &str) -> jstring {
    match env.new_string(text) {
        Ok(s) => s.into_raw(),
        Err(_) => std::ptr::null_mut(),
    }
}

// ---------------------------------------------------------------------------
// JNI entrypoints (`com.limelight.nvstream.jni.NightjarJni`)
// ---------------------------------------------------------------------------

#[unsafe(no_mangle)]
#[allow(clippy::too_many_arguments)]
pub extern "system" fn Java_com_limelight_nvstream_jni_NightjarJni_nativeWorkSessionOpenWithBinding(
    mut env: JNIEnv,
    _: JClass,
    address: JString,
    http_port: jint,
    https_port: jint,
    work_port: jint,
    server_certificate_pem: JString,
    unique_id: JString,
    client_certificate_der: JByteArray,
    client_private_key_pkcs8: JByteArray,
    attachment_token: JString,
    generation: jlong,
    role: JString,
    scope: JString,
    workspaces_offered: jboolean,
    resume_binding: JString,
) -> jstring {
    let result = (|| {
        let role_raw =
            native_api::string(&mut env, &role).ok_or_else(|| "missing Work role".to_owned())?;
        let params = OpenParams {
            address: native_api::string(&mut env, &address)
                .ok_or_else(|| "missing host address".to_owned())?,
            http_port: u16::try_from(http_port).unwrap_or(0),
            https_port: u16::try_from(https_port).unwrap_or(0),
            work_port: u16::try_from(work_port).map_err(|_| "invalid Work TLS port".to_owned())?,
            server_certificate_pem: native_api::string(&mut env, &server_certificate_pem)
                .ok_or_else(|| "missing pinned host certificate".to_owned())?,
            unique_id: native_api::string(&mut env, &unique_id)
                .ok_or_else(|| "missing client unique ID".to_owned())?,
            client_certificate_der: native_api::bytes(&mut env, &client_certificate_der)
                .ok_or_else(|| "missing client certificate DER".to_owned())?,
            client_private_key_pkcs8: native_api::bytes(&mut env, &client_private_key_pkcs8)
                .ok_or_else(|| "missing client private key".to_owned())?,
            attachment_token: native_api::string(&mut env, &attachment_token)
                .ok_or_else(|| "missing attachment token".to_owned())?,
            generation: jlong_id_u64(generation, "generation")?,
            role: parse_role(&role_raw)?,
            scope: native_api::string(&mut env, &scope).unwrap_or_else(|| "1".to_owned()),
            workspaces_offered: workspaces_offered != JNI_FALSE,
        };
        let binding = native_api::string(&mut env, &resume_binding);
        open_session_with_binding(params, binding.as_deref())
    })();
    return_jstring(&env, &ok_json(result))
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_com_limelight_nvstream_jni_NightjarJni_nativeWorkSessionSuspend(
    env: JNIEnv,
    _: JClass,
    handle: jlong,
) -> jstring {
    return_jstring(&env, &ok_json(suspend_session(handle)))
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_com_limelight_nvstream_jni_NightjarJni_nativeWorkSessionClose(
    mut env: JNIEnv,
    _: JClass,
    handle: jlong,
    reason: JString,
) -> jstring {
    let reason_str = native_api::string(&mut env, &reason).unwrap_or_default();
    let reply = ok_json(close_session(handle, CloseReason::parse(&reason_str)));
    return_jstring(&env, &reply)
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_com_limelight_nvstream_jni_NightjarJni_nativeWorkSessionSurfaces(
    env: JNIEnv,
    _: JClass,
    handle: jlong,
) -> jstring {
    let reply = SESSIONS.with(handle, WorkSessionState::surface_json);
    match reply {
        Some(json) => return_jstring(&env, &json),
        None => return_jstring(&env, r#"{"error":"unknown or closed Work session handle"}"#),
    }
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_com_limelight_nvstream_jni_NightjarJni_nativeWorkSessionApplySnapshot(
    mut env: JNIEnv,
    _: JClass,
    handle: jlong,
    snapshot_json: JString,
) -> jstring {
    let reply = match native_api::string(&mut env, &snapshot_json) {
        Some(text) => ok_json(apply_snapshot_json(handle, &text)),
        None => ok_json::<SessionSnapshotDto>(Err("missing surface snapshot JSON".to_owned())),
    };
    return_jstring(&env, &reply)
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_com_limelight_nvstream_jni_NightjarJni_nativeWorkSessionFocusSurface(
    env: JNIEnv,
    _: JClass,
    handle: jlong,
    window_id: jlong,
    incarnation: jlong,
) -> jstring {
    let reply = match (
        jlong_id_u64(window_id, "window id"),
        jlong_id_u64(incarnation, "incarnation"),
    ) {
        (Ok(w), Ok(inc)) => ok_json(focus_surface(handle, w, inc)),
        _ => ok_json::<SessionSnapshotDto>(Err("invalid surface key".to_owned())),
    };
    return_jstring(&env, &reply)
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_com_limelight_nvstream_jni_NightjarJni_nativeWorkSessionSendKey(
    _env: JNIEnv,
    _: JClass,
    handle: jlong,
    hid_code: jint,
    down: jboolean,
) -> jboolean {
    let ok = u32::try_from(hid_code)
        .ok()
        .and_then(|code| send_key(handle, code, down != JNI_FALSE).ok())
        .unwrap_or(false);
    crate::bridge::jbool(ok)
}

#[unsafe(no_mangle)]
#[allow(clippy::too_many_arguments)]
pub extern "system" fn Java_com_limelight_nvstream_jni_NightjarJni_nativeWorkSessionSendPointer(
    _env: JNIEnv,
    _: JClass,
    handle: jlong,
    window_id: jlong,
    incarnation: jlong,
    view_width: jint,
    view_height: jint,
    x: jfloat,
    y: jfloat,
    action_code: jint,
    button: jint,
) -> jboolean {
    let result = (|| {
        let window_id = jlong_id_u64(window_id, "window id")?;
        let incarnation = jlong_id_u64(incarnation, "incarnation")?;
        let view_width = u32::try_from(view_width).map_err(|_| "invalid view width".to_owned())?;
        let view_height =
            u32::try_from(view_height).map_err(|_| "invalid view height".to_owned())?;
        let btn = u16::try_from(button).unwrap_or(1);
        let action = match action_code {
            0 => PointerAction::Move,
            1 => PointerAction::Down(btn),
            2 => PointerAction::Up(btn),
            _ => return Err("unsupported pointer action".to_owned()),
        };
        send_pointer(
            handle,
            PointerInput {
                window_id,
                incarnation,
                view_width,
                view_height,
                x,
                y,
                action,
            },
        )
    })();
    crate::bridge::jbool(result.unwrap_or(false))
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_com_limelight_nvstream_jni_NightjarJni_nativeWorkSessionReleaseInput(
    env: JNIEnv,
    _: JClass,
    handle: jlong,
) -> jstring {
    return_jstring(&env, &ok_json(release_input(handle)))
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_com_limelight_nvstream_jni_NightjarJni_nativeWorkSessionPoll(
    env: JNIEnv,
    _: JClass,
    handle: jlong,
) -> jstring {
    return_jstring(&env, &ok_json(poll_session(handle)))
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_com_limelight_nvstream_jni_NightjarJni_nativeWorkSessionControlChannel(
    mut env: JNIEnv,
    _: JClass,
    handle: jlong,
    op_json: JString,
) -> jstring {
    let reply = match native_api::string(&mut env, &op_json) {
        Some(text) => ok_json(control_channel(handle, &text)),
        None => ok_json::<SessionSnapshotDto>(Err("missing channel command JSON".to_owned())),
    };
    return_jstring(&env, &reply)
}

const VIDEO_META_LEN: usize = 12;
const VIDEO_DRAIN_ERROR: jint = -1;
const VIDEO_DRAIN_EMPTY: jint = 0;
const VIDEO_DRAIN_OK: jint = 1;
const VIDEO_DRAIN_NEED_BUFFER: jint = 2;

fn video_meta_array(frame: &QueuedVideoFrame) -> [i64; VIDEO_META_LEN] {
    [
        frame.surface.window as i64,
        frame.surface.incarnation as i64,
        i64::from(frame.codec),
        i64::from(frame.width),
        i64::from(frame.height),
        frame.timestamp_us as i64,
        i64::from(u8::from(frame.idr)),
        frame.revision as i64,
        i64::from(frame.frame_number),
        frame.bytes.len() as i64,
        i64::from(frame.window_size.0),
        i64::from(frame.window_size.1),
    ]
}

fn drain_video_frame_to_java(
    env: &JNIEnv,
    handle: i64,
    out: &JByteArray,
    meta_out: &JLongArray,
) -> jint {
    if crate::bridge::array_len(env, meta_out).is_none_or(|len| len < VIDEO_META_LEN) {
        return VIDEO_DRAIN_ERROR;
    }
    let capacity = if out.is_null() {
        0
    } else {
        let Some(len) = crate::bridge::array_len(env, out) else {
            return VIDEO_DRAIN_ERROR;
        };
        len
    };
    SESSIONS
        .with(handle, |state| {
            let Some(front) = state.video_frames.front() else {
                return VIDEO_DRAIN_EMPTY;
            };
            let len = front.bytes.len();
            if len == 0 || len > MAX_SINGLE_VIDEO_FRAME_BYTES {
                return VIDEO_DRAIN_ERROR;
            }
            let meta = video_meta_array(front);
            if capacity < len {
                return if crate::bridge::write_longs(env, meta_out, &meta) {
                    VIDEO_DRAIN_NEED_BUFFER
                } else {
                    VIDEO_DRAIN_ERROR
                };
            }
            if !crate::bridge::write_bytes(env, out, &front.bytes) {
                return VIDEO_DRAIN_ERROR;
            }
            if !crate::bridge::write_longs(env, meta_out, &meta) {
                return VIDEO_DRAIN_ERROR;
            }
            let Some(frame) = state.video_frames.pop_front() else {
                return VIDEO_DRAIN_ERROR;
            };
            state.video_bytes = state.video_bytes.saturating_sub(frame.bytes.len());
            // `frame` is dropped here, wiping its private native bytes.
            VIDEO_DRAIN_OK
        })
        .unwrap_or(VIDEO_DRAIN_ERROR)
}

/// Packs a drained audio block count (low 16 bits) and remaining playout budget
/// in nanoseconds (upper 47 bits, always non-negative) into one `jlong`.
/// Returns `0` when empty, or `-1` when rejected or overflowing.
fn pack_audio_drain(samples: usize, remaining_ns: u64) -> jlong {
    if samples == 0 {
        return 0;
    }
    let Ok(count) = u16::try_from(samples) else {
        return -1;
    };
    if remaining_ns > (i64::MAX as u64 >> 16) {
        return -1;
    }
    ((remaining_ns as i64) << 16) | i64::from(count)
}

fn drain_audio_block_to_java(env: &JNIEnv, handle: i64, out: &JShortArray) -> jlong {
    let Some(capacity) = crate::bridge::array_len(env, out) else {
        return -1;
    };
    match drain_audio_block_with(handle, capacity, |samples| {
        if samples.len() > usize::from(u16::MAX) {
            return Err("audio block sample count overflow".to_owned());
        }
        if crate::bridge::write_shorts(env, out, samples) {
            Ok(())
        } else {
            Err("could not copy audio block into buffer".to_owned())
        }
    }) {
        Ok((samples, remaining_ns)) => pack_audio_drain(samples, remaining_ns),
        Err(_) => -1,
    }
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_com_limelight_nvstream_jni_NightjarJni_nativeWorkSessionDrainVideoFrame(
    env: JNIEnv,
    _: JClass,
    handle: jlong,
    out: JByteArray,
    meta_out: JLongArray,
) -> jint {
    drain_video_frame_to_java(&env, handle, &out, &meta_out)
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_com_limelight_nvstream_jni_NightjarJni_nativeWorkSessionDrainAudioBlock(
    env: JNIEnv,
    _: JClass,
    handle: jlong,
    out: JShortArray,
) -> jlong {
    drain_audio_block_to_java(&env, handle, &out)
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_com_limelight_nvstream_jni_NightjarJni_nativeWorkSessionPollClipboard(
    env: JNIEnv,
    _: JClass,
    handle: jlong,
) -> jstring {
    return_jstring(&env, &ok_json(poll_clipboard(handle)))
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_com_limelight_nvstream_jni_NightjarJni_nativeWorkSessionCopyClipboardText(
    mut env: JNIEnv,
    _: JClass,
    handle: jlong,
    text: JString,
) -> jstring {
    let reply = match native_api::string(&mut env, &text) {
        Some(text) => ok_json(copy_clipboard_text(handle, &text)),
        None => ok_json::<SessionSnapshotDto>(Err("missing clipboard text".to_owned())),
    };
    return_jstring(&env, &reply)
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_com_limelight_nvstream_jni_NightjarJni_nativeWorkSessionNoteLocalClipboardChange(
    env: JNIEnv,
    _: JClass,
    handle: jlong,
) -> jstring {
    return_jstring(&env, &ok_json(note_local_clipboard_change(handle)))
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_com_limelight_nvstream_jni_NightjarJni_nativeWorkSessionPollWebAuthn(
    env: JNIEnv,
    _: JClass,
    handle: jlong,
) -> jstring {
    return_jstring(&env, &ok_json(poll_web_authn(handle)))
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_com_limelight_nvstream_jni_NightjarJni_nativeWorkSessionRespondWebAuthn(
    mut env: JNIEnv,
    _: JClass,
    handle: jlong,
    ceremony_id: JByteArray,
    cbor_response: JByteArray,
) -> jstring {
    let reply = match (
        native_api::bytes(&mut env, &ceremony_id),
        native_api::bytes(&mut env, &cbor_response),
    ) {
        (Some(ceremony_id), Some(mut cbor_response)) => {
            let result = respond_web_authn(handle, &ceremony_id, &cbor_response);
            wipe_bytes(&mut cbor_response);
            ok_json(result)
        }
        (None, _) => ok_json::<bool>(Err("missing WebAuthn ceremony id".to_owned())),
        (_, None) => ok_json::<bool>(Err("missing WebAuthn response".to_owned())),
    };
    return_jstring(&env, &reply)
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_com_limelight_nvstream_jni_NightjarJni_nativeWorkSessionCancelWebAuthn(
    mut env: JNIEnv,
    _: JClass,
    handle: jlong,
    ceremony_id: JByteArray,
) -> jstring {
    let reply = match native_api::bytes(&mut env, &ceremony_id) {
        Some(ceremony_id) => ok_json(cancel_web_authn(handle, &ceremony_id)),
        None => ok_json::<bool>(Err("missing WebAuthn ceremony id".to_owned())),
    };
    return_jstring(&env, &reply)
}

#[unsafe(no_mangle)]
#[allow(clippy::too_many_arguments)]
pub extern "system" fn Java_com_limelight_nvstream_jni_NightjarJni_nativeWorkSessionSetCapabilities(
    env: JNIEnv,
    _: JClass,
    handle: jlong,
    security_key: jboolean,
    wheel_input: jboolean,
    pen_input: jboolean,
    clipboard_image: jboolean,
    files_download: jboolean,
    file_cancel: jboolean,
    multi_app: jboolean,
    microphone: jboolean,
    desktop_presentation: jboolean,
    window_end: jboolean,
    tablet_granted: jboolean,
) -> jstring {
    let capabilities = WorkstationCapabilities {
        security_key: security_key != JNI_FALSE,
        wheel_input: wheel_input != JNI_FALSE,
        pen_input: pen_input != JNI_FALSE,
        clipboard_image: clipboard_image != JNI_FALSE,
        files_download: files_download != JNI_FALSE,
        file_cancel: file_cancel != JNI_FALSE,
        multi_app: multi_app != JNI_FALSE,
        microphone: microphone != JNI_FALSE,
        desktop_presentation: desktop_presentation != JNI_FALSE,
        window_end: window_end != JNI_FALSE,
        // The app itself asks for the size of its screen.
        match_screen: false,
        browser_code_expiry: false,
        ..Default::default()
    };
    let reply = ok_json(set_capabilities(
        handle,
        capabilities,
        tablet_granted != JNI_FALSE,
    ));
    return_jstring(&env, &reply)
}

#[unsafe(no_mangle)]
#[allow(clippy::too_many_arguments)]
pub extern "system" fn Java_com_limelight_nvstream_jni_NightjarJni_nativeWorkSessionSendWheel(
    _env: JNIEnv,
    _: JClass,
    handle: jlong,
    window_id: jlong,
    incarnation: jlong,
    x: jint,
    y: jint,
    dx: jint,
    dy: jint,
) -> jboolean {
    let ok = match (
        jlong_id_u64(window_id, "window id"),
        jlong_id_u64(incarnation, "incarnation"),
    ) {
        (Ok(window_id), Ok(incarnation)) => {
            send_wheel(handle, window_id, incarnation, x, y, dx, dy).unwrap_or(false)
        }
        _ => false,
    };
    crate::bridge::jbool(ok)
}

#[unsafe(no_mangle)]
#[allow(clippy::too_many_arguments)]
pub extern "system" fn Java_com_limelight_nvstream_jni_NightjarJni_nativeWorkSessionSendPen(
    _env: JNIEnv,
    _: JClass,
    handle: jlong,
    window_id: jlong,
    incarnation: jlong,
    x: jint,
    y: jint,
    pressure: jint,
    tilt_x: jint,
    tilt_y: jint,
    buttons: jint,
    flags: jint,
) -> jboolean {
    let ok = match (
        jlong_id_u64(window_id, "window id"),
        jlong_id_u64(incarnation, "incarnation"),
        u32::try_from(x),
        u32::try_from(y),
        u16::try_from(pressure),
        i8::try_from(tilt_x),
        i8::try_from(tilt_y),
        u8::try_from(buttons),
        u8::try_from(flags),
    ) {
        (
            Ok(window_id),
            Ok(incarnation),
            Ok(x),
            Ok(y),
            Ok(pressure),
            Ok(tilt_x),
            Ok(tilt_y),
            Ok(buttons),
            Ok(flags),
        ) => send_pen(
            handle,
            window_id,
            incarnation,
            PenSample {
                x,
                y,
                pressure,
                tilt_x,
                tilt_y,
                buttons,
                flags,
            },
        )
        .unwrap_or(false),
        _ => false,
    };
    crate::bridge::jbool(ok)
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_com_limelight_nvstream_jni_NightjarJni_nativeWorkSessionReleasePen(
    env: JNIEnv,
    _: JClass,
    handle: jlong,
) -> jstring {
    return_jstring(&env, &ok_json(release_pen(handle)))
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_com_limelight_nvstream_jni_NightjarJni_nativeWorkSessionCopyClipboardImage(
    mut env: JNIEnv,
    _: JClass,
    handle: jlong,
    width: jint,
    height: jint,
    rgba: JByteArray,
) -> jstring {
    let result = (|| {
        let width = u32::try_from(width).map_err(|_| "invalid clipboard image width".to_owned())?;
        let height =
            u32::try_from(height).map_err(|_| "invalid clipboard image height".to_owned())?;
        let expected_len = expected_clipboard_image_len(width, height)?;
        let actual_len = crate::bridge::array_len(&env, &rgba)
            .ok_or_else(|| "missing clipboard image buffer".to_owned())?;
        if actual_len != expected_len {
            return Err("clipboard image buffer length does not match dimensions".to_owned());
        }
        let rgba = native_api::bytes(&mut env, &rgba)
            .ok_or_else(|| "missing clipboard image buffer".to_owned())?;
        copy_clipboard_image_owned(handle, width, height, rgba)
    })();
    return_jstring(&env, &ok_json(result))
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_com_limelight_nvstream_jni_NightjarJni_nativeWorkSessionPollClipboardImage(
    env: JNIEnv,
    _: JClass,
    handle: jlong,
) -> jstring {
    return_jstring(&env, &ok_json(peek_clipboard_image(handle)))
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_com_limelight_nvstream_jni_NightjarJni_nativeWorkSessionDrainClipboardImage(
    env: JNIEnv,
    _: JClass,
    handle: jlong,
    out: JByteArray,
) -> jstring {
    let capacity = crate::bridge::array_len(&env, &out);
    let reply = drain_clipboard_image_envelope(handle, capacity, |bytes| {
        crate::bridge::write_bytes(&env, &out, bytes)
    });
    return_jstring(&env, &reply)
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_com_limelight_nvstream_jni_NightjarJni_nativeWorkSessionPollClipboardFileOffer(
    env: JNIEnv,
    _: JClass,
    handle: jlong,
) -> jstring {
    return_jstring(&env, &ok_json(poll_clipboard_file_offer(handle)))
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_com_limelight_nvstream_jni_NightjarJni_nativeWorkSessionCopyClipboardFiles(
    mut env: JNIEnv,
    _: JClass,
    handle: jlong,
    entries_json: JString,
) -> jstring {
    let result = (|| {
        let raw = native_api::string(&mut env, &entries_json)
            .ok_or_else(|| "missing clipboard file offer JSON".to_owned())?;
        if raw.len() > 64 * 1024 {
            return Err("clipboard file offer exceeds size limit".to_owned());
        }
        let entries: Vec<ClipboardFileEntryDto> = serde_json::from_str(&raw)
            .map_err(|_| "invalid clipboard file offer JSON".to_owned())?;
        copy_clipboard_files(handle, entries)
    })();
    return_jstring(&env, &ok_json(result))
}

#[unsafe(no_mangle)]
#[allow(clippy::too_many_arguments)]
pub extern "system" fn Java_com_limelight_nvstream_jni_NightjarJni_nativeWorkSessionBeginClipboardFile(
    mut env: JNIEnv,
    _: JClass,
    handle: jlong,
    transfer_id: jlong,
    direction: JString,
    share: jlong,
    source: jlong,
    version: jlong,
    destination: jlong,
    size: jlong,
    sha256: JString,
    staging_path: JString,
    name: JString,
) -> jstring {
    let reply = match (
        jlong_id_u64(transfer_id, "transfer id"),
        native_api::string(&mut env, &direction),
        jlong_id_u64(share, "share id"),
        jlong_id_u64(source, "source id"),
        jlong_id_u64(version, "version"),
        jlong_id_u64(destination, "destination id"),
        u64::try_from(size),
        native_api::string(&mut env, &sha256),
        native_api::string(&mut env, &staging_path),
        native_api::string(&mut env, &name),
    ) {
        (
            Ok(transfer_id),
            Some(direction),
            Ok(share),
            Ok(source),
            Ok(version),
            Ok(destination),
            Ok(size),
            Some(sha256),
            Some(staging_path),
            Some(name),
        ) => ok_json(begin_clipboard_file(
            handle,
            transfer_id,
            &direction,
            share,
            source,
            version,
            destination,
            size,
            &sha256,
            &staging_path,
            &name,
        )),
        _ => ok_json::<SessionSnapshotDto>(Err("invalid clipboard file request".to_owned())),
    };
    return_jstring(&env, &reply)
}

#[unsafe(no_mangle)]
#[allow(clippy::too_many_arguments)]
pub extern "system" fn Java_com_limelight_nvstream_jni_NightjarJni_nativeWorkSessionPrepareClipboardUpload(
    mut env: JNIEnv,
    _: JClass,
    handle: jlong,
    transfer_id: jlong,
    share: jlong,
    source: jlong,
    version: jlong,
    destination: jlong,
    size: jlong,
    sha256: JString,
    staging_path: JString,
    name: JString,
) -> jstring {
    let reply = match (
        jlong_id_u64(transfer_id, "transfer id"),
        jlong_id_u64(share, "share id"),
        jlong_id_u64(source, "source id"),
        jlong_id_u64(version, "version"),
        jlong_id_u64(destination, "destination id"),
        u64::try_from(size),
        native_api::string(&mut env, &sha256),
        native_api::string(&mut env, &staging_path),
        native_api::string(&mut env, &name),
    ) {
        (
            Ok(transfer_id),
            Ok(share),
            Ok(source),
            Ok(version),
            Ok(destination),
            Ok(size),
            Some(sha256),
            Some(staging_path),
            Some(name),
        ) => ok_json(prepare_clipboard_upload(
            handle,
            transfer_id,
            share,
            source,
            version,
            destination,
            size,
            &sha256,
            &staging_path,
            &name,
        )),
        _ => ok_json::<SessionSnapshotDto>(Err("invalid clipboard upload preparation".to_owned())),
    };
    return_jstring(&env, &reply)
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_com_limelight_nvstream_jni_NightjarJni_nativeWorkSessionSendMicrophonePcm(
    env: JNIEnv,
    _: JClass,
    handle: jlong,
    pcm: JShortArray,
    samples: jint,
) -> jstring {
    let reply = match usize::try_from(samples) {
        Ok(samples) if samples > 0 && samples <= 2048 => {
            let mut buffer = vec![0i16; samples];
            if !crate::bridge::read_shorts(&env, &pcm, &mut buffer) {
                ok_json::<()>(Err("missing microphone PCM buffer".to_owned()))
            } else {
                let result = send_microphone_pcm(handle, &buffer);
                wipe_audio(&mut buffer);
                ok_json(result)
            }
        }
        _ => ok_json::<()>(Err("invalid microphone sample count".to_owned())),
    };
    return_jstring(&env, &reply)
}

#[unsafe(no_mangle)]
#[allow(clippy::too_many_arguments)]
pub extern "system" fn Java_com_limelight_nvstream_jni_NightjarJni_nativeWorkSessionBeginDirectFile(
    mut env: JNIEnv,
    _: JClass,
    handle: jlong,
    transfer_id: jlong,
    direction: JString,
    share: jlong,
    source: jlong,
    version: jlong,
    destination: jlong,
    size: jlong,
    sha256: JString,
    policy_revision: jlong,
    staging_path: JString,
    name: JString,
) -> jstring {
    let reply = match (
        jlong_id_u64(transfer_id, "transfer id"),
        native_api::string(&mut env, &direction),
        jlong_id_u64(share, "share id"),
        jlong_id_u64(source, "source id"),
        jlong_id_u64(version, "version"),
        jlong_id_u64(destination, "destination id"),
        u64::try_from(size),
        native_api::string(&mut env, &sha256),
        jlong_id_u64(policy_revision, "policy revision"),
        native_api::string(&mut env, &staging_path),
        native_api::string(&mut env, &name),
    ) {
        (
            Ok(transfer_id),
            Some(direction),
            Ok(share),
            Ok(source),
            Ok(version),
            Ok(destination),
            Ok(size),
            Some(sha256),
            Ok(policy_revision),
            Some(staging_path),
            Some(name),
        ) => ok_json(begin_direct_file(
            handle,
            transfer_id,
            &direction,
            share,
            source,
            version,
            destination,
            size,
            &sha256,
            policy_revision,
            &staging_path,
            &name,
        )),
        _ => ok_json::<SessionSnapshotDto>(Err("invalid direct file request".to_owned())),
    };
    return_jstring(&env, &reply)
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_com_limelight_nvstream_jni_NightjarJni_nativeWorkSessionFinishDirectFile(
    mut env: JNIEnv,
    _: JClass,
    handle: jlong,
    transfer_id: jlong,
    reply_bytes: JByteArray,
) -> jstring {
    let reply = match (
        jlong_id_u64(transfer_id, "transfer id"),
        native_api::bytes(&mut env, &reply_bytes),
    ) {
        (Ok(transfer_id), Some(bytes)) => ok_json(finish_direct_file(handle, transfer_id, &bytes)),
        _ => ok_json::<SessionSnapshotDto>(Err("invalid direct file reply".to_owned())),
    };
    return_jstring(&env, &reply)
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_com_limelight_nvstream_jni_NightjarJni_nativeWorkSessionBeginResumeFile(
    env: JNIEnv,
    _: JClass,
    handle: jlong,
    transfer_id: jlong,
) -> jstring {
    let reply = match jlong_id_u64(transfer_id, "transfer id") {
        Ok(transfer_id) => ok_json(begin_resume_file(handle, transfer_id)),
        Err(_) => ok_json::<SessionSnapshotDto>(Err("invalid file transfer id".to_owned())),
    };
    return_jstring(&env, &reply)
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_com_limelight_nvstream_jni_NightjarJni_nativeWorkSessionFinishResumeFile(
    mut env: JNIEnv,
    _: JClass,
    handle: jlong,
    transfer_id: jlong,
    reply_bytes: JByteArray,
) -> jstring {
    let reply = match (
        jlong_id_u64(transfer_id, "transfer id"),
        native_api::bytes(&mut env, &reply_bytes),
    ) {
        (Ok(transfer_id), Some(bytes)) => ok_json(finish_resume_file(handle, transfer_id, &bytes)),
        _ => ok_json::<SessionSnapshotDto>(Err("invalid resumed file reply".to_owned())),
    };
    return_jstring(&env, &reply)
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_com_limelight_nvstream_jni_NightjarJni_nativeWorkSessionCancelFile(
    env: JNIEnv,
    _: JClass,
    handle: jlong,
    transfer_id: jlong,
) -> jstring {
    let reply = match jlong_id_u64(transfer_id, "transfer id") {
        Ok(transfer_id) => ok_json(cancel_file(handle, transfer_id)),
        Err(_) => ok_json::<SessionSnapshotDto>(Err("invalid file transfer id".to_owned())),
    };
    return_jstring(&env, &reply)
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_com_limelight_nvstream_jni_NightjarJni_nativeWorkSessionPumpFile(
    env: JNIEnv,
    _: JClass,
    handle: jlong,
) -> jstring {
    return_jstring(&env, &ok_json(pump_file(handle)))
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_com_limelight_nvstream_jni_NightjarJni_nativeWorkSessionPollFileEvent(
    env: JNIEnv,
    _: JClass,
    handle: jlong,
) -> jstring {
    return_jstring(&env, &ok_json(poll_file_event(handle)))
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_com_limelight_nvstream_jni_NightjarJni_nativeWorkSessionTakeDownloadFd(
    _env: JNIEnv,
    _: JClass,
    handle: jlong,
    transfer_id: jlong,
) -> jint {
    match jlong_id_u64(transfer_id, "transfer id") {
        Ok(id) => take_committed_download_fd(handle, id).unwrap_or(-1),
        Err(_) => -1,
    }
}

#[unsafe(no_mangle)]
#[allow(clippy::too_many_arguments)]
pub extern "system" fn Java_com_limelight_nvstream_jni_NightjarJni_nativeWorkSessionReconnectWithBinding(
    mut env: JNIEnv,
    _: JClass,
    handle: jlong,
    work_port: jint,
    attachment_token: JString,
    generation: jlong,
    role: JString,
    scope: JString,
    resume_binding: JString,
) -> jstring {
    let reply = match (
        u16::try_from(work_port),
        native_api::string(&mut env, &attachment_token),
        jlong_id_u64(generation, "generation"),
        native_api::string(&mut env, &role),
        native_api::string(&mut env, &scope),
    ) {
        (Ok(work_port), Some(token), Ok(generation), Some(role), Some(scope)) => {
            let binding = native_api::string(&mut env, &resume_binding);
            ok_json(reconnect_session_with_binding(
                handle,
                work_port,
                &token,
                generation,
                &role,
                &scope,
                binding.as_deref(),
            ))
        }
        _ => ok_json::<OpenReply>(Err("invalid Work reconnect ticket".to_owned())),
    };
    return_jstring(&env, &reply)
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_com_limelight_nvstream_jni_NightjarJni_nativeWorkSessionApplyPresentationSwitch(
    mut env: JNIEnv,
    _: JClass,
    handle: jlong,
    attachment_token: JString,
    generation: jlong,
    role: JString,
    scope: JString,
    resume_binding: JString,
) -> jstring {
    let reply = match (
        native_api::string(&mut env, &attachment_token),
        jlong_id_u64(generation, "generation"),
        native_api::string(&mut env, &role),
        native_api::string(&mut env, &scope),
    ) {
        (Some(token), Ok(generation), Some(role), Some(scope)) => {
            let binding = native_api::string(&mut env, &resume_binding);
            ok_json(apply_confirmed_presentation_switch(
                handle,
                &token,
                generation,
                &role,
                &scope,
                binding.as_deref(),
            ))
        }
        _ => ok_json::<SessionSnapshotDto>(Err("invalid Work presentation switch".to_owned())),
    };
    return_jstring(&env, &reply)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::hosts::base64_decode;
    use crate::workspaces;
    use nightjar_core::work_connection::{
        ALPN, Error as WorkChannelError, ServerTransport, loopback::LoopbackWorkServer,
    };
    use nightjar_core::work_webauthn::Record as WireWebAuthnRecord;
    use std::sync::mpsc;
    use std::time::{Duration, Instant};

    fn test_host_id() -> ClientIdentity {
        static ID: std::sync::OnceLock<ClientIdentity> = std::sync::OnceLock::new();
        ID.get_or_init(|| {
            ClientIdentity::from_pem(
                "0123456789ABCDEF",
                include_str!("../../client/tests/fixtures/tls/host.pem"),
                include_str!("../../client/tests/fixtures/tls/host.key"),
            )
            .expect("static host RSA-2048 test fixture")
        })
        .clone()
    }

    fn test_client_id() -> ClientIdentity {
        static ID: std::sync::OnceLock<ClientIdentity> = std::sync::OnceLock::new();
        ID.get_or_init(|| {
            ClientIdentity::from_pem(
                "FEDCBA9876543210",
                include_str!("../../client/tests/fixtures/tls/client.pem"),
                include_str!("../../client/tests/fixtures/tls/client.key"),
            )
            .expect("static client RSA-2048 test fixture")
        })
        .clone()
    }

    pub(super) struct LoopbackFixture {
        server_id: ClientIdentity,
        client_id: ClientIdentity,
        port: u16,
        close_tx: Option<mpsc::Sender<()>>,
        thread: Option<std::thread::JoinHandle<()>>,
    }

    impl LoopbackFixture {
        fn bind_server(
            server_id: &ClientIdentity,
            client_id: &ClientIdentity,
        ) -> LoopbackWorkServer {
            LoopbackWorkServer::bind(
                server_id,
                client_id.certificate_der().to_vec(),
                vec![ALPN.to_vec()],
            )
            .unwrap()
        }

        fn start(token: &str, generation: u64) -> Self {
            let server_id = test_host_id();
            let client_id = test_client_id();
            let server = Self::bind_server(&server_id, &client_id);
            let port = server.port();
            let (close_tx, close_rx) = mpsc::channel::<()>();
            let tok = token.to_owned();
            let thread = std::thread::spawn(move || {
                let mut transport = server
                    .accept_transport(&tok, generation, Duration::from_secs(5))
                    .expect("loopback TLS 1.3 ServerTransport");
                let _ = close_rx.recv();
                transport.close();
            });
            Self {
                server_id,
                client_id,
                port,
                close_tx: Some(close_tx),
                thread: Some(thread),
            }
        }

        pub(super) fn spawn_scripted(
            token: &str,
            generation: u64,
            script: impl FnOnce(ServerTransport) + Send + 'static,
        ) -> Self {
            let server_id = test_host_id();
            let client_id = test_client_id();
            let server = Self::bind_server(&server_id, &client_id);
            let port = server.port();
            let tok = token.to_owned();
            let thread = std::thread::spawn(move || {
                let transport = server
                    .accept_transport(&tok, generation, Duration::from_secs(5))
                    .expect("loopback TLS 1.3 ServerTransport");
                script(transport);
            });
            Self {
                server_id,
                client_id,
                port,
                close_tx: None,
                thread: Some(thread),
            }
        }

        pub(super) fn open_params(
            &self,
            token: &str,
            generation: u64,
            role: Role,
            workspaces_offered: bool,
        ) -> OpenParams {
            OpenParams {
                address: "127.0.0.1".into(),
                http_port: 47989,
                https_port: 47984,
                work_port: self.port,
                server_certificate_pem: self.server_id.certificate_pem().to_owned(),
                unique_id: self.client_id.unique_id().to_owned(),
                client_certificate_der: self.client_id.certificate_der().to_vec(),
                client_private_key_pkcs8: self.client_id.private_key_pkcs8().to_vec(),
                attachment_token: token.to_owned(),
                generation,
                role,
                scope: "1".into(),
                workspaces_offered,
            }
        }

        pub(super) fn stop(mut self) {
            if let Some(close_tx) = self.close_tx.take() {
                let _ = close_tx.send(());
            }
            if let Some(handle) = self.thread.take() {
                handle.join().unwrap();
            }
        }
    }

    pub(super) fn default_test_track(
        window: u64,
        incarnation: u64,
    ) -> nightjar_core::work_video::Track {
        nightjar_core::work_video::Track {
            window,
            incarnation,
            x: 0,
            y: 0,
            width: 1280,
            height: 720,
            video_width: 1280,
            video_height: 720,
            scale_pct: 100,
            format: 0x0001,
            colorspace: 0,
            hdr: false,
            packing: 0,
            full_range: false,
            base: 100,
        }
    }

    fn test_download_file(size: u64, sha256: [u8; 32]) -> WorkFile {
        WorkFile {
            direction: FileDirection::Download,
            share: 10,
            source: 20,
            version: 1,
            destination: 20,
            size,
            sha256,
        }
    }

    fn poll_until(handle: i64, want_event: &str) -> PollProjection {
        let deadline = Instant::now() + Duration::from_secs(5);
        let mut seen = Vec::new();
        while Instant::now() < deadline {
            let p = poll_session(handle).unwrap();
            if p.event == want_event {
                return p;
            }
            if p.event != "none" {
                seen.push(format!("{}:{:?}", p.event, p.service));
            }
            std::thread::sleep(Duration::from_millis(1));
        }
        panic!("timed out waiting for poll event {want_event}; seen={seen:?}");
    }

    fn wait_for_bound(handle: i64, service: &str) {
        let deadline = Instant::now() + Duration::from_secs(5);
        while Instant::now() < deadline {
            let poll = poll_session(handle).unwrap();
            if poll.event == "bound" && poll.service.as_deref() == Some(service) {
                return;
            }
            std::thread::sleep(Duration::from_millis(1));
        }
        panic!("timed out waiting for bound event for service {service}");
    }

    fn temp_test_dir(name: &str) -> std::path::PathBuf {
        let tmp = std::env::temp_dir().join(format!("{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&tmp);
        std::fs::create_dir_all(&tmp).unwrap();
        tmp
    }

    fn apply_presented_snapshot(handle: i64) {
        apply_snapshot_json(
            handle,
            r#"{"revision":1,"focused":{"window":1,"incarnation":1},"present_frame_revision":1,"surfaces":[{"window":1,"incarnation":1,"kind":"application","x":0,"y":0,"width":1280,"height":720}]}"#,
        )
        .expect("presented surface snapshot");
    }

    fn wait_for_file_event(handle: i64, id: u64, wanted: &str) -> FileEventDto {
        let deadline = Instant::now() + Duration::from_secs(5);
        loop {
            let _ = poll_session(handle);
            while let Some(event) = poll_file_event(handle).unwrap() {
                if event.id == id && event.state == wanted {
                    return event;
                }
            }
            if Instant::now() >= deadline {
                panic!("timed out waiting for file event {id} {wanted}");
            }
            std::thread::sleep(Duration::from_millis(1));
        }
    }

    #[test]
    fn rwvd_header_validation_is_strict() {
        let mut valid = Vec::new();
        valid.extend_from_slice(b"RWVD");
        valid.push(1);
        valid.extend_from_slice(&[0, 0, 0]);
        valid.extend_from_slice(&41u64.to_le_bytes());
        valid.extend_from_slice(&100u64.to_le_bytes());
        valid.extend_from_slice(&7u64.to_le_bytes());
        valid.extend_from_slice(b"payload");
        assert_eq!(parse_rwvd(&valid, 41), Some((100, 7, &b"payload"[..])));
        assert!(parse_rwvd(&valid, 42).is_none());
        assert!(parse_rwvd(&valid, 0).is_none());

        let mut bad_version = valid.clone();
        bad_version[4] = 2;
        assert!(parse_rwvd(&bad_version, 41).is_none());

        let mut reserved = valid.clone();
        reserved[7] = 1;
        assert!(parse_rwvd(&reserved, 41).is_none());

        let mut zero_window = valid.clone();
        zero_window[16..24].copy_from_slice(&0u64.to_le_bytes());
        assert!(parse_rwvd(&zero_window, 41).is_none());

        let mut zero_incarnation = valid.clone();
        zero_incarnation[24..32].copy_from_slice(&0u64.to_le_bytes());
        assert!(parse_rwvd(&zero_incarnation, 41).is_none());

        assert!(parse_rwvd(&valid[..32], 41).is_none());
        assert!(parse_rwvd(b"RWFT000000000000000000000000000000", 41).is_none());
    }

    /// Java reads these numbers by their place (`JniWorkSessionBridge.VIDEO_META_*`).
    #[test]
    fn a_picture_brings_its_frames_and_its_windows_size_along() {
        let meta = video_meta_array(&QueuedVideoFrame {
            surface: SurfaceKeyDto {
                window: 7,
                incarnation: 2,
            },
            codec: 1,
            width: 1280,
            height: 720,
            window_size: (624, 441),
            timestamp_us: 16_666,
            idr: true,
            revision: 9,
            frame_number: 4,
            bytes: vec![1; 8],
        });
        assert_eq!(meta, [7, 2, 1, 1280, 720, 16_666, 1, 9, 4, 8, 624, 441]);
    }

    /// A burst after a network hiccup brings more pictures than the queue holds between two
    /// drains. The decoder must never get a delta whose reference was dropped.
    #[test]
    fn a_full_video_queue_never_orphans_a_delta() {
        let picture = |window: u64, number: u32, idr: bool| QueuedVideoFrame {
            surface: SurfaceKeyDto {
                window,
                incarnation: 1,
            },
            codec: 1,
            width: 1280,
            height: 720,
            window_size: (1280, 720),
            timestamp_us: u64::from(number) * 16_666,
            idr,
            revision: u64::from(number),
            frame_number: number,
            bytes: vec![1; 8],
        };
        let numbers = |frames: &VecDeque<QueuedVideoFrame>| {
            frames
                .iter()
                .map(|f| (f.surface.window, f.frame_number))
                .collect::<Vec<_>>()
        };
        let (mut frames, mut bytes) = (VecDeque::new(), 0);
        for number in 1..=MAX_VIDEO_QUEUE_FRAMES as u32 {
            assert!(push_video_frame(
                &mut frames,
                &mut bytes,
                picture(1, number, number == 1)
            ));
        }
        let queued = numbers(&frames);
        assert!(!push_video_frame(
            &mut frames,
            &mut bytes,
            picture(1, 7, false)
        ));
        assert_eq!(numbers(&frames), queued, "nothing gave way to a delta");
        // Another surface's keyframe replaces nothing here.
        assert!(!push_video_frame(
            &mut frames,
            &mut bytes,
            picture(2, 1, true)
        ));
        assert_eq!(numbers(&frames), queued);
        // The surface's own keyframe replaces all of its queue.
        assert!(push_video_frame(
            &mut frames,
            &mut bytes,
            picture(1, 8, true)
        ));
        assert_eq!(numbers(&frames), [(1, 8)]);
        assert_eq!(bytes, 8);

        // A queued keyframe makes room for a delta that follows it, and keeps the other surface.
        let (mut frames, mut bytes) = (VecDeque::new(), 0);
        let restart = MAX_VIDEO_QUEUE_FRAMES as u32 - 3;
        for (window, number, idr) in [(1, 1, true), (2, 1, true)]
            .into_iter()
            .chain((2..restart).map(|number| (1, number, false)))
            .chain([(1, restart, true), (1, restart + 1, false), (2, 2, false)])
        {
            assert!(push_video_frame(
                &mut frames,
                &mut bytes,
                picture(window, number, idr)
            ));
        }
        assert_eq!(frames.len(), MAX_VIDEO_QUEUE_FRAMES);
        assert!(push_video_frame(
            &mut frames,
            &mut bytes,
            picture(1, restart + 2, false)
        ));
        assert_eq!(
            numbers(&frames),
            [
                (2, 1),
                (1, restart),
                (1, restart + 1),
                (2, 2),
                (1, restart + 2)
            ]
        );
        assert_eq!(bytes, 5 * 8);
    }

    #[test]
    fn media_queues_are_bounded_drained_and_cleared_on_release_and_close() {
        let token = "android_work_media_tok";
        let fixture = LoopbackFixture::start(token, 31);
        let opened = open_session(fixture.open_params(token, 31, Role::Control, true)).unwrap();

        SESSIONS
            .with(opened.handle, |state| {
                state.clipboard_access = ClipboardAccess {
                    read: true,
                    write: false,
                    files_read: false,
                    files_write: false,
                };
                state.incoming_clipboard = Some(ClipboardTextDto {
                    revision: 9,
                    text: "granted remote text".to_owned(),
                });
                state.enqueue_audio_block(vec![1, 2, 3, 4]);
                for i in 0..(MAX_VIDEO_QUEUE_FRAMES + 2) {
                    let queued = push_video_frame(
                        &mut state.video_frames,
                        &mut state.video_bytes,
                        QueuedVideoFrame {
                            surface: SurfaceKeyDto {
                                window: 100 + i as u64,
                                incarnation: 1,
                            },
                            codec: 1,
                            width: 1280,
                            height: 720,
                            window_size: (1280, 720),
                            timestamp_us: 33_000 + i as u64 * 16_666,
                            idr: i == 0,
                            revision: 10 + i as u64,
                            frame_number: i as u32 + 1,
                            bytes: vec![0xA0 + i as u8; 8],
                        },
                    );
                    assert_eq!(queued, i < MAX_VIDEO_QUEUE_FRAMES);
                }
            })
            .unwrap();

        let count = SESSIONS
            .with(opened.handle, |state| {
                assert_eq!(state.video_frames.len(), MAX_VIDEO_QUEUE_FRAMES);
                assert!(state.video_bytes <= MAX_VIDEO_QUEUE_BYTES);
                state.video_frames.len()
            })
            .unwrap();
        assert_eq!(count, MAX_VIDEO_QUEUE_FRAMES);

        // The last two were refused: no queued picture gave way to them.
        let meta = peek_video_frame(opened.handle).unwrap().unwrap();
        assert_eq!(meta.window, 100);
        assert_eq!(meta.codec, "h264");
        assert_eq!(meta.length, 8);
        let mut out = [0u8; 8];
        let drained = drain_video_frame(opened.handle, &mut out).unwrap().unwrap();
        assert_eq!(drained.frame_number, 1);
        assert_eq!(out, [0xA0u8; 8]);
        assert!(peek_video_frame(opened.handle).unwrap().is_some());

        let mut pcm = [0i16; 4];
        assert_eq!(drain_audio_block(opened.handle, &mut pcm).unwrap(), 4);
        assert_eq!(pcm, [1, 2, 3, 4]);
        assert_eq!(drain_audio_block(opened.handle, &mut pcm).unwrap(), 0);

        let clipboard = poll_clipboard(opened.handle).unwrap().unwrap();
        assert_eq!(clipboard.revision, 9);
        assert_eq!(clipboard.text, "granted remote text");
        assert!(poll_clipboard(opened.handle).unwrap().is_none());

        // Read grant withdrawn: pending clipboard is cleared and refused.
        SESSIONS
            .with(opened.handle, |state| {
                state.incoming_clipboard = Some(ClipboardTextDto {
                    revision: 10,
                    text: "must not leak".to_owned(),
                });
                state.clipboard_access.read = false;
            })
            .unwrap();
        assert!(poll_clipboard(opened.handle).unwrap().is_none());

        // ReleaseInput clears all queued media immediately while keeping the handle alive.
        SESSIONS
            .with(opened.handle, |state| {
                state.enqueue_audio_block(vec![5, 6, 7, 8]);
            })
            .unwrap();
        let released = release_input(opened.handle).unwrap();
        assert_eq!(released.released_count, 0);
        assert!(peek_video_frame(opened.handle).unwrap().is_none());
        assert_eq!(drain_audio_block(opened.handle, &mut pcm).unwrap(), 0);
        assert!(poll_clipboard(opened.handle).unwrap().is_none());

        close_session(opened.handle, CloseReason::Disconnect).unwrap();
        assert!(peek_video_frame(opened.handle).is_err());
        assert!(drain_audio_block(opened.handle, &mut pcm).is_err());
        fixture.stop();
    }

    #[test]
    fn local_browser_copy_fences_queued_clipboard_text_and_image_but_keeps_files_and_markers() {
        let token = "android_work_clipboard_fence_tok";
        let fixture = LoopbackFixture::start(token, 43);
        let opened = open_session(fixture.open_params(token, 43, Role::Control, true)).unwrap();

        SESSIONS
            .with(opened.handle, |state| {
                state.capabilities.clipboard_image = true;
                state.clipboard_access = ClipboardAccess {
                    read: true,
                    write: false,
                    files_read: true,
                    files_write: false,
                };
                state.clipboard_revision = 7;
                state.last_clipboard_text = Some("sent earlier".to_owned());
                state.last_clipboard_image = Some(ClipboardImageEcho {
                    width: 1,
                    height: 1,
                    hash: 99,
                });
                state.incoming_clipboard = Some(ClipboardTextDto {
                    revision: 7,
                    text: "older remote text".to_owned(),
                });
                state.incoming_clipboard_image = Some(QueuedClipboardImage {
                    revision: 7,
                    width: 1,
                    height: 1,
                    rgba: vec![1, 2, 3, 4],
                });
                state
                    .incoming_clipboard_files
                    .push_back(ClipboardFileOfferDto {
                        revision: 7,
                        entries: vec![ClipboardFileEntryDto {
                            share: 3,
                            source: 44,
                            version: 2,
                            size: 128,
                            sha256: "a".repeat(64),
                            name: "keep-me.txt".to_owned(),
                        }],
                    });
            })
            .unwrap();

        let fence = note_local_clipboard_change(opened.handle).unwrap();
        assert_eq!(fence, 8);
        SESSIONS
            .with(opened.handle, |state| {
                assert_eq!(state.clipboard_revision, 8);
                assert!(state.incoming_clipboard.is_none());
                assert!(state.incoming_clipboard_image.is_none());
                assert_eq!(state.last_clipboard_text.as_deref(), Some("sent earlier"));
                assert_eq!(
                    state.last_clipboard_image,
                    Some(ClipboardImageEcho {
                        width: 1,
                        height: 1,
                        hash: 99,
                    })
                );
                assert!(state.clipboard_access.read);
                assert!(state.clipboard_access.files_read);
                assert_eq!(state.incoming_clipboard_files.len(), 1);
                assert!(!state.clipboard_copy_pending);
            })
            .unwrap();
        assert!(poll_clipboard(opened.handle).unwrap().is_none());
        assert!(peek_clipboard_image(opened.handle).unwrap().is_none());
        let offer = poll_clipboard_file_offer(opened.handle).unwrap().unwrap();
        assert_eq!(offer.revision, 7);
        assert_eq!(offer.entries[0].name, "keep-me.txt");

        // Newer remote content arriving after the local copy is still accepted.
        SESSIONS
            .with(opened.handle, |state| {
                state.incoming_clipboard = Some(ClipboardTextDto {
                    revision: fence + 1,
                    text: "newer remote text".to_owned(),
                });
                state.incoming_clipboard_image = Some(QueuedClipboardImage {
                    revision: fence + 1,
                    width: 1,
                    height: 1,
                    rgba: vec![9, 8, 7, 6],
                });
            })
            .unwrap();
        let newer = poll_clipboard(opened.handle).unwrap().unwrap();
        assert_eq!(newer.revision, 9);
        assert_eq!(newer.text, "newer remote text");
        let image = peek_clipboard_image(opened.handle).unwrap().unwrap();
        assert_eq!(image.revision, 9);
        assert_eq!(image.length, 4);
        let mut out = [0u8; 4];
        assert_eq!(
            drain_clipboard_image(opened.handle, &mut out)
                .unwrap()
                .unwrap()
                .revision,
            9
        );
        assert_eq!(out, [9, 8, 7, 6]);

        assert!(note_local_clipboard_change(i64::MAX).is_err());
        close_session(opened.handle, CloseReason::Disconnect).unwrap();
        fixture.stop();
    }

    #[test]
    fn playback_queue_retains_receive_time_and_drops_stale_at_drain() {
        let token = "android_work_audio_fresh_tok";
        let fixture = LoopbackFixture::start(token, 37);
        let opened = open_session(fixture.open_params(token, 37, Role::Control, true)).unwrap();

        SESSIONS
            .with(opened.handle, |state| {
                // Overflow keeps the newest MAX_AUDIO_QUEUE_BLOCKS (8) blocks.
                for marker in 1..=(MAX_AUDIO_QUEUE_BLOCKS + 2) {
                    state.enqueue_audio_block_at(vec![marker as i16; 4], Instant::now());
                }
                assert_eq!(state.audio_blocks.len(), MAX_AUDIO_QUEUE_BLOCKS);
                assert_eq!(state.audio_blocks.front().unwrap().samples[0], 3);

                state.clear_audio_queue();
                // Fresh block and an already-expired block: only fresh survives.
                state.enqueue_audio_block_at(vec![9, 9, 9, 9], Instant::now());
                state.enqueue_audio_block_at(
                    vec![7, 7, 7, 7],
                    Instant::now() - (PLAYBACK_EXPIRY + Duration::from_millis(1)),
                );
            })
            .unwrap();
        let mut out = [0i16; 4];
        assert_eq!(drain_audio_block(opened.handle, &mut out).unwrap(), 4);
        assert_eq!(out, [9, 9, 9, 9]);
        assert_eq!(drain_audio_block(opened.handle, &mut out).unwrap(), 0);
        assert_eq!(out, [0, 0, 0, 0]);

        // A block that was fresh on receipt expires before the JNI drain.
        SESSIONS
            .with(opened.handle, |state| {
                state.enqueue_audio_block(vec![5, 5, 5, 5]);
                state.audio_blocks.back_mut().unwrap().received_at =
                    Instant::now() - PLAYBACK_EXPIRY;
            })
            .unwrap();
        assert_eq!(drain_audio_block(opened.handle, &mut out).unwrap(), 0);
        assert_eq!(out, [0, 0, 0, 0]);

        fixture.stop();
    }

    #[test]
    fn playback_drain_reports_conservative_remaining_budget_and_drops_expired() {
        let token = "android_work_audio_budget_tok";
        let fixture = LoopbackFixture::start(token, 38);
        let opened = open_session(fixture.open_params(token, 38, Role::Control, true)).unwrap();

        let base = Instant::now();
        assert_eq!(
            playback_remaining_ns(base, base),
            PLAYBACK_EXPIRY.as_nanos() as u64
        );
        assert_eq!(
            playback_remaining_ns(base + Duration::from_millis(20), base),
            Duration::from_millis(30).as_nanos() as u64
        );
        assert_eq!(playback_remaining_ns(base + PLAYBACK_EXPIRY, base), 0);
        assert_eq!(playback_remaining_ns(base + PLAYBACK_EXPIRY * 2, base), 0);
        assert_eq!(
            playback_remaining_ns(base, base + Duration::from_millis(1)),
            PLAYBACK_EXPIRY.as_nanos() as u64
        );

        SESSIONS
            .with(opened.handle, |state| {
                state.enqueue_audio_block(vec![4, 3, 2, 1]);
            })
            .unwrap();
        let mut out = [0i16; 4];
        let (count, remaining_ns) = drain_audio_block_with(opened.handle, out.len(), |samples| {
            out[..samples.len()].copy_from_slice(samples);
            Ok(())
        })
        .unwrap();
        assert_eq!(count, 4);
        assert_eq!(out, [4, 3, 2, 1]);
        assert!(remaining_ns > 0);
        assert!(remaining_ns <= PLAYBACK_EXPIRY.as_nanos() as u64);
        assert_eq!(
            drain_audio_block_with(opened.handle, out.len(), |_| panicked_drain_copy()).unwrap(),
            (0, 0)
        );

        SESSIONS
            .with(opened.handle, |state| {
                state.enqueue_audio_block(vec![7, 7, 7, 7]);
                state.audio_blocks.back_mut().unwrap().received_at =
                    Instant::now() - PLAYBACK_EXPIRY;
            })
            .unwrap();
        let mut called = false;
        let result = drain_audio_block_with(opened.handle, out.len(), |_| {
            called = true;
            Ok(())
        })
        .unwrap();
        assert_eq!(result, (0, 0));
        assert!(!called, "expired block must be dropped before copy");

        SESSIONS
            .with(opened.handle, |state| {
                state.enqueue_audio_block(vec![8, 8, 8, 8]);
                state.audio_blocks.back_mut().unwrap().received_at =
                    Instant::now() - PLAYBACK_EXPIRY;
            })
            .unwrap();
        let mut pcm = [9i16; 4];
        assert_eq!(drain_audio_block(opened.handle, &mut pcm).unwrap(), 0);
        assert_eq!(pcm, [0, 0, 0, 0]);
        assert_eq!(
            ok_json(Ok(AudioDrainDto {
                samples: 4,
                remaining_ns: 30,
            })),
            r#"{"ok":{"remaining_ns":30,"samples":4}}"#
        );
        assert_eq!(pack_audio_drain(0, 0), 0);
        assert_eq!(pack_audio_drain(0, 1_000), 0);
        let packed = pack_audio_drain(480, PLAYBACK_EXPIRY.as_nanos() as u64);
        assert!(packed > 0);
        assert_eq!((packed & 0xFFFF) as usize, 480);
        assert_eq!((packed as u64) >> 16, PLAYBACK_EXPIRY.as_nanos() as u64);
        assert_eq!(pack_audio_drain(usize::from(u16::MAX) + 1, 1_000), -1);
        assert_eq!(pack_audio_drain(4, (i64::MAX as u64 >> 16) + 1), -1);
        fixture.stop();
    }

    fn panicked_drain_copy() -> Result<(), String> {
        panic!("empty queue must not copy audio");
    }

    #[test]
    fn slab_lifecycle_and_workspace_registration_bind_and_unbind_automatically() {
        let token = "android_work_ctrl_tok_1";
        let fixture = LoopbackFixture::start(token, 12);

        let opened = open_session(fixture.open_params(token, 12, Role::Control, true))
            .expect("open controller Work session");
        assert!(opened.handle > 0);
        assert!(
            opened.workspace_handle > 0,
            "controller with workspaces_offered must auto-register WorkspaceRegistration"
        );
        assert_eq!(opened.generation, 12);
        assert_eq!(opened.role, "control");
        assert_eq!(opened.phase, "attached");
        assert!(workspaces::is_registered(opened.workspace_handle));

        // Closing immediately removes session handle AND unregisters WorkspaceRegistration.
        let closed = close_session(opened.handle, CloseReason::Disconnect).unwrap();
        assert!(closed.closed);
        assert_eq!(closed.phase, "detached");
        assert!(!workspaces::is_registered(opened.workspace_handle));
        assert!(surface_snapshot(opened.handle).is_err());

        fixture.stop();
    }

    #[test]
    fn viewer_session_never_registers_workspace_panel_and_revocation_unbinds_controller() {
        let viewer_tok = "android_work_viewer_tok";
        let viewer_fx = LoopbackFixture::start(viewer_tok, 13);
        let viewer = open_session(viewer_fx.open_params(viewer_tok, 13, Role::Viewer, true))
            .expect("open viewer Work session");
        assert_eq!(
            viewer.workspace_handle, 0,
            "viewers must never get a WorkspaceRegistration"
        );
        close_session(viewer.handle, CloseReason::Disconnect).unwrap();
        viewer_fx.stop();

        // Server disconnect while polling must also unbind WorkspaceRegistration immediately.
        let ctrl_tok = "android_work_drop_tok";
        let ctrl_fx = LoopbackFixture::start(ctrl_tok, 14);
        let opened = open_session(ctrl_fx.open_params(ctrl_tok, 14, Role::Control, true)).unwrap();
        assert!(workspaces::is_registered(opened.workspace_handle));

        ctrl_fx.stop();

        let deadline = Instant::now() + Duration::from_secs(3);
        let mut saw_loss = false;
        while Instant::now() < deadline {
            let poll = poll_session(opened.handle).unwrap();
            if poll.event == "connection_lost" {
                assert_eq!(poll.phase, "detached");
                assert_eq!(poll.workspace_handle, 0);
                saw_loss = true;
                break;
            }
            std::thread::sleep(Duration::from_millis(1));
        }
        assert!(saw_loss, "poll must detect server disconnect");
        assert!(
            !workspaces::is_registered(opened.workspace_handle),
            "server disconnect must immediately drop WorkspaceRegistration"
        );
        close_session(opened.handle, CloseReason::Revoked).unwrap();
    }

    #[test]
    fn media_wipe_handles_partial_words_and_unaligned_subslices() {
        for offset in 0..8 {
            for length in 0..32 {
                let mut bytes = [0x5a; 48];
                wipe_bytes(&mut bytes[offset..offset + length]);
                assert!(bytes[..offset].iter().all(|b| *b == 0x5a));
                assert!(bytes[offset..offset + length].iter().all(|b| *b == 0));
                assert!(bytes[offset + length..].iter().all(|b| *b == 0x5a));
            }
        }
    }

    #[test]
    fn surface_poll_caches_only_an_unchanged_projection() {
        let token = "android_work_cached_surface";
        let fixture = LoopbackFixture::start(token, 21);
        let opened = open_session(fixture.open_params(token, 21, Role::Control, true)).unwrap();
        let reply = || {
            let json = SESSIONS
                .with(opened.handle, WorkSessionState::surface_json)
                .unwrap();
            assert_eq!(json.as_ref(), ok_json(surface_snapshot(opened.handle)));
            json
        };
        let empty = reply();
        assert!(Arc::ptr_eq(&empty, &reply()));
        apply_presented_snapshot(opened.handle);
        let populated = reply();
        assert!(!Arc::ptr_eq(&empty, &populated));
        assert!(Arc::ptr_eq(&populated, &reply()));
        SESSIONS
            .with(opened.handle, |state| {
                let key = SurfaceKey::new(WindowId::new(1), Incarnation::new(1));
                if state.presented_surfaces.remove(&key).is_none() {
                    state.presented_surfaces.insert(key, 1);
                }
            })
            .unwrap();
        let changed = reply();
        assert!(!Arc::ptr_eq(&populated, &changed));
        assert!(Arc::ptr_eq(&changed, &reply()));
        close_session(opened.handle, CloseReason::Disconnect).unwrap();
        fixture.stop();
    }

    #[test]
    fn surface_snapshot_projection_focus_input_and_release_input() {
        let token = "android_work_surface_tok";
        let fixture = LoopbackFixture::start(token, 21);
        let opened = open_session(fixture.open_params(token, 21, Role::Control, true)).unwrap();

        let snap_json = serde_json::json!({
            "revision": 3,
            "focused": { "window": 100, "incarnation": 1 },
            "present_frame_revision": 1,
            "surfaces": [
                {
                    "window": 1,
                    "incarnation": 1,
                    "kind": "monitor",
                    "x": 0,
                    "y": 0,
                    "width": 2560,
                    "height": 1440,
                    "scale_pct": 150
                },
                {
                    "window": 100,
                    "incarnation": 1,
                    "kind": "application",
                    "x": 100,
                    "y": 120,
                    "width": 1280,
                    "height": 720,
                    "scale_pct": 100
                },
                {
                    "window": 101,
                    "incarnation": 1,
                    "kind": "dialog",
                    "parent": { "window": 100, "incarnation": 1 },
                    "modal": true,
                    "x": 200,
                    "y": 220,
                    "width": 640,
                    "height": 480,
                    "scale_pct": 100
                }
            ]
        })
        .to_string();

        let projected = apply_snapshot_json(opened.handle, &snap_json).unwrap();
        assert_eq!(projected.revision, 3);
        assert_eq!(projected.surfaces.len(), 3);
        // Modal dialog owns focus per WindowController focus rules.
        assert_eq!(
            projected.focused,
            Some(SurfaceKeyDto {
                window: 101,
                incarnation: 1
            })
        );
        assert_eq!(projected.surfaces[0].kind, "monitor");
        assert_eq!(projected.surfaces[1].kind, "application");
        assert_eq!(projected.surfaces[2].kind, "dialog");
        assert!(projected.surfaces[2].modal);
        assert!(projected.surfaces[2].focused);

        // Apply a non-modal snapshot and verify focus switching + pointer/stylus + key + ReleaseInput.
        let app_snap = serde_json::json!({
            "revision": 4,
            "focused": { "window": 100, "incarnation": 1 },
            "present_frame_revision": 2,
            "surfaces": [
                {
                    "window": 1,
                    "incarnation": 1,
                    "kind": "monitor",
                    "x": 0,
                    "y": 0,
                    "width": 1920,
                    "height": 1080,
                    "scale_pct": 100
                },
                {
                    "window": 100,
                    "incarnation": 1,
                    "kind": "application",
                    "x": 0,
                    "y": 0,
                    "width": 1280,
                    "height": 720,
                    "scale_pct": 100
                }
            ]
        })
        .to_string();
        let projected = apply_snapshot_json(opened.handle, &app_snap).unwrap();
        assert_eq!(
            projected.focused,
            Some(SurfaceKeyDto {
                window: 100,
                incarnation: 1
            })
        );

        // What is pressed before the PC takes input only waits.
        assert!(send_key(opened.handle, 0x04, true).unwrap());
        let tap = PointerInput {
            window_id: 100,
            incarnation: 1,
            view_width: 1280,
            view_height: 720,
            x: 320.0,
            y: 240.0,
            action: PointerAction::Down(1),
        };
        assert!(send_pointer(opened.handle, tap).unwrap());
        let waiting = surface_snapshot(opened.handle).unwrap();
        assert_eq!(waiting.held_input_count, 0);
        SESSIONS
            .with(opened.handle, |state| {
                let mut controller = lock(&state.controller);
                let app = SurfaceKey::new(WindowId::new(100), Incarnation::new(1));
                let view = ViewSize {
                    width: 1280,
                    height: 720,
                };
                let press = PointerAction::Down(1);
                for queued in [
                    controller.queue_key(0x04, true),
                    controller.queue_pointer(app, view, 320.0, 240.0, press),
                ] {
                    controller.dispatch(queued.unwrap()).unwrap();
                }
            })
            .unwrap();
        let before_release = surface_snapshot(opened.handle).unwrap();
        assert_eq!(before_release.held_input_count, 2);

        // Local ReleaseInput immediately clears all held inputs while keeping the session alive.
        let released = release_input(opened.handle).unwrap();
        assert_eq!(released.released_count, 2);
        assert_eq!(released.held_input_count, 0);
        let after_release = surface_snapshot(opened.handle).unwrap();
        assert_eq!(after_release.phase, "attached");
        assert_eq!(after_release.held_input_count, 0);
        assert!(workspaces::is_registered(opened.workspace_handle));

        // Focus switch to monitor updates projection.
        let switched = focus_surface(opened.handle, 1, 1).unwrap();
        assert_eq!(
            switched.focused,
            Some(SurfaceKeyDto {
                window: 1,
                incarnation: 1
            })
        );

        close_session(opened.handle, CloseReason::Handoff).unwrap();
        assert!(!workspaces::is_registered(opened.workspace_handle));
        fixture.stop();
    }

    fn open_webauthn_fixture(token: &str, generation: u64) -> (i64, LoopbackFixture) {
        let fixture = LoopbackFixture::start(token, generation);
        let opened = open_session(fixture.open_params(token, generation, Role::Control, false))
            .expect("open Work session");
        let snapshot = serde_json::json!({
            "revision": 1,
            "focused": { "window": 100, "incarnation": 1 },
            "present_frame_revision": 1,
            "surfaces": [{
                "window": 100,
                "incarnation": 1,
                "kind": "application",
                "x": 0,
                "y": 0,
                "width": 1280,
                "height": 720,
                "scale_pct": 100
            }]
        })
        .to_string();
        apply_snapshot_json(opened.handle, &snapshot).expect("present surface frame");
        (opened.handle, fixture)
    }

    #[test]
    fn webauthn_channel_binds_reports_sanitized_requests_and_clears_on_cancel_and_revocation() {
        let token = "android_work_webauthn_tok_1";
        let generation = 27;
        let ceremony_a = [0x6b; 16];
        let ceremony_b = [0x7c; 16];
        let ceremony_c = [0x8d; 16];
        let request_cbor = vec![0x02, 0xa2, 0x01, 0x61, 0x78, 0x02, 0x43, 0x01, 0x02, 0x03];
        let response_cbor = vec![0x00, 0xa1, 0x02, 0x41, 0x09];
        let server_token = token.to_owned();
        let server_request_cbor = request_cbor.clone();
        let server_response_cbor = response_cbor.clone();
        let fixture = LoopbackFixture::spawn_scripted(token, generation, move |mut transport| {
            let binding = transport.receive().expect("binding request");
            assert!(binding.starts_with(b"RWBN"));
            let mut host_channel = transport
                .respond(|srv, raw, send| -> Result<_, WorkChannelError> {
                    let verified = srv.receive(&server_token, generation, raw)?;
                    let (channel, reply) = verified.webauthn([0x4d; 16])?;
                    if !send(&reply) {
                        return Err(WorkChannelError::Unavailable);
                    }
                    Ok(channel)
                })
                .expect("respond WebAuthn binding");

            // The client asserts RWWA v1 as soon as the binding is active.
            let version_raw = transport.receive().expect("client version record");
            assert_eq!(
                host_channel.open(&version_raw).unwrap(),
                WireWebAuthnRecord::version(1).unwrap()
            );

            // Two concurrent host requests: the client accepts A and rejects B Busy.
            let req_a =
                WireWebAuthnRecord::request(ceremony_a, "github.com", 30_000, &server_request_cbor)
                    .unwrap();
            let req_b =
                WireWebAuthnRecord::request(ceremony_b, "gitlab.com", 20_000, &[0x02, 0xa0])
                    .unwrap();
            transport.send(&host_channel.seal(&req_a).unwrap()).unwrap();
            transport.send(&host_channel.seal(&req_b).unwrap()).unwrap();
            let busy_raw = transport.receive().expect("Busy cancel for second request");
            assert_eq!(
                host_channel.open(&busy_raw).unwrap(),
                WireWebAuthnRecord::cancel(ceremony_b, WebAuthnCancelReason::Busy).unwrap()
            );

            // Client response A arrives authenticated and exact.
            let response_raw = transport.receive().expect("client response");
            assert_eq!(
                host_channel.open(&response_raw).unwrap(),
                WireWebAuthnRecord::response(ceremony_a, 0, &server_response_cbor).unwrap()
            );

            // A fresh request is cancelled explicitly by the user.
            let req_c =
                WireWebAuthnRecord::request(ceremony_c, "example.org", 15_000, &[0x02, 0xa0])
                    .unwrap();
            transport.send(&host_channel.seal(&req_c).unwrap()).unwrap();
            let cancel_raw = transport.receive().expect("user cancel");
            assert_eq!(
                host_channel.open(&cancel_raw).unwrap(),
                WireWebAuthnRecord::cancel(ceremony_c, WebAuthnCancelReason::UserCancelled)
                    .unwrap()
            );

            // A request pending during grant revocation is cancelled with GrantRevoked.
            let req_d =
                WireWebAuthnRecord::request([0x9e; 16], "example.net", 12_000, &[0x02, 0xa0])
                    .unwrap();
            transport.send(&host_channel.seal(&req_d).unwrap()).unwrap();
            let revoked_raw = transport.receive().expect("revocation cancel");
            assert_eq!(
                host_channel.open(&revoked_raw).unwrap(),
                WireWebAuthnRecord::cancel([0x9e; 16], WebAuthnCancelReason::GrantRevoked).unwrap()
            );
        });

        let opened =
            open_session(fixture.open_params(token, generation, Role::Control, false)).unwrap();
        let snapshot = serde_json::json!({
            "revision": 1,
            "focused": { "window": 100, "incarnation": 1 },
            "present_frame_revision": 1,
            "surfaces": [{
                "window": 100,
                "incarnation": 1,
                "kind": "application",
                "x": 0,
                "y": 0,
                "width": 1280,
                "height": 720,
                "scale_pct": 100
            }]
        })
        .to_string();
        apply_snapshot_json(opened.handle, &snapshot).expect("present surface frame");
        control_channel(opened.handle, r#"{"op":"begin_webauthn"}"#)
            .expect("begin WebAuthn channel");

        wait_for_bound(opened.handle, "webauthn");

        // Receive both concurrent requests and drain the Busy refusal to the host.
        let mut received = 0;
        let deadline = Instant::now() + Duration::from_secs(5);
        while Instant::now() < deadline && received < 2 {
            let poll = poll_session(opened.handle).unwrap();
            if poll.event == "received" && poll.service.as_deref() == Some("webauthn") {
                received += 1;
            } else {
                std::thread::sleep(Duration::from_millis(1));
            }
        }
        assert_eq!(received, 2, "both host requests must arrive");

        let pending = poll_web_authn(opened.handle)
            .unwrap()
            .expect("pending request");
        assert_eq!(pending.event, "request");
        assert_eq!(pending.rp_id.as_deref(), Some("github.com"));
        assert_eq!(pending.timeout_ms, Some(30_000));
        assert_eq!(
            base64_decode(&pending.ceremony_id).unwrap(),
            ceremony_a.to_vec()
        );
        assert_eq!(
            base64_decode(pending.cbor_b64.as_deref().unwrap()).unwrap(),
            request_cbor
        );
        let debug = format!("{pending:?}");
        assert!(!debug.contains(pending.cbor_b64.as_deref().unwrap()));

        assert!(respond_web_authn(opened.handle, &ceremony_a, &response_cbor).unwrap());
        assert!(poll_web_authn(opened.handle).unwrap().is_none());
        assert!(respond_web_authn(opened.handle, &ceremony_a, &response_cbor).is_err());

        // Receive request C and cancel it explicitly (idempotent follow-up).
        let deadline = Instant::now() + Duration::from_secs(5);
        let mut saw_c = false;
        while Instant::now() < deadline {
            let poll = poll_session(opened.handle).unwrap();
            if poll.event == "received" && poll.service.as_deref() == Some("webauthn") {
                saw_c = true;
                break;
            }
            std::thread::sleep(Duration::from_millis(1));
        }
        assert!(saw_c, "request C must arrive");
        let pending_c = poll_web_authn(opened.handle).unwrap().expect("pending C");
        assert_eq!(
            base64_decode(&pending_c.ceremony_id).unwrap(),
            ceremony_c.to_vec()
        );
        assert!(cancel_web_authn(opened.handle, &ceremony_c).unwrap());
        assert!(poll_web_authn(opened.handle).unwrap().is_none());
        assert!(!cancel_web_authn(opened.handle, &ceremony_c).unwrap());

        // Receive request D, then revoke the grant via session teardown.
        let deadline = Instant::now() + Duration::from_secs(5);
        let mut saw_d = false;
        while Instant::now() < deadline {
            let poll = poll_session(opened.handle).unwrap();
            if poll.event == "received" && poll.service.as_deref() == Some("webauthn") {
                saw_d = true;
                break;
            }
            std::thread::sleep(Duration::from_millis(1));
        }
        assert!(saw_d, "request D must arrive");
        let pending_d = poll_web_authn(opened.handle).unwrap().expect("pending D");
        assert_eq!(
            base64_decode(&pending_d.ceremony_id).unwrap(),
            vec![0x9e; 16]
        );
        let report = close_session(opened.handle, CloseReason::Revoked).unwrap();
        assert!(report.closed);
        assert!(poll_web_authn(opened.handle).is_err());
        fixture.stop();
    }

    #[test]
    fn webauthn_validation_rejects_bad_inputs_and_never_logs_payloads() {
        let token = "android_work_webauthn_tok_2";
        let (handle, fixture) = open_webauthn_fixture(token, 28);
        assert!(respond_web_authn(handle, &[0; 16], &[0x00]).is_err());
        assert!(respond_web_authn(handle, &[1; 15], &[0x00]).is_err());
        assert!(respond_web_authn(handle, &[1; 16], &[0x00]).is_err());
        assert!(cancel_web_authn(handle, &[0; 16]).is_err());
        assert!(poll_web_authn(handle).unwrap().is_none());

        // Inject a pending request to exercise oversized/empty responses and zeroization.
        let secret_cbor = vec![0x02, 0xde, 0xad, 0xbe, 0xef];
        SESSIONS
            .with(handle, |state| {
                state.web_authn_pending = Some(PendingWebAuthn {
                    ceremony_id: [0x55; 16],
                    rp_id: "github.com".into(),
                    timeout_ms: 30_000,
                    cbor: secret_cbor.clone(),
                });
                assert!(!format!("{:?}", state.web_authn_pending).contains("deadbeef"));
            })
            .unwrap();
        assert!(respond_web_authn(handle, &[0x55; 16], &[]).is_err());
        let oversized = vec![0u8; MAX_WEBAUTHN_PAYLOAD + 1];
        assert!(respond_web_authn(handle, &[0x55; 16], &oversized).is_err());
        let pending = poll_web_authn(handle).unwrap().unwrap();
        assert_eq!(
            base64_decode(pending.cbor_b64.as_deref().unwrap()).unwrap(),
            secret_cbor
        );
        // Explicit cancel clears the staged slot.
        assert!(cancel_web_authn(handle, &[0x55; 16]).unwrap());
        SESSIONS
            .with(handle, |state| {
                assert!(state.web_authn_pending.is_none());
                assert!(state.web_authn_cancel.is_none());
            })
            .unwrap();
        close_session(handle, CloseReason::Disconnect).unwrap();
        fixture.stop();
    }

    #[test]
    fn capabilities_gate_wheel_pen_tablet_clipboard_image_and_text_limits() {
        let token = "android_work_caps_tok";
        let fixture = LoopbackFixture::start(token, 30);
        let opened = open_session(fixture.open_params(token, 30, Role::Control, false)).unwrap();
        let mut caps = WorkstationCapabilities::default();
        let sample = PenSample {
            x: 10,
            y: 10,
            pressure: 512,
            tilt_x: 0,
            tilt_y: 0,
            buttons: 0x04,
            flags: 0x01,
        };

        // Without host capabilities or the Tablet grant, additive input paths fail closed.
        assert!(send_wheel(opened.handle, 1, 1, 10, 10, 0, 1).is_err());
        assert!(send_pen(opened.handle, 1, 1, sample).is_err());
        assert!(!release_pen(opened.handle).unwrap());

        caps.wheel_input = true;
        caps.pen_input = true;
        caps.clipboard_image = true;
        set_capabilities(opened.handle, caps, false).unwrap();
        let err = send_pen(opened.handle, 1, 1, sample).unwrap_err();
        assert!(err.contains("Tablet"));
        set_capabilities(opened.handle, caps, true).unwrap();
        // Capability + grant pass local gating; without a matching focused surface and bound input
        // route it still refuses cleanly.
        assert!(send_pen(opened.handle, 1, 1, sample).is_err());
        assert!(
            send_pen(
                opened.handle,
                1,
                1,
                PenSample {
                    pressure: 1025,
                    ..sample
                }
            )
            .is_err()
        );
        assert!(send_wheel(opened.handle, 1, 1, 10, 10, 0, 1).is_err());

        // Incoming RGBA images are gated by capability + read grant, drained once and wiped.
        SESSIONS
            .with(opened.handle, |state| {
                state.clipboard_access.read = true;
                state.incoming_clipboard_image = Some(QueuedClipboardImage {
                    revision: 4,
                    width: 2,
                    height: 1,
                    rgba: vec![0xAB; 8],
                });
            })
            .unwrap();
        let meta = peek_clipboard_image(opened.handle).unwrap().unwrap();
        assert_eq!(meta.width, 2);
        assert_eq!(meta.height, 1);
        assert_eq!(meta.length, 8);
        let mut too_small = [0u8; 4];
        assert!(drain_clipboard_image(opened.handle, &mut too_small).is_err());
        let mut out = [0u8; 8];
        let drained = drain_clipboard_image(opened.handle, &mut out)
            .unwrap()
            .unwrap();
        assert_eq!(drained.revision, 4);
        assert_eq!(out, [0xAB; 8]);
        assert!(peek_clipboard_image(opened.handle).unwrap().is_none());

        // Unsupported capability never returns a queued image and clears it.
        caps.clipboard_image = false;
        set_capabilities(opened.handle, caps, true).unwrap();
        SESSIONS
            .with(opened.handle, |state| {
                state.incoming_clipboard_image = Some(QueuedClipboardImage {
                    revision: 5,
                    width: 1,
                    height: 1,
                    rgba: vec![1, 2, 3, 4],
                });
            })
            .unwrap();
        assert!(peek_clipboard_image(opened.handle).unwrap().is_none());
        SESSIONS
            .with(opened.handle, |state| {
                assert!(state.incoming_clipboard_image.is_none());
            })
            .unwrap();

        // Full clipboard text up to 1 MiB validates; over the protocol limit fails first and a
        // large (over the old 8 KiB cap) valid text reaches the missing route check instead.
        SESSIONS
            .with(opened.handle, |state| {
                state.clipboard_access.write = true;
                let over = copy_clipboard_text_locked(state, "a".repeat(1024 * 1024)).unwrap_err();
                assert!(over.contains("size limit") || over.contains("1 MiB"));
                let large = copy_clipboard_text_locked(state, "w".repeat(200_000)).unwrap_err();
                assert!(large.contains("route is not active"));
            })
            .unwrap();

        // Direct file requests require a live staging path and matching direction before any send.
        let tmp = temp_test_dir("nightjar-android-work-file-gate");
        let staging = tmp.join("stage.part");
        std::fs::File::create(&staging).unwrap();
        let sha = "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad";
        let err = begin_direct_file(
            opened.handle,
            1,
            "download",
            3,
            11,
            2,
            11,
            0,
            sha,
            7,
            staging.to_str().unwrap(),
            "file.txt",
        )
        .unwrap_err();
        assert!(err.contains("download"));
        let err = begin_direct_file(
            opened.handle,
            1,
            "sideways",
            3,
            11,
            2,
            11,
            0,
            sha,
            7,
            staging.to_str().unwrap(),
            "file.txt",
        )
        .unwrap_err();
        assert!(err.contains("direction"));
        assert!(begin_resume_file(opened.handle, 99).is_err());
        assert!(poll_file_event(opened.handle).unwrap().is_none());
        let _ = std::fs::remove_dir_all(&tmp);

        close_session(opened.handle, CloseReason::Disconnect).unwrap();
        fixture.stop();
    }

    #[test]
    fn jlong_id_u64_preserves_high_bit_unsigned_ids_and_rejects_zero() {
        assert!(jlong_id_u64(0, "id").is_err());
        for expected in [1u64, 42, (1u64 << 63), (1u64 << 63) + 1, u64::MAX] {
            let as_jlong = expected as jlong;
            assert_eq!(jlong_id_u64(as_jlong, "id").unwrap(), expected);
        }
        // Negative Java long values must NEVER fail opaque ID conversion when bit 63 is set.
        assert_eq!(jlong_id_u64(i64::MIN, "share").unwrap(), 1u64 << 63);
        assert_eq!(jlong_id_u64(-1, "source").unwrap(), u64::MAX);
    }

    #[test]
    fn drain_clipboard_image_json_envelope_is_flat_and_handles_errors() {
        let token = "android_work_clip_img_env";
        let fixture = LoopbackFixture::start(token, 41);
        let opened = open_session(fixture.open_params(token, 41, Role::Control, false)).unwrap();
        let caps = WorkstationCapabilities {
            clipboard_image: true,
            ..Default::default()
        };
        set_capabilities(opened.handle, caps, false).unwrap();

        SESSIONS
            .with(opened.handle, |state| {
                state.clipboard_access.read = true;
                state.incoming_clipboard_image = Some(QueuedClipboardImage {
                    revision: 12,
                    width: 2,
                    height: 2,
                    rgba: vec![0x5A; 16],
                });
            })
            .unwrap();

        // Missing buffer returns an error envelope (never null).
        let missing = drain_clipboard_image_envelope(opened.handle, None, |_| true);
        let missing_json: serde_json::Value = serde_json::from_str(&missing).unwrap();
        assert!(missing_json.get("error").is_some());
        assert!(missing_json.get("ok").is_none());

        // Undersized buffer returns an error envelope and preserves the queued image.
        let small = drain_clipboard_image_envelope(opened.handle, Some(8), |_| true);
        let small_json: serde_json::Value = serde_json::from_str(&small).unwrap();
        assert!(small_json.get("error").is_some());

        // Valid buffer returns a flat {"ok":{"revision":12,"width":2,"height":2,"length":16}}.
        let mut copied = Vec::new();
        let drained = drain_clipboard_image_envelope(opened.handle, Some(16), |bytes| {
            copied.extend_from_slice(bytes);
            true
        });
        let parsed: serde_json::Value = serde_json::from_str(&drained).unwrap();
        assert_eq!(copied, vec![0x5A; 16]);
        let ok = parsed
            .get("ok")
            .and_then(|v| v.as_object())
            .expect("flat ok object");
        assert!(
            ok.get("Ok").is_none(),
            "envelope must never nest Result::Ok"
        );
        assert_eq!(ok.get("revision").and_then(|v| v.as_u64()), Some(12));
        assert_eq!(ok.get("width").and_then(|v| v.as_u64()), Some(2));
        assert_eq!(ok.get("height").and_then(|v| v.as_u64()), Some(2));
        assert_eq!(ok.get("length").and_then(|v| v.as_u64()), Some(16));

        // Second drain returns {"ok":null}.
        let empty = drain_clipboard_image_envelope(opened.handle, Some(16), |_| true);
        let empty_json: serde_json::Value = serde_json::from_str(&empty).unwrap();
        assert_eq!(empty_json.get("ok"), Some(&serde_json::Value::Null));

        close_session(opened.handle, CloseReason::Disconnect).unwrap();
        fixture.stop();
    }

    #[test]
    fn cjk_clipboard_text_above_1mib_utf8_within_utf16_limit_validates() {
        let token = "android_work_cjk_clip";
        let fixture = LoopbackFixture::start(token, 42);
        let opened = open_session(fixture.open_params(token, 42, Role::Control, false)).unwrap();

        // 400_000 CJK chars = 1_200_000 UTF-8 bytes (> 1 MiB) but 800_002 UTF-16 bytes (<= 1 MiB).
        let cjk = "漢".repeat(400_000);
        assert!(cjk.len() > 1024 * 1024);
        SESSIONS
            .with(opened.handle, |state| {
                state.clipboard_access.write = true;
                let err = copy_clipboard_text_locked(state, cjk).unwrap_err();
                assert!(
                    err.contains("route is not active"),
                    "valid UTF-16 CJK text should pass validation, got: {err}"
                );
            })
            .unwrap();

        // 524_288 ASCII chars = 1_048_578 UTF-16 bytes including NUL (> 1 MiB) must fail validation.
        let over_utf16 = "a".repeat(524_288);
        SESSIONS
            .with(opened.handle, |state| {
                state.clipboard_access.write = true;
                let err = copy_clipboard_text_locked(state, over_utf16).unwrap_err();
                assert!(err.contains("1 MiB") || err.contains("invalid"));
            })
            .unwrap();

        close_session(opened.handle, CloseReason::Disconnect).unwrap();
        fixture.stop();
    }

    #[test]
    fn microphone_capability_withdrawal_stops_capture_and_rejects_pcm() {
        let token = "android_work_mic_cap";
        let fixture = LoopbackFixture::start(token, 43);
        let opened = open_session(fixture.open_params(token, 43, Role::Control, false)).unwrap();
        let pcm = vec![0i16; AudioDirection::Microphone.samples()];

        assert!(send_microphone_pcm(opened.handle, &pcm).is_err());

        let mut caps = WorkstationCapabilities {
            microphone: true,
            ..Default::default()
        };
        set_capabilities(opened.handle, caps, false).unwrap();
        SESSIONS
            .with(opened.handle, |state| {
                state.audio_mic_enabled = true;
            })
            .unwrap();
        // Capability + enabled pass local gate and reach missing route error.
        let err = send_microphone_pcm(opened.handle, &pcm).unwrap_err();
        assert!(err.contains("route is not active"));

        // Withdrawing capability clears audio_mic_enabled immediately and refuses PCM.
        caps.microphone = false;
        set_capabilities(opened.handle, caps, false).unwrap();
        let err = send_microphone_pcm(opened.handle, &pcm).unwrap_err();
        assert!(err.contains("not enabled"));
        SESSIONS
            .with(opened.handle, |state| {
                assert!(!state.audio_mic_enabled);
            })
            .unwrap();

        close_session(opened.handle, CloseReason::Disconnect).unwrap();
        fixture.stop();
    }

    #[test]
    fn clipboard_file_destination_and_image_bounds_are_enforced() {
        let token = "android_work_clip_file_rules";
        let fixture = LoopbackFixture::start(token, 44);
        let opened = open_session(fixture.open_params(token, 44, Role::Control, false)).unwrap();
        let empty_sha = "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855";

        // Download requires destination == source; upload requires destination == 1.
        let err = begin_clipboard_file(
            opened.handle,
            1,
            "download",
            10,
            20,
            1,
            21,
            0,
            empty_sha,
            "/nonexistent",
            "a.txt",
        )
        .unwrap_err();
        assert!(err.contains("destination"));

        let err = begin_clipboard_file(
            opened.handle,
            2,
            "upload",
            10,
            20,
            1,
            2,
            0,
            empty_sha,
            "/nonexistent",
            "a.txt",
        )
        .unwrap_err();
        assert!(err.contains("destination"));

        // Image bounds reject > 32 MiB and > 16384 dimensions before copying.
        assert!(expected_clipboard_image_len(0, 1).is_err());
        assert!(expected_clipboard_image_len(16_385, 1).is_err());
        assert!(expected_clipboard_image_len(4096, 4096).is_err());
        assert_eq!(
            expected_clipboard_image_len(2048, 2048).unwrap(),
            16 * 1024 * 1024
        );

        close_session(opened.handle, CloseReason::Disconnect).unwrap();
        fixture.stop();
    }

    pub(super) fn build_encrypted_rwvd_idr(
        generation: u64,
        window: u64,
        incarnation: u64,
        key: &[u8; 16],
        frame_num: u32,
        seq_start: u16,
    ) -> Vec<u8> {
        let payload = [
            0, 0, 0, 1, 0x67, 0x42, 0x00, 0x1f, 0, 0, 0, 1, 0x68, 0xce, 0x3c, 0x80, 0, 0, 0, 1,
            0x65, 0x88, 0x84, 0x21, 0xa0,
        ];
        build_encrypted_rwvd(
            generation,
            window,
            incarnation,
            key,
            frame_num,
            seq_start,
            (2, &payload), // an IDR in the frame header
        )
    }

    /// A picture that fits into one packet.
    fn build_encrypted_rwvd(
        generation: u64,
        window: u64,
        incarnation: u64,
        key: &[u8; 16],
        frame_num: u32,
        seq: u16,
        picture: (u8, &[u8]),
    ) -> Vec<u8> {
        let mut records = build_encrypted_rwvds(
            generation,
            (window, incarnation),
            key,
            frame_num,
            seq,
            picture,
        );
        assert_eq!(records.len(), 1);
        records.remove(0)
    }

    /// The records of one picture, as many as it needs.
    fn build_encrypted_rwvds(
        generation: u64,
        (window, incarnation): (u64, u64),
        key: &[u8; 16],
        frame_num: u32,
        seq_start: u16,
        (frame_type, payload): (u8, &[u8]),
    ) -> Vec<Vec<u8>> {
        const PACKET_SIZE: usize = 1392;
        const SLICE: usize = PACKET_SIZE - 16;
        let mut data = vec![1, 0, 0, frame_type];
        let total = payload.len() + 8;
        let last = if total.is_multiple_of(SLICE) {
            SLICE
        } else {
            total % SLICE
        };
        data.extend_from_slice(&(last as u16).to_le_bytes());
        data.extend_from_slice(&[0, 0]);
        data.extend_from_slice(payload);

        let shards = data.chunks(SLICE).len();
        let gcm = nightjar_core::crypto::Gcm::new(key);
        let record = |(shard, part): (usize, &[u8])| {
            let seq = seq_start + shard as u16;
            let mut pkt = vec![0u8; PACKET_SIZE + 16];
            pkt[0] = 0x90;
            pkt[2..4].copy_from_slice(&seq.to_be_bytes());
            pkt[4..8].copy_from_slice(&(frame_num * 1500).to_be_bytes());
            // The stream packet index, which counts on with the sequence.
            pkt[16..20].copy_from_slice(&(u32::from(seq) << 8).to_le_bytes());
            pkt[20..24].copy_from_slice(&frame_num.to_le_bytes());
            // Picture data, and the picture's first and last packet.
            pkt[24] = 1 | (u8::from(shard == 0) << 2) | (u8::from(shard + 1 == shards) << 1);
            pkt[26] = 0x10;
            let info = (shards << 22 | shard << 12) as u32; // 0% FEC
            pkt[28..32].copy_from_slice(&info.to_le_bytes());
            pkt[32..32 + part.len()].copy_from_slice(part);

            let mut iv = [0u8; 12];
            iv[..8].copy_from_slice(&u64::from(seq).to_le_bytes());
            let tag = gcm.seal_in_place(&iv, &mut pkt).unwrap();
            let mut datagram = Vec::with_capacity(32 + 12 + 4 + 16 + pkt.len());
            datagram.extend_from_slice(b"RWVD");
            datagram.extend_from_slice(&[1, 0, 0, 0]);
            datagram.extend_from_slice(&generation.to_le_bytes());
            datagram.extend_from_slice(&window.to_le_bytes());
            datagram.extend_from_slice(&incarnation.to_le_bytes());
            datagram.extend_from_slice(&iv);
            datagram.extend_from_slice(&frame_num.to_le_bytes());
            datagram.extend_from_slice(&tag);
            datagram.extend_from_slice(&pkt);
            datagram
        };
        data.chunks(SLICE).enumerate().map(record).collect()
    }

    #[test]
    fn first_video_fragment_yields_before_an_already_buffered_file_reply() {
        let fragment = VideoFeedProjection {
            queued: false,
            request_keyframe: false,
        };
        let mut notified = false;
        // The first fragment must end this poll without reading the next record,
        // even if receive() could immediately return the RWBN file reply.
        assert!(!continue_video_poll(&mut notified, &fragment, 1));
        assert!(continue_video_poll(&mut notified, &fragment, 1));
        assert!(!continue_video_poll(
            &mut notified,
            &fragment,
            MAX_VIDEO_RECORDS_PER_POLL
        ));
        for queued in [true, false] {
            let boundary = VideoFeedProjection {
                queued,
                request_keyframe: !queued,
            };
            assert!(!continue_video_poll(&mut notified, &boundary, 1));
            assert!(!notified);
            assert!(!continue_video_poll(&mut notified, &fragment, 1));
        }
    }

    #[test]
    fn loopback_tls_video_input_multiplexed_reconnect_and_revocation() {
        let token = "android_work_full_loopback";
        let generation = 55u64;
        let window_id = (1u64 << 63) + 77;
        let incarnation = (1u64 << 63) + 3;
        let share_id = (1u64 << 63) + 9;
        let source_id = (1u64 << 63) + 19;
        let version_id = (1u64 << 63) + 5;
        let policy_rev = (1u64 << 63) + 11;
        let empty_sha_hex = "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855";
        let empty_sha = parse_sha256_hex(empty_sha_hex).unwrap();
        let upload_bytes = b"workstation-payload-bytes";
        let upload_sha_hex = "a579fd887a6a5dfd778224515a5051bd47d912c450954bf32feee71f49b1f010";
        let upload_sha = parse_sha256_hex(upload_sha_hex).unwrap();

        let tok1 = token.to_owned();
        let tok2 = "android_work_full_loopback_2".to_owned();

        let track = default_test_track(window_id, incarnation);
        let empty_file = WorkFile {
            direction: FileDirection::Download,
            share: share_id,
            source: source_id,
            version: version_id,
            destination: source_id,
            size: 0,
            sha256: empty_sha,
        };
        let upload_file = WorkFile {
            direction: FileDirection::Upload,
            share: share_id,
            source: source_id + 1,
            version: version_id,
            destination: source_id + 2,
            size: upload_bytes.len() as u64,
            sha256: upload_sha,
        };

        let fixture1 = LoopbackFixture::spawn_scripted(token, generation, move |mut transport| {
            // 1. RWBN kind 5 video negotiation.
            let raw = transport.receive().expect("rwbn video 1");
            assert_eq!(&raw[..4], b"RWBN");
            assert_eq!(raw[5], 5);
            let streams = transport
                .respond(|srv, raw, send| -> Result<_, WorkChannelError> {
                    let verified = srv.receive(&tok1, generation, raw)?;
                    let (streams, reply) = verified.video([0x11; 16], &[track], &[], None)?;
                    if !send(&reply) {
                        return Err(WorkChannelError::Unavailable);
                    }
                    Ok(streams)
                })
                .expect("video bind 1");
            let key1: [u8; 16] = *streams[0].key;

            // Send first encrypted IDR RWVD packet.
            let rwvd1 = build_encrypted_rwvd_idr(generation, window_id, incarnation, &key1, 1, 1);
            transport.send(&rwvd1).unwrap();

            // The desktop sends just one frame. It accepts a key both before and after release.
            for salt in [0x22, 0x23] {
                if salt == 0x23 {
                    let stop = transport.receive().expect("release input");
                    assert_eq!(&stop[..4], b"RWST");
                }
                let raw = transport.receive().expect("rwbn input");
                assert_eq!(&raw[..4], b"RWBN");
                let mut input_ch = transport
                    .respond(|srv, raw, send| -> Result<_, WorkChannelError> {
                        let verified = srv.receive(&tok1, generation, raw)?;
                        let (ch, reply) = verified.input([salt; 16])?;
                        if !send(&reply) {
                            return Err(WorkChannelError::Unavailable);
                        }
                        Ok(ch)
                    })
                    .expect("input bind");

                // Receive one authenticated key event over RWIP.
                let key_raw = transport.receive().expect("rwip key");
                assert_eq!(&key_raw[..4], b"RWIP");
                assert!(input_ch.open(&key_raw).is_ok());
            }

            // 3. Client negotiates Playback audio and Clipboard (with files_read/write).
            let _raw = transport.receive().expect("rwbn playback");
            let mut audio_ch = transport
                .respond(|srv, raw, send| -> Result<_, WorkChannelError> {
                    let verified = srv.receive(&tok1, generation, raw)?;
                    let (ch, reply) = verified.audio([0x33; 16])?;
                    if !send(&reply) {
                        return Err(WorkChannelError::Unavailable);
                    }
                    Ok(ch)
                })
                .expect("audio bind");

            let _raw = transport.receive().expect("rwbn clipboard");
            let mut clip_ch = transport
                .respond(|srv, raw, send| -> Result<_, WorkChannelError> {
                    let verified = srv.receive(&tok1, generation, raw)?;
                    let access = ClipboardAccess {
                        read: true,
                        write: true,
                        files_read: true,
                        files_write: true,
                    };
                    let (ch, reply) = verified.clipboard([0x44; 16], access)?;
                    if !send(&reply) {
                        return Err(WorkChannelError::Unavailable);
                    }
                    Ok(ch)
                })
                .expect("clipboard bind");

            // Multiplex audio block + clipboard file offer + RWVD frame!
            let block = AudioBlock::new(AudioDirection::Playback, &vec![42i16; 480]).unwrap();
            transport.send(&audio_ch.seal(&block).unwrap()).unwrap();
            let offer = ClipboardItem::Files(vec![ClipboardFileEntry {
                share: share_id,
                source: source_id,
                version: version_id,
                size: 0,
                sha256: empty_sha,
                name: "empty.txt".to_owned(),
            }]);
            transport.send(&clip_ch.seal(&offer).unwrap()).unwrap();

            // 4. Client initiates RWBN kind 7 empty clipboard download while RWVD arrives
            // concurrently (proves H2 demux never aborts pending file replies!).
            let raw = transport.receive().expect("rwbn kind 7");
            assert_eq!(&raw[..4], b"RWBN");
            assert_eq!(raw[5], 7);
            let rwvd_mid =
                build_encrypted_rwvd_idr(generation, window_id, incarnation, &key1, 2, 2);
            transport.send(&rwvd_mid).unwrap();
            let mut empty_dl_ch = transport
                .respond(|srv, raw, send| -> Result<_, WorkChannelError> {
                    let verified = srv.receive(&tok1, generation, raw)?;
                    let (_, ch, reply) = verified.file([0x66; 16], empty_file, false)?;
                    if !send(&reply) {
                        return Err(WorkChannelError::Unavailable);
                    }
                    Ok(ch)
                })
                .expect("kind 7 empty download bind");
            // H4: client immediately sends RWFT Finish for 0-byte download!
            let finish_raw = transport.receive().expect("empty download finish");
            assert_eq!(&finish_raw[..4], b"RWFT");
            assert!(empty_dl_ch.open(&finish_raw).is_ok());

            // 5. Client triggers RequestKeyframe -> stops Input (RWST) + sends RWBN kind 5 rev 2!
            let stop_raw = transport.receive().expect("rwst input");
            assert_eq!(&stop_raw[..4], b"RWST");
            let raw = transport.receive().expect("rwbn video keyframe");
            assert_eq!(&raw[..4], b"RWBN");
            assert_eq!(raw[5], 5);
            let mut track2 = track;
            track2.incarnation = incarnation + 1;
            let streams2 = transport
                .respond(|srv, raw, send| -> Result<_, WorkChannelError> {
                    let verified = srv.receive(&tok1, generation, raw)?;
                    let (streams, reply) = verified.video([0x55; 16], &[track2], &[], None)?;
                    if !send(&reply) {
                        return Err(WorkChannelError::Unavailable);
                    }
                    Ok(streams)
                })
                .expect("video keyframe rebind");
            let key2: [u8; 16] = *streams2[0].key;
            let rwvd2 =
                build_encrypted_rwvd_idr(generation, window_id, incarnation + 1, &key2, 1, 3);
            transport.send(&rwvd2).unwrap();

            // Installing the new video lease retires Playback and Clipboard routes cleanly (2 RWSTs).
            let rwst_a = transport.receive().expect("rwst retired route 1");
            assert_eq!(&rwst_a[..4], b"RWST");
            let rwst_b = transport.receive().expect("rwst retired route 2");
            assert_eq!(&rwst_b[..4], b"RWST");

            // 6. Client starts RWBN kind 11 upload; server accepts and receives first RWFT chunk,
            // then drops connection so transfer becomes Resumable.
            let raw = transport.receive().expect("rwbn kind 11 upload");
            assert_eq!(&raw[..4], b"RWBN");
            assert_eq!(raw[5], 11);
            let mut ul_ch = transport
                .respond(|srv, raw, send| -> Result<_, WorkChannelError> {
                    let verified = srv.receive(&tok1, generation, raw)?;
                    let (_, ch, reply) =
                        verified.direct_file([0x77; 16], upload_file, policy_rev)?;
                    if !send(&reply) {
                        return Err(WorkChannelError::Unavailable);
                    }
                    Ok(ch)
                })
                .expect("kind 11 upload bind");
            let data_raw = transport.receive().expect("upload chunk 1");
            assert_eq!(&data_raw[..4], b"RWFT");
            assert!(ul_ch.open(&data_raw).is_ok());
            // Drop socket abruptly to trigger connection loss.
            transport.close();
        });

        let srv2_tok = tok2.clone();
        let fixture2 = LoopbackFixture::spawn_scripted(&tok2, generation, move |mut transport| {
            // Client must renegotiate video AND can resume transfer with RWBN kind 8.
            let raw = transport.receive().expect("rwbn video after reconnect");
            assert_eq!(&raw[..4], b"RWBN");
            assert_eq!(raw[5], 5);
            let streams = transport
                .respond(|srv, raw, send| -> Result<_, WorkChannelError> {
                    let verified = srv.receive(&srv2_tok, generation, raw)?;
                    let (streams, reply) = verified.video([0x88; 16], &[track], &[], None)?;
                    if !send(&reply) {
                        return Err(WorkChannelError::Unavailable);
                    }
                    Ok(streams)
                })
                .expect("video bind after reconnect");
            let key3: [u8; 16] = *streams[0].key;
            let rwvd = build_encrypted_rwvd_idr(generation, window_id, incarnation, &key3, 1, 1);
            transport.send(&rwvd).unwrap();

            // Client resumes the upload transfer via RWBN kind 8.
            let raw = transport.receive().expect("rwbn kind 8 resume");
            assert_eq!(&raw[..4], b"RWBN");
            assert_eq!(raw[5], 8);
            let _ = transport
                .respond(|srv, raw, send| -> Result<_, WorkChannelError> {
                    let verified = srv.receive(&srv2_tok, generation, raw)?;
                    let (_, ch, reply) = verified.file([0x99; 16], upload_file, true)?;
                    if !send(&reply) {
                        return Err(WorkChannelError::Unavailable);
                    }
                    Ok(ch)
                })
                .expect("kind 8 resume bind");
            // Receive resumed chunk, then wait for client revocation close.
            let _ = transport.receive();
            let _ = transport.receive();
        });

        let opened =
            open_session(fixture1.open_params(token, generation, Role::Control, false)).unwrap();

        let caps = WorkstationCapabilities {
            files_download: true,
            wheel_input: true,
            ..Default::default()
        };
        set_capabilities(opened.handle, caps, false).unwrap();

        // 1. A presentation switch must identify its own answer, even with kind 5.
        let switch = r#"{"op":"begin_video","workspace":false,"presentation_request":42}"#;
        control_channel(opened.handle, switch).expect("begin video");
        let busy = control_channel(opened.handle, switch).unwrap_err();
        assert_eq!(busy, "negotiation_pending");
        let bound = poll_until(opened.handle, "video_bound");
        assert_eq!(bound.service.as_deref(), Some("video"));
        assert_eq!(json!(bound)["presentation_request"], 42);

        // Receive first RWVD IDR frame.
        poll_until(opened.handle, "video");
        let meta = peek_video_frame(opened.handle)
            .unwrap()
            .expect("queued idr");
        assert_eq!(meta.window, window_id);
        assert_eq!(meta.incarnation, incarnation);
        assert!(meta.idr);
        let mut frame_buf = vec![0u8; meta.length];
        let drained = drain_video_frame(opened.handle, &mut frame_buf)
            .unwrap()
            .expect("drained idr");
        assert_eq!(drained.revision, meta.revision);

        // B1: BeginInput MUST be refused until renderer confirms frame presentation, and a key waits
        // for it: the PC gets this one below, after the input.
        let begin_input_cmd = serde_json::json!({
            "op": "begin_input",
            "window": window_id,
            "incarnation": incarnation
        })
        .to_string();
        assert!(control_channel(opened.handle, &begin_input_cmd).is_err());
        assert!(send_key(opened.handle, 0x04, true).unwrap());

        // Confirm rendered presentation receipt -> BeginInput succeeds!
        let confirm_cmd = serde_json::json!({
            "op": "confirm_video_presented",
            "window": window_id,
            "incarnation": incarnation,
            "revision": drained.revision
        })
        .to_string();
        let snap = control_channel(opened.handle, &confirm_cmd).expect("confirm presentation");
        assert!(snap.video_live);
        assert!(snap.surfaces[0].presented);

        control_channel(opened.handle, &begin_input_cmd).expect("begin input after render");
        let bound_in = poll_until(opened.handle, "bound");
        assert_eq!(bound_in.service.as_deref(), Some("input"));

        // A still desktop may never send another frame. Binding again must use the one on screen.
        release_input(opened.handle).unwrap();
        let released = surface_snapshot(opened.handle).unwrap();
        assert!(!released.input_live);
        assert!(released.video_live);
        assert!(peek_video_frame(opened.handle).unwrap().is_none());
        control_channel(opened.handle, &begin_input_cmd).expect("resume input on the same frame");
        assert_eq!(
            poll_until(opened.handle, "bound").service.as_deref(),
            Some("input")
        );
        assert!(send_key(opened.handle, 0x05, true).unwrap());

        // 3. Negotiate playback audio + clipboard with file read/write.
        control_channel(
            opened.handle,
            r#"{"op":"begin_audio","direction":"playback"}"#,
        )
        .unwrap();
        assert_eq!(
            poll_until(opened.handle, "bound").service.as_deref(),
            Some("playback")
        );

        control_channel(
            opened.handle,
            r#"{"op":"begin_clipboard","read":true,"write":true,"files_read":true,"files_write":true}"#,
        )
        .unwrap();
        assert_eq!(
            poll_until(opened.handle, "bound").service.as_deref(),
            Some("clipboard")
        );

        // Drain multiplexed playback audio + clipboard file offer.
        let mut got_audio = false;
        let mut got_offer = None;
        let deadline = Instant::now() + Duration::from_secs(5);
        while Instant::now() < deadline && (!got_audio || got_offer.is_none()) {
            let _ = poll_session(opened.handle).unwrap();
            let mut pcm = [0i16; 480];
            if drain_audio_block(opened.handle, &mut pcm).unwrap() == 480 {
                assert_eq!(pcm[0], 42);
                got_audio = true;
            }
            if got_offer.is_none() {
                got_offer = poll_clipboard_file_offer(opened.handle).unwrap();
            }
            std::thread::sleep(Duration::from_millis(1));
        }
        assert!(got_audio, "playback audio block must arrive");
        let offer = got_offer.expect("clipboard file offer must be preserved (H3)");
        assert_eq!(offer.entries.len(), 1);
        assert_eq!(offer.entries[0].share, share_id);
        assert_eq!(offer.entries[0].source, source_id);
        assert_eq!(offer.entries[0].name, "empty.txt");

        // 4. Start RWBN kind 7 empty clipboard download while RWVD arrives concurrently (H2 + H3 + H4)!
        let tmp = temp_test_dir("nightjar-android-loopback");
        let empty_stage = tmp.join("empty.part");
        std::fs::File::create(&empty_stage).unwrap();
        let ul_stage = tmp.join("upload.bin");
        std::fs::write(&ul_stage, upload_bytes).unwrap();

        let dl_id = (1u64 << 63) + 1;
        begin_clipboard_file(
            opened.handle,
            dl_id,
            "download",
            share_id,
            source_id,
            version_id,
            source_id,
            0,
            empty_sha_hex,
            empty_stage.to_str().unwrap(),
            "empty.txt",
        )
        .expect("begin kind 7 empty download");

        // Interleaved RWVD arrives BEFORE RWBN kind 7 reply: must NOT abort pending file!
        let mut saw_video = false;
        let mut saw_file_active = false;
        let deadline = Instant::now() + Duration::from_secs(5);
        while Instant::now() < deadline && (!saw_video || !saw_file_active) {
            let p = poll_session(opened.handle).unwrap();
            if p.event == "video" {
                saw_video = true;
            }
            while let Some(ev) = poll_file_event(opened.handle).unwrap() {
                assert_ne!(
                    ev.state, "failed",
                    "RWVD must never abort pending file transfer"
                );
                if ev.id == dl_id && ev.state == "active" {
                    saw_file_active = true;
                }
            }
            std::thread::sleep(Duration::from_millis(1));
        }
        assert!(saw_video, "interleaved RWVD must still be delivered");
        assert!(
            saw_file_active,
            "kind 7 empty download must accept and send Finish"
        );

        // Mark empty download done locally so we can exercise RequestKeyframe + direct upload.
        SESSIONS
            .with(opened.handle, |state| {
                if let Some(entry) = state.file_transfers.get_mut(&dl_id) {
                    assert_eq!(entry.phase, ManagedFilePhase::AwaitingCommit);
                    entry.phase = ManagedFilePhase::Done;
                    entry.transfer = None;
                }
            })
            .unwrap();

        // 5. Real RequestKeyframe stops input and sends RWBN kind 5 rev 2 over wire!
        control_channel(opened.handle, r#"{"op":"request_keyframe"}"#).unwrap();
        poll_until(opened.handle, "video_bound");
        poll_until(opened.handle, "video");
        let kf_meta = peek_video_frame(opened.handle)
            .unwrap()
            .expect("keyframe idr");
        assert_eq!(kf_meta.incarnation, incarnation + 1);
        let mut kf_buf = vec![0u8; kf_meta.length];
        drain_video_frame(opened.handle, &mut kf_buf).unwrap();

        // 6. Direct RWBN kind 11 upload -> server disconnects -> transfer becomes Resumable.
        let ul_id = (1u64 << 63) + 2;
        begin_direct_file(
            opened.handle,
            ul_id,
            "upload",
            share_id,
            source_id + 1,
            version_id,
            source_id + 2,
            upload_bytes.len() as u64,
            upload_sha_hex,
            policy_rev,
            ul_stage.to_str().unwrap(),
            "upload.bin",
        )
        .expect("begin direct upload");

        // Wait for connection_lost after upload chunk 1.
        poll_until(opened.handle, "connection_lost");
        let mut saw_resumable = false;
        while let Some(ev) = poll_file_event(opened.handle).unwrap() {
            if ev.id == ul_id && ev.state == "resumable" {
                saw_resumable = true;
            }
        }
        assert!(
            saw_resumable,
            "upload must transition to resumable on disconnect"
        );

        // 7. Reconnect on conn 2: B4 guarantees ZERO stale surfaces or presented frames!
        reconnect_session(
            opened.handle,
            fixture2.port,
            &tok2,
            generation,
            "control",
            "1",
        )
        .expect("reconnect session");
        let after_reconnect = surface_snapshot(opened.handle).unwrap();
        assert!(!after_reconnect.video_live);
        assert!(
            after_reconnect.surfaces.is_empty(),
            "reconnect must never replay stale snapshot or presentation"
        );
        assert_eq!(
            after_reconnect.active_transfers, 1,
            "only the eligible resumable transfer should survive reconnect"
        );

        // Renegotiate video cleanly after reconnect.
        begin_video(opened.handle, false).expect("begin video after reconnect");
        poll_until(opened.handle, "video_bound");
        poll_until(opened.handle, "video");

        // Resume upload via RWBN kind 8; must stay negotiating until host replies.
        begin_resume_file(opened.handle, ul_id).expect("begin resume");
        let mut saw_negotiating = false;
        let mut saw_resumed_active = false;
        let deadline = Instant::now() + Duration::from_secs(5);
        while Instant::now() < deadline && !saw_resumed_active {
            let _ = poll_session(opened.handle).unwrap();
            while let Some(ev) = poll_file_event(opened.handle).unwrap() {
                if ev.id == ul_id && ev.state == "negotiating" {
                    saw_negotiating = true;
                }
                if ev.id == ul_id && ev.state == "active" {
                    saw_resumed_active = true;
                }
            }
            std::thread::sleep(Duration::from_millis(1));
        }
        assert!(saw_negotiating);
        assert!(saw_resumed_active);

        // 8. Revocation tears down everything cleanly.
        let report = close_session(opened.handle, CloseReason::Revoked).unwrap();
        assert!(report.closed);
        assert!(surface_snapshot(opened.handle).is_err());

        fixture1.stop();
        fixture2.stop();
        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[test]
    fn cancel_active_transfer_retires_host_transport_while_resumable_stays_connected() {
        let token = "android_work_cancel_active";
        let fixture = LoopbackFixture::start(token, 46);
        let opened = open_session(fixture.open_params(token, 46, Role::Control, false)).unwrap();
        let file = WorkFile {
            direction: FileDirection::Download,
            share: 10,
            source: 20,
            version: 1,
            destination: 20,
            size: 100,
            sha256: [0x11; 32],
        };

        // Cancelling a non-active (Resumable) transfer keeps live channels intact.
        SESSIONS
            .with(opened.handle, |state| {
                state.file_transfers.insert(
                    1,
                    ManagedFile {
                        id: 1,
                        name: "paused.bin".to_owned(),
                        direction: FileDirection::Download,
                        file,
                        transfer: None,
                        stream: None,
                        committed_file: None,
                        phase: ManagedFilePhase::Resumable,
                        bytes_done: 50,
                    },
                );
            })
            .unwrap();
        let snap = cancel_file(opened.handle, 1).unwrap();
        assert!(snap.channels_live);
        let ev = poll_file_event(opened.handle).unwrap().unwrap();
        assert_eq!(ev.id, 1);
        assert_eq!(ev.state, "cancelled");

        // Cancelling an active host transfer retires the TLS transport so host frees its slot.
        SESSIONS
            .with(opened.handle, |state| {
                state.file_transfers.insert(
                    2,
                    ManagedFile {
                        id: 2,
                        name: "inflight.bin".to_owned(),
                        direction: FileDirection::Download,
                        file,
                        transfer: None,
                        stream: None,
                        committed_file: None,
                        phase: ManagedFilePhase::Downloading,
                        bytes_done: 50,
                    },
                );
            })
            .unwrap();
        let snap = cancel_file(opened.handle, 2).unwrap();
        assert!(
            !snap.channels_live,
            "cancelling an active host transfer must retire the live transport"
        );
        let ev = poll_file_event(opened.handle).unwrap().unwrap();
        assert_eq!(ev.id, 2);
        assert_eq!(ev.state, "cancelled");

        close_session(opened.handle, CloseReason::Disconnect).unwrap();
        fixture.stop();
    }

    #[test]
    fn mismatched_video_reply_kind_does_not_consume_pending_negotiation() {
        let token = "android_work_video_kind_guard";
        let fixture = LoopbackFixture::start(token, 51);
        let opened = open_session(fixture.open_params(token, 51, Role::Control, true)).unwrap();

        // Workspace negotiation expects RWBN kind 6: a kind 5 reply MUST NOT consume it.
        begin_video(opened.handle, true).expect("begin workspace video");
        let kind_5_reply = [b'R', b'W', b'B', b'N', 1, 5, 0, 0];
        let (event, service, still_pending) = SESSIONS
            .with(opened.handle, |state| {
                assert_eq!(
                    state.pending_video_reply.as_ref().map(|p| p.expected_kind),
                    Some(6)
                );
                let (ev, svc) = finish_pending_video_reply(state, &kind_5_reply);
                (ev, svc, state.pending_video_reply.is_some())
            })
            .unwrap();
        assert_eq!(event, "other");
        assert!(service.is_none());
        assert!(
            still_pending,
            "mismatched kind-5 reply must not consume pending kind-6 video negotiation"
        );

        // Verify the reverse on a fresh session: kind 6 must not consume pending kind 5.
        close_session(opened.handle, CloseReason::Disconnect).unwrap();
        fixture.stop();

        let token2 = "android_work_video_kind_guard_2";
        let fixture2 = LoopbackFixture::start(token2, 51);
        let opened2 = open_session(fixture2.open_params(token2, 51, Role::Control, true)).unwrap();
        begin_video(opened2.handle, false).expect("begin standard video");
        let kind_6_reply = [b'R', b'W', b'B', b'N', 1, 6, 0, 0];
        let (event, service, still_pending) = SESSIONS
            .with(opened2.handle, |state| {
                assert_eq!(
                    state.pending_video_reply.as_ref().map(|p| p.expected_kind),
                    Some(5)
                );
                let (ev, svc) = finish_pending_video_reply(state, &kind_6_reply);
                (ev, svc, state.pending_video_reply.is_some())
            })
            .unwrap();
        assert_eq!(event, "other");
        assert!(service.is_none());
        assert!(
            still_pending,
            "mismatched kind-6 reply must not consume pending kind-5 video negotiation"
        );

        close_session(opened2.handle, CloseReason::Disconnect).unwrap();
        fixture2.stop();
    }

    /// Most pictures need more than one packet. The decoder has to get exactly what the PC's
    /// encoder wrote: a byte more in the middle of a slice damages the picture and all after it.
    #[test]
    fn a_picture_of_many_packets_reaches_the_decoder_unchanged() {
        // One unit behind its start code. Its data never looks like another start code.
        let unit = |header: &[u8], len: usize| {
            let mut unit = [&[0, 0, 0, 1], header].concat();
            unit.extend((unit.len()..len).map(|i| (i * 7 % 251 + 1) as u8));
            unit
        };
        // The second slice's start code lies across the seam: the third packet begins with 0 0 1.
        let seam = 1368 + 1376;
        let two = |header: &[u8]| [unit(header, seam - 1), unit(header, 2500)].concat();
        let h264 = [
            [unit(&[0x67], 9), unit(&[0x68], 8), unit(&[0x65], 9000)].concat(),
            two(&[0x41]),
            unit(&[0x41], 40),
        ];
        let hevc = [
            [
                unit(&[0x40, 1], 12),
                unit(&[0x42, 1], 20),
                unit(&[0x44, 1], 9),
                unit(&[0x26, 1], 9000),
            ]
            .concat(),
            two(&[0x02, 1]),
            unit(&[0x02, 1], 40),
        ];
        // AV1 has no start codes. Here one packet begins with those bytes by chance.
        let av1 = [
            unit(&[0x0a], 9000)[4..].to_vec(),
            two(&[0x32])[4..].to_vec(),
            unit(&[0x32], 40)[4..].to_vec(),
        ];
        pictures_reach_the_decoder("android_work_video_large_h264", 57, 0x0001, h264);
        pictures_reach_the_decoder("android_work_video_large_hevc", 58, 0x0100, hevc);
        pictures_reach_the_decoder("android_work_video_large_av1", 59, 0x1000, av1);
    }

    /// The first picture is a keyframe.
    fn pictures_reach_the_decoder(
        token: &str,
        generation: u64,
        format: u32,
        pictures: [Vec<u8>; 3],
    ) {
        let window = ((1u64 << 63) + 17, (1u64 << 63) + 6);
        let track = nightjar_core::work_video::Track {
            format,
            ..default_test_track(window.0, window.1)
        };
        let (tok, sent) = (token.to_owned(), pictures.clone());
        let fixture = LoopbackFixture::spawn_scripted(token, generation, move |mut transport| {
            let raw = transport.receive().expect("rwbn video");
            assert_eq!((&raw[..4], raw[5]), (&b"RWBN"[..], 5));
            let streams = transport
                .respond(|srv, raw, send| -> Result<_, WorkChannelError> {
                    let verified = srv.receive(&tok, generation, raw)?;
                    let (streams, reply) = verified.video([0x63; 16], &[track], &[], None)?;
                    if !send(&reply) {
                        return Err(WorkChannelError::Unavailable);
                    }
                    Ok(streams)
                })
                .expect("video bind");
            let mut seq = 1;
            for (number, bytes) in (1..).zip(&sent) {
                let picture = (if number == 1 { 2 } else { 1 }, &bytes[..]);
                let key = &*streams[0].key;
                let records = build_encrypted_rwvds(generation, window, key, number, seq, picture);
                for record in &records {
                    transport.send(record).unwrap();
                }
                seq += records.len() as u16;
            }
            while transport.receive().is_ok() {}
        });
        let opened =
            open_session(fixture.open_params(token, generation, Role::Control, false)).unwrap();
        begin_video(opened.handle, false).expect("begin video");
        poll_until(opened.handle, "video_bound");

        for (number, bytes) in (1..).zip(&pictures) {
            let deadline = Instant::now() + Duration::from_secs(5);
            let meta = loop {
                if let Some(meta) = peek_video_frame(opened.handle).unwrap() {
                    break meta;
                }
                assert!(Instant::now() < deadline, "{token}: {number} is missing");
                assert!(!poll_session(opened.handle).unwrap().request_keyframe);
            };
            assert_eq!((meta.frame_number, meta.idr), (number, number == 1));
            let mut got = vec![0; meta.length];
            drain_video_frame(opened.handle, &mut got).unwrap();
            // Zeros can fill up the last packet. A decoder skips them.
            assert!(got.len() >= bytes.len(), "{token}: {number} is short");
            let (picture, filling) = got.split_at(bytes.len());
            assert!(picture == bytes, "{token}: {number} changed");
            assert!(filling.iter().all(|&byte| byte == 0));
        }
        close_session(opened.handle, CloseReason::Disconnect).unwrap();
        fixture.stop();
    }

    /// Java drains nothing while it reads a round of events or opens a codec. The pictures of
    /// that time wait; a queue that overflows all the same restarts the video once, not twice.
    #[test]
    fn a_burst_of_pictures_waits_and_an_overflow_restarts_the_video_once() {
        let token = "android_work_video_burst";
        let generation = 53u64;
        let window_id = (1u64 << 63) + 13;
        let incarnation = (1u64 << 63) + 4;
        let tok = token.to_owned();
        let track = default_test_track(window_id, incarnation);
        let round = 33u32;
        let overflow = MAX_VIDEO_QUEUE_FRAMES as u32 + 8;
        let delta = move |key: &[u8; 16], number: u32| {
            build_encrypted_rwvd(
                generation,
                window_id,
                incarnation,
                key,
                number,
                number as u16,
                (1, &[0, 0, 0, 1, 0x41, 0x9a, 0x24, 0x6c, 0x41]),
            )
        };

        let (drained_tx, drained_rx) = mpsc::channel::<()>();
        let fixture = LoopbackFixture::spawn_scripted(token, generation, move |mut transport| {
            let bind = |transport: &mut ServerTransport, nonce: u8, track| {
                let raw = transport.receive().expect("rwbn video");
                assert_eq!((&raw[..4], raw[5]), (&b"RWBN"[..], 5));
                let streams = transport
                    .respond(|srv, raw, send| -> Result<_, WorkChannelError> {
                        let verified = srv.receive(&tok, generation, raw)?;
                        let (streams, reply) = verified.video([nonce; 16], &[track], &[], None)?;
                        if !send(&reply) {
                            return Err(WorkChannelError::Unavailable);
                        }
                        Ok(streams)
                    })
                    .expect("video bind");
                *streams[0].key
            };
            let idr = |incarnation, key: &[u8; 16]| {
                build_encrypted_rwvd_idr(generation, window_id, incarnation, key, 1, 1)
            };
            let key = bind(&mut transport, 0x61, track);
            transport.send(&idr(incarnation, &key)).unwrap();
            for number in 2..=round {
                transport.send(&delta(&key, number)).unwrap();
            }
            drained_rx.recv().unwrap();
            // The pictures after the refused one are on their way before the client can ask.
            for number in round + 1..=round + overflow {
                transport.send(&delta(&key, number)).unwrap();
            }
            let mut next = track;
            next.incarnation += 1;
            let key = bind(&mut transport, 0x62, next);
            transport.send(&idr(next.incarnation, &key)).unwrap();
            while let Ok(raw) = transport.receive() {
                assert_ne!((&raw[..4], raw[5]), (&b"RWBN"[..], 5), "a second restart");
            }
        });

        let opened =
            open_session(fixture.open_params(token, generation, Role::Control, false)).unwrap();
        begin_video(opened.handle, false).expect("begin video");
        poll_until(opened.handle, "video_bound");

        let queued = || {
            SESSIONS
                .with(opened.handle, |state| state.video_frames.len())
                .unwrap()
        };
        let deadline = Instant::now() + Duration::from_secs(10);
        while queued() < round as usize {
            assert!(Instant::now() < deadline, "only {} queued", queued());
            let poll = poll_session(opened.handle).unwrap();
            assert!(!poll.request_keyframe && !poll.negotiation_pending);
        }
        for number in 1..=round {
            let meta = peek_video_frame(opened.handle).unwrap().expect("queued");
            assert_eq!((meta.frame_number, meta.idr), (number, number == 1));
            drain_video_frame(opened.handle, &mut vec![0; meta.length]).unwrap();
        }
        drained_tx.send(()).unwrap();

        // As WorkSessionController does: every request a poll reports goes back as an operation.
        let bound = loop {
            assert!(Instant::now() < deadline, "the video never restarted");
            let poll = poll_session(opened.handle).unwrap();
            if poll.event == "video_bound" {
                break poll;
            }
            if poll.request_keyframe {
                control_channel(opened.handle, r#"{"op":"request_keyframe"}"#).unwrap();
            }
        };
        assert!(!bound.request_keyframe, "the new video starts with one");
        poll_until(opened.handle, "video");
        let meta = peek_video_frame(opened.handle).unwrap().expect("fresh idr");
        assert_eq!((meta.incarnation, meta.idr), (incarnation + 1, true));
        assert!(!poll_session(opened.handle).unwrap().negotiation_pending);

        close_session(opened.handle, CloseReason::Disconnect).unwrap();
        fixture.stop();
    }

    /// Two programs change all the time. Android has one decoder, which would restart with every
    /// picture of the other one. The player goes to the next window twice, and then the one in
    /// front ends.
    #[test]
    fn only_the_window_in_front_reaches_the_decoder() {
        let token = "android_work_video_front";
        let generation = 56u64;
        let (first, second) = ((1u64 << 63) + 16, (1u64 << 63) + 17);
        let incarnation = (1u64 << 63) + 8;
        let tok = token.to_owned();
        let layouts = [
            vec![first, second],
            vec![first, second],
            vec![first, second],
            vec![first],
        ];
        let rounds = layouts.len() as u8;

        let fixture = LoopbackFixture::spawn_scripted(token, generation, move |mut transport| {
            for (round, windows) in layouts.into_iter().enumerate() {
                let raw = transport.receive().expect("rwbn video");
                assert_eq!((&raw[..4], raw[5]), (&b"RWBN"[..], 5));
                let tracks: Vec<_> = windows
                    .iter()
                    .map(|window| default_test_track(*window, incarnation + round as u64))
                    .collect();
                let streams = transport
                    .respond(|srv, raw, send| -> Result<_, WorkChannelError> {
                        let verified = srv.receive(&tok, generation, raw)?;
                        let nonce = [0x91 + round as u8; 16];
                        let (streams, reply) = verified.video(nonce, &tracks, &[], None)?;
                        if !send(&reply) {
                            return Err(WorkChannelError::Unavailable);
                        }
                        Ok(streams)
                    })
                    .expect("video bind");
                for number in 1..=20u32 {
                    for (track, stream) in tracks.iter().zip(&streams) {
                        let (window, incarnation) = (track.window, track.incarnation);
                        let (key, sequence) = (&*stream.key, number as u16);
                        let picture = if number == 1 {
                            build_encrypted_rwvd_idr(
                                generation,
                                window,
                                incarnation,
                                key,
                                number,
                                sequence,
                            )
                        } else {
                            build_encrypted_rwvd(
                                generation,
                                window,
                                incarnation,
                                key,
                                number,
                                sequence,
                                (1, &[0, 0, 0, 1, 0x41, 0x9a, 0x24, 0x6c, 0x41]),
                            )
                        };
                        transport.send(&picture).unwrap();
                    }
                }
                if round == 2 {
                    // The window in front ends.
                    let (track, key) = (&tracks[1], &*streams[1].key);
                    let mut end = b"RWVD\x01\0\0\0".to_vec();
                    end.extend_from_slice(&generation.to_le_bytes());
                    end.extend_from_slice(&track.window.to_le_bytes());
                    end.extend_from_slice(&track.incarnation.to_le_bytes());
                    end.extend_from_slice(&nightjar_core::work_video::end_of_track(key, track));
                    transport.send(&end).unwrap();
                }
            }
            while let Ok(raw) = transport.receive() {
                assert_ne!(
                    (&raw[..4], raw[5]),
                    (&b"RWBN"[..], 5),
                    "a layout for nothing"
                );
            }
        });

        let opened =
            open_session(fixture.open_params(token, generation, Role::Control, false)).unwrap();
        let capabilities = WorkstationCapabilities {
            window_end: true,
            ..Default::default()
        };
        set_capabilities(opened.handle, capabilities, false).unwrap();
        begin_video(opened.handle, false).expect("begin video");

        let deadline = Instant::now() + Duration::from_secs(20);
        for round in 0..rounds {
            // The last one, the next one, the last one again, the one left.
            let front = [second, first, second, first][usize::from(round)];
            for number in 1..=20 {
                let meta = loop {
                    assert!(Instant::now() < deadline, "round {round}: picture {number}");
                    let poll = poll_session(opened.handle).unwrap();
                    assert!(!poll.request_keyframe, "round {round}");
                    if poll.windows > 0 {
                        let shown = if front == first { 1 } else { 2 };
                        let windows = if round == 3 { 1 } else { 2 };
                        let position = (poll.window_shown, poll.windows);
                        assert!(number == 1 || position == (shown, windows), "round {round}");
                    }
                    if let Some(meta) = peek_video_frame(opened.handle).unwrap() {
                        break meta;
                    }
                    std::thread::sleep(Duration::from_millis(1));
                };
                assert_eq!(
                    (meta.window, meta.frame_number, meta.idr),
                    (front, number, number == 1),
                    "round {round}"
                );
                drain_video_frame(opened.handle, &mut vec![0; meta.length]).unwrap();
            }
            if round < 2 {
                control_channel(opened.handle, r#"{"op":"next_window"}"#).unwrap();
            }
        }
        close_session(opened.handle, CloseReason::Disconnect).unwrap();
        fixture.stop();
    }

    /// The host stops the window twice. Each time the client asks for a new layout, the
    /// second time only after a wait, and it reports the window once.
    #[test]
    fn a_window_the_host_stops_comes_back_and_is_reported_if_it_keeps_failing() {
        let token = "android_work_video_window_end";
        let generation = 54u64;
        let window_id = (1u64 << 63) + 14;
        let incarnation = (1u64 << 63) + 6;
        let tok = token.to_owned();
        let track = default_test_track(window_id, incarnation);

        let fixture = LoopbackFixture::spawn_scripted(token, generation, move |mut transport| {
            let mut asked = Vec::new();
            for round in 0..3u8 {
                let raw = transport.receive().expect("rwbn video");
                assert_eq!((&raw[..4], raw[5]), (&b"RWBN"[..], 5));
                assert_ne!(raw[6] & 2, 0, "the client asks for the end of a window");
                asked.push(Instant::now());
                let mut track = track;
                track.incarnation += u64::from(round);
                let streams = transport
                    .respond(|srv, raw, send| -> Result<_, WorkChannelError> {
                        let verified = srv.receive(&tok, generation, raw)?;
                        let (streams, reply) =
                            verified.video([0x71 + round; 16], &[track], &[], None)?;
                        if !send(&reply) {
                            return Err(WorkChannelError::Unavailable);
                        }
                        Ok(streams)
                    })
                    .expect("video bind");
                let key = &*streams[0].key;
                transport
                    .send(&build_encrypted_rwvd_idr(
                        generation,
                        window_id,
                        track.incarnation,
                        key,
                        1,
                        1,
                    ))
                    .unwrap();
                if round < 2 {
                    let mut end = b"RWVD\x01\0\0\0".to_vec();
                    end.extend_from_slice(&generation.to_le_bytes());
                    end.extend_from_slice(&window_id.to_le_bytes());
                    end.extend_from_slice(&track.incarnation.to_le_bytes());
                    end.extend_from_slice(&nightjar_core::work_video::end_of_track(key, &track));
                    transport.send(&end).unwrap();
                }
            }
            assert!(asked[2] - asked[1] >= Duration::from_millis(500));
            while transport.receive().is_ok() {}
        });

        let opened =
            open_session(fixture.open_params(token, generation, Role::Control, false)).unwrap();
        let capabilities = WorkstationCapabilities {
            window_end: true,
            ..Default::default()
        };
        set_capabilities(opened.handle, capabilities, false).unwrap();
        begin_video(opened.handle, false).expect("begin video");

        let deadline = Instant::now() + Duration::from_secs(10);
        let (mut layouts, mut reports) = (0, Vec::new());
        while layouts < 3 {
            assert!(Instant::now() < deadline, "only {layouts} layouts");
            let poll = poll_session(opened.handle).unwrap();
            layouts += u32::from(poll.event == "video_bound");
            if poll.window_failing {
                reports.push(layouts);
            }
            std::thread::sleep(Duration::from_millis(1));
        }
        assert_eq!(
            reports,
            [3],
            "once, when it came back after a second failure"
        );
        let shown = SESSIONS
            .with(opened.handle, |state| {
                let controller = lock(&state.controller);
                controller.snapshot().unwrap().surfaces[0].key
            })
            .unwrap();
        assert_eq!(
            shown,
            SurfaceKey::new(WindowId::new(window_id), Incarnation::new(incarnation + 2))
        );

        close_session(opened.handle, CloseReason::Disconnect).unwrap();
        fixture.stop();
    }

    /// The only window closes, and the next one opens after two refused requests.
    #[test]
    fn work_without_a_window_keeps_its_connection_and_shows_the_next_one() {
        let token = "android_work_video_no_window";
        let generation = 55u64;
        let window_id = (1u64 << 63) + 15;
        let incarnation = (1u64 << 63) + 7;
        let tok = token.to_owned();
        let track = default_test_track(window_id, incarnation);

        let fixture = LoopbackFixture::spawn_scripted(token, generation, move |mut transport| {
            let mut asked = Vec::new();
            for round in 0..4u8 {
                let raw = transport.receive().expect("rwbn video");
                assert_eq!((&raw[..4], raw[5]), (&b"RWBN"[..], 5));
                asked.push(Instant::now());
                if matches!(round, 1 | 2) {
                    let refused =
                        transport.respond(|srv, raw, _| -> Result<(), WorkChannelError> {
                            srv.receive(&tok, generation, raw)?;
                            Err(WorkChannelError::Denied)
                        });
                    assert!(refused.is_err());
                    continue;
                }
                let mut track = track;
                track.incarnation += u64::from(round);
                let streams = transport
                    .respond(|srv, raw, send| -> Result<_, WorkChannelError> {
                        let verified = srv.receive(&tok, generation, raw)?;
                        let (streams, reply) =
                            verified.video([0x81 + round; 16], &[track], &[], None)?;
                        if !send(&reply) {
                            return Err(WorkChannelError::Unavailable);
                        }
                        Ok(streams)
                    })
                    .expect("video bind");
                let key = &*streams[0].key;
                transport
                    .send(&build_encrypted_rwvd_idr(
                        generation,
                        window_id,
                        track.incarnation,
                        key,
                        1,
                        1,
                    ))
                    .unwrap();
                if round == 0 {
                    let mut end = b"RWVD\x01\0\0\0".to_vec();
                    end.extend_from_slice(&generation.to_le_bytes());
                    end.extend_from_slice(&window_id.to_le_bytes());
                    end.extend_from_slice(&track.incarnation.to_le_bytes());
                    end.extend_from_slice(&nightjar_core::work_video::end_of_track(key, &track));
                    transport.send(&end).unwrap();
                }
            }
            assert!(asked[2] - asked[1] >= Duration::from_millis(900));
            assert!(asked[3] - asked[2] >= Duration::from_millis(900));
            while transport.receive().is_ok() {}
        });

        let opened =
            open_session(fixture.open_params(token, generation, Role::Control, false)).unwrap();
        let capabilities = WorkstationCapabilities {
            window_end: true,
            ..Default::default()
        };
        set_capabilities(opened.handle, capabilities, false).unwrap();
        begin_video(opened.handle, false).expect("begin video");

        let deadline = Instant::now() + Duration::from_secs(10);
        let (mut layouts, mut refusals) = (0, 0);
        while layouts < 2 {
            assert!(Instant::now() < deadline, "{layouts} layouts");
            let poll = poll_session(opened.handle).unwrap();
            assert_ne!(poll.event, "connection_lost");
            layouts += u32::from(poll.event == "video_bound");
            if poll.event == "video_waiting" {
                refusals += 1;
                assert_eq!(poll.service.as_deref(), Some("video"));
            }
            assert_eq!(poll.no_window, refusals > 0 && layouts < 2);
            assert_eq!(poll.no_picture, None, "no window is no fault");
            assert!(!poll.window_failing, "it was closed");
            std::thread::sleep(Duration::from_millis(1));
        }
        assert_eq!(refusals, 2);
        assert!(surface_snapshot(opened.handle).unwrap().video_live);

        close_session(opened.handle, CloseReason::Disconnect).unwrap();
        fixture.stop();
    }

    /// The PC always has its desktop, so a refusal isn't about windows.
    #[test]
    fn a_pc_that_refuses_its_desktop_is_named_until_it_agrees() {
        let token = "android_work_desktop_refused";
        let generation = 56u64;
        let track = default_test_track((1u64 << 63) + 16, (1u64 << 63) + 8);
        let tok = token.to_owned();
        let fixture = LoopbackFixture::spawn_scripted(token, generation, move |mut transport| {
            transport.receive().expect("first request");
            let refused = transport.respond(|srv, raw, _| -> Result<(), WorkChannelError> {
                srv.receive(&tok, generation, raw)?;
                Err(WorkChannelError::Denied)
            });
            assert!(refused.is_err());
            let mut agree = |id, track| {
                transport.receive().expect("another request");
                transport
                    .respond(|srv, raw, send| -> Result<_, WorkChannelError> {
                        let verified = srv.receive(&tok, generation, raw)?;
                        let (streams, reply) = verified.video([id; 16], &[track], &[], None)?;
                        if !send(&reply) {
                            return Err(WorkChannelError::Unavailable);
                        }
                        Ok(streams)
                    })
                    .expect("video bind")
            };
            agree(
                0x91,
                default_test_track(track.window, track.incarnation - 1),
            );
            let streams = agree(0x92, track);
            transport
                .send(&build_encrypted_rwvd_idr(
                    generation,
                    track.window,
                    track.incarnation,
                    &streams[0].key,
                    1,
                    1,
                ))
                .unwrap();
            while transport.receive().is_ok() {
                let _ = transport.respond(|srv, raw, _| -> Result<(), WorkChannelError> {
                    srv.receive(&tok, generation, raw)?;
                    Err(WorkChannelError::Denied)
                });
            }
        });

        let mut params = fixture.open_params(token, generation, Role::Control, false);
        params.scope = "desktop".to_owned();
        let handle = open_session(params).unwrap().handle;
        let switch = r#"{"op":"begin_video","workspace":false,"presentation_request":15}"#;
        control_channel(handle, switch).expect("begin video");
        let refused = poll_until(handle, "video_waiting");
        assert_eq!(json!(refused)["presentation_request"], 15);
        assert_eq!(refused.no_picture, Some(NoPicture::Refused));
        let json = serde_json::to_value(&refused).unwrap();
        assert_eq!(json["no_picture"], "refused", "the name Java reads");
        let told = json!([{
            "warning": true,
            "line": "Work: the PC refused to show it (request 1, Denied)",
        }]);
        assert_eq!(json["log"], told, "for the report a person can share");

        let agreed = poll_until(handle, "video_bound");
        assert!(json!(agreed).get("presentation_request").is_none());
        assert_eq!(agreed.no_picture, None);
        let told = LogLine {
            warning: false,
            line: "Work: the PC agreed to show it".to_owned(),
        };
        assert_eq!(agreed.log, [told], "the refusal was told once");
        // The decoder failed before it showed a picture, and asks for another start.
        control_channel(handle, r#"{"op":"request_keyframe"}"#).unwrap();
        let again = poll_until(handle, "video_bound");
        assert_eq!(again.log, [], "one yes is enough for the report");
        let picture_due = || {
            SESSIONS
                .with(handle, |state| state.picture.is_due())
                .unwrap()
        };
        poll_until(handle, "video");
        assert!(picture_due(), "it arrived, but nothing shows it yet");
        let revision = peek_video_frame(handle).unwrap().unwrap().revision;
        let confirm = json!({
            "op": "confirm_video_presented",
            "window": track.window,
            "incarnation": track.incarnation,
            "revision": revision,
        });
        control_channel(handle, &confirm.to_string()).unwrap();
        assert!(!picture_due());

        // It refuses the next layout. The picture before goes on, or stands there without a word.
        control_channel(handle, r#"{"op":"request_keyframe"}"#).unwrap();
        let refused = poll_until(handle, "video_waiting");
        assert_eq!(refused.no_picture, None, "a picture showed just now");
        SESSIONS
            .with(handle, |state| {
                let long_ago = Instant::now().checked_sub(Duration::from_secs(6));
                state.picture.shown(long_ago.unwrap());
            })
            .unwrap();
        let old = poll_session(handle).unwrap();
        assert_eq!(old.no_picture, Some(NoPicture::Refused));

        close_session(handle, CloseReason::Disconnect).unwrap();
        fixture.stop();
    }

    #[test]
    fn standard_video_fallback_never_reports_workspace_or_full_desktop() {
        let token = "android_work_video_fallback";
        let generation = 52u64;
        let window_id = (1u64 << 63) + 12;
        let incarnation = (1u64 << 63) + 2;
        let tok = token.to_owned();
        let track = default_test_track(window_id, incarnation);

        let fixture = LoopbackFixture::spawn_scripted(token, generation, move |mut transport| {
            // 1. Client asks for RWBN kind 6 workspace video; server refuses canonically via respond.
            let raw_ws = transport.receive().expect("rwbn kind 6");
            assert_eq!(&raw_ws[..4], b"RWBN");
            assert_eq!(raw_ws[5], 6);
            let refused = transport.respond(|srv, raw, _send| -> Result<(), WorkChannelError> {
                let _verified = srv.receive(&tok, generation, raw)?;
                Err(WorkChannelError::Denied)
            });
            assert!(refused.is_err());

            // 2. Client retries with RWBN kind 5 standard video; server accepts kind 5.
            let raw_std = transport.receive().expect("rwbn kind 5 fallback");
            assert_eq!(&raw_std[..4], b"RWBN");
            assert_eq!(raw_std[5], 5);
            let streams = transport
                .respond(|srv, raw, send| -> Result<_, WorkChannelError> {
                    let verified = srv.receive(&tok, generation, raw)?;
                    let (streams, reply) = verified.video([0x41; 16], &[track], &[], None)?;
                    if !send(&reply) {
                        return Err(WorkChannelError::Unavailable);
                    }
                    Ok(streams)
                })
                .expect("accept standard kind 5 fallback");
            // An IDR from the active lease can already be in flight when the
            // client requests a keyframe. The host ends the connection on refusal.
            let frame =
                build_encrypted_rwvd_idr(generation, window_id, incarnation, &streams[0].key, 1, 1);
            transport.send(&frame).unwrap();
            let renewal = transport.receive().expect("keyframe replacement");
            assert_eq!(renewal[5], 5);
            let refused = transport.respond(|srv, raw, _send| -> Result<(), WorkChannelError> {
                srv.receive(&tok, generation, raw)?;
                Err(WorkChannelError::Denied)
            });
            assert!(refused.is_err());
        });

        let opened =
            open_session(fixture.open_params(token, generation, Role::Control, true)).unwrap();

        begin_video(opened.handle, true).expect("begin workspace video");
        let deadline = Instant::now() + Duration::from_secs(5);
        let mut saw_retry = false;
        let mut bound = None;
        while Instant::now() < deadline && bound.is_none() {
            let p = poll_session(opened.handle).unwrap();
            if p.event == "video_retrying" {
                saw_retry = true;
                assert!(!p.video_workspace);
            } else if p.event == "video_bound" {
                bound = Some(p);
            }
            std::thread::sleep(Duration::from_millis(1));
        }
        assert!(
            saw_retry,
            "expected kind-6 refusal to retry kind-5 standard video"
        );
        let bound = bound.expect("expected kind-5 fallback to bind");
        assert_eq!(bound.service.as_deref(), Some("video"));
        assert!(
            !bound.video_workspace,
            "standard video fallback must never report workspace/Full Desktop"
        );
        let snap = surface_snapshot(opened.handle).unwrap();
        assert!(snap.video_live);
        assert!(!snap.video_workspace);

        let renewal = control_channel(opened.handle, r#"{"op":"request_keyframe"}"#).unwrap();
        assert!(renewal.video_live && renewal.pending_video);
        poll_until(opened.handle, "video");
        assert!(peek_video_frame(opened.handle).unwrap().unwrap().idr);
        let before = SESSIONS
            .with(opened.handle, WorkSessionState::surface_json)
            .unwrap();
        assert_eq!(surface_snapshot(opened.handle).unwrap().surfaces.len(), 1);
        // The window may still be there. A host before 8.1 closes the connection now.
        let refused = poll_until(opened.handle, "video_waiting");
        assert_eq!(refused.service.as_deref(), Some("video"));
        assert!(!refused.negotiation_pending);
        assert!(!refused.request_keyframe);
        assert!(!refused.video_workspace && !refused.no_window);
        assert_eq!(surface_snapshot(opened.handle).unwrap().surfaces.len(), 1);
        poll_until(opened.handle, "connection_lost");
        let snapshot = surface_snapshot(opened.handle).unwrap();
        assert!(!snapshot.video_live);
        assert!(snapshot.surfaces.is_empty());
        assert!(snapshot.focused.is_none());
        assert!(peek_video_frame(opened.handle).unwrap().is_none());
        let after = SESSIONS
            .with(opened.handle, WorkSessionState::surface_json)
            .unwrap();
        assert_ne!(before, after);
        assert_eq!(after.as_ref(), ok_json(Ok(snapshot)));
        assert_eq!(poll_session(opened.handle).unwrap().event, "none");

        close_session(opened.handle, CloseReason::Disconnect).unwrap();
        fixture.stop();
    }

    #[test]
    fn send_wheel_and_pen_require_explicit_focused_surface_identity() {
        let token = "android_work_wheel_pen_surface";
        let generation = 53u64;
        let window_id = (1u64 << 63) + 21;
        let incarnation = (1u64 << 63) + 9;
        let tok = token.to_owned();
        let track = default_test_track(window_id, incarnation);

        let fixture = LoopbackFixture::spawn_scripted(token, generation, move |mut transport| {
            let raw = transport.receive().expect("rwbn video");
            assert_eq!(raw[5], 5);
            let streams = transport
                .respond(|srv, raw, send| -> Result<_, WorkChannelError> {
                    let verified = srv.receive(&tok, generation, raw)?;
                    let (streams, reply) = verified.video([0x31; 16], &[track], &[], None)?;
                    if !send(&reply) {
                        return Err(WorkChannelError::Unavailable);
                    }
                    Ok(streams)
                })
                .expect("bind video");
            let key: [u8; 16] = *streams[0].key;
            let rwvd = build_encrypted_rwvd_idr(generation, window_id, incarnation, &key, 1, 1);
            transport.send(&rwvd).unwrap();

            let _raw = transport.receive().expect("rwbn input");
            let mut input_ch = transport
                .respond(|srv, raw, send| -> Result<_, WorkChannelError> {
                    let verified = srv.receive(&tok, generation, raw)?;
                    let (ch, reply) = verified.input([0x32; 16])?;
                    if !send(&reply) {
                        return Err(WorkChannelError::Unavailable);
                    }
                    Ok(ch)
                })
                .expect("bind input");
            let wheel_raw = transport.receive().expect("rwip wheel");
            assert!(input_ch.open(&wheel_raw).is_ok());
            let pen_raw = transport.receive().expect("rwip pen");
            assert!(input_ch.open(&pen_raw).is_ok());
            let _ = transport.receive();
        });

        let opened =
            open_session(fixture.open_params(token, generation, Role::Control, false)).unwrap();
        set_capabilities(
            opened.handle,
            WorkstationCapabilities {
                wheel_input: true,
                pen_input: true,
                ..Default::default()
            },
            true,
        )
        .unwrap();

        begin_video(opened.handle, false).unwrap();
        let deadline = Instant::now() + Duration::from_secs(5);
        while Instant::now() < deadline {
            if poll_session(opened.handle).unwrap().event == "video" {
                break;
            }
            std::thread::sleep(Duration::from_millis(1));
        }
        let meta = peek_video_frame(opened.handle).unwrap().expect("idr");
        let mut buf = vec![0u8; meta.length];
        let drained = drain_video_frame(opened.handle, &mut buf).unwrap().unwrap();
        control_channel(
            opened.handle,
            &serde_json::json!({
                "op": "confirm_video_presented",
                "window": window_id,
                "incarnation": incarnation,
                "revision": drained.revision
            })
            .to_string(),
        )
        .unwrap();
        control_channel(
            opened.handle,
            &serde_json::json!({
                "op": "begin_input",
                "window": window_id,
                "incarnation": incarnation
            })
            .to_string(),
        )
        .unwrap();
        let deadline = Instant::now() + Duration::from_secs(5);
        while Instant::now() < deadline {
            if poll_session(opened.handle).unwrap().event == "bound" {
                break;
            }
            std::thread::sleep(Duration::from_millis(1));
        }

        // Mismatched or zero surface identities must be rejected for both wheel and pen.
        let sample = PenSample {
            x: 100,
            y: 200,
            pressure: 512,
            tilt_x: 10,
            tilt_y: -10,
            buttons: 1,
            flags: 1,
        };
        assert!(send_wheel(opened.handle, 0, incarnation, 10, 20, 0, -120).is_err());
        assert!(send_wheel(opened.handle, window_id + 1, incarnation, 10, 20, 0, -120).is_err());
        assert!(send_wheel(opened.handle, window_id, incarnation + 1, 10, 20, 0, -120).is_err());
        assert!(send_pen(opened.handle, 0, incarnation, sample).is_err());
        assert!(send_pen(opened.handle, window_id + 1, incarnation, sample).is_err());
        assert!(send_pen(opened.handle, window_id, incarnation + 1, sample).is_err());

        // Exact focused 64-bit (window_id, incarnation) succeeds.
        assert!(send_wheel(opened.handle, window_id, incarnation, 10, 20, 0, -120).unwrap());
        assert!(send_pen(opened.handle, window_id, incarnation, sample).unwrap());

        close_session(opened.handle, CloseReason::Disconnect).unwrap();
        fixture.stop();
    }

    #[test]
    fn loopback_post_reconnect_resumable_download_commits_and_hands_off_verified_fd() {
        use nightjar_core::work_files::{MAX_CHUNK, Record as WireFileRecord};

        let generation = 56u64;
        let window_id = (1u64 << 63) + 15;
        let incarnation = (1u64 << 63) + 4;
        let share_id = (1u64 << 63) + 31;
        let source_id = (1u64 << 63) + 41;
        let version_id = (1u64 << 63) + 51;
        let policy_rev = (1u64 << 63) + 61;
        let dl_id = (1u64 << 63) + 71;
        let track = default_test_track(window_id, incarnation);

        let payload: Vec<u8> = (0..(MAX_CHUNK + 24))
            .map(|i| ((i * 13 + 7) % 251) as u8)
            .collect();
        let sha_hex = "ad7e874a288d1dbfdd530b3248aa0534861a98f1b787941b598bd2c2703dc0df";
        let sha = parse_sha256_hex(sha_hex).unwrap();
        let dl_file = WorkFile {
            direction: FileDirection::Download,
            share: share_id,
            source: source_id,
            version: version_id,
            destination: source_id,
            size: payload.len() as u64,
            sha256: sha,
        };

        let tok1 = "android_work_dl_resume_1".to_owned();
        let tok2 = "android_work_dl_resume_2".to_owned();
        let tok3 = "android_work_dl_resume_3".to_owned();

        let srv_payload = payload.clone();
        let srv1_tok = tok1.clone();
        let fixture1 = LoopbackFixture::spawn_scripted(&tok1, generation, move |mut t1| {
            // Video bind + first IDR so WorkSession::begin_file passes presented-owner check.
            let raw_v1 = t1.receive().expect("rwbn video 1");
            assert_eq!(raw_v1[5], 5);
            let streams1 = t1
                .respond(|srv, raw, send| -> Result<_, WorkChannelError> {
                    let verified = srv.receive(&srv1_tok, generation, raw)?;
                    let (streams, reply) = verified.video([0x60; 16], &[track], &[], None)?;
                    if !send(&reply) {
                        return Err(WorkChannelError::Unavailable);
                    }
                    Ok(streams)
                })
                .expect("bind video 1");
            let key1: [u8; 16] = *streams1[0].key;
            t1.send(&build_encrypted_rwvd_idr(
                generation,
                window_id,
                incarnation,
                &key1,
                1,
                1,
            ))
            .unwrap();

            let raw = t1.receive().expect("rwbn kind 11 download");
            assert_eq!(&raw[..4], b"RWBN");
            assert_eq!(raw[5], 11);
            let mut ch1 = t1
                .respond(|srv, raw, send| -> Result<_, WorkChannelError> {
                    let verified = srv.receive(&srv1_tok, generation, raw)?;
                    let (_, ch, reply) = verified.direct_file([0x61; 16], dl_file, policy_rev)?;
                    if !send(&reply) {
                        return Err(WorkChannelError::Unavailable);
                    }
                    Ok(ch)
                })
                .expect("accept direct download");
            // Send first chunk (MAX_CHUNK bytes), verify Ack, then drop socket before chunk 2.
            let chunk1 = ch1
                .seal(&WireFileRecord::data(0, &srv_payload[..MAX_CHUNK]).unwrap())
                .unwrap();
            t1.send(&chunk1).unwrap();
            let ack1 = t1.receive().expect("ack 1");
            assert!(matches!(
                ch1.open(&ack1).unwrap(),
                WireFileRecord::Ack { offset } if offset == MAX_CHUNK as u64
            ));
            t1.close();
        });

        let srv2_payload = payload.clone();
        let srv2_tok = tok2.clone();
        let fixture2 = LoopbackFixture::spawn_scripted(&tok2, generation, move |mut t2| {
            // Fresh video bind + first IDR after reconnect so resume passes presented-owner check.
            let raw_v2 = t2.receive().expect("rwbn video 2");
            assert_eq!(raw_v2[5], 5);
            let streams2 = t2
                .respond(|srv, raw, send| -> Result<_, WorkChannelError> {
                    let verified = srv.receive(&srv2_tok, generation, raw)?;
                    let (streams, reply) = verified.video([0x63; 16], &[track], &[], None)?;
                    if !send(&reply) {
                        return Err(WorkChannelError::Unavailable);
                    }
                    Ok(streams)
                })
                .expect("bind video 2");
            let key2: [u8; 16] = *streams2[0].key;
            t2.send(&build_encrypted_rwvd_idr(
                generation,
                window_id,
                incarnation,
                &key2,
                1,
                1,
            ))
            .unwrap();

            let raw = t2.receive().expect("rwbn kind 8 resume");
            assert_eq!(&raw[..4], b"RWBN");
            assert_eq!(raw[5], 8);
            let mut ch2 = t2
                .respond(|srv, raw, send| -> Result<_, WorkChannelError> {
                    let verified = srv.receive(&srv2_tok, generation, raw)?;
                    let (req, ch, reply) = verified.file([0x62; 16], dl_file, true)?;
                    assert_eq!(req.offset, MAX_CHUNK as u64);
                    if !send(&reply) {
                        return Err(WorkChannelError::Unavailable);
                    }
                    Ok(ch)
                })
                .expect("accept resume download");
            // Send final chunk, verify Ack + Finish, and send Commit!
            let chunk2 = ch2
                .seal(&WireFileRecord::data(MAX_CHUNK as u64, &srv2_payload[MAX_CHUNK..]).unwrap())
                .unwrap();
            t2.send(&chunk2).unwrap();
            let ack2 = t2.receive().expect("ack 2");
            assert!(matches!(
                ch2.open(&ack2).unwrap(),
                WireFileRecord::Ack { offset } if offset == srv2_payload.len() as u64
            ));
            let finish = t2.receive().expect("finish");
            assert!(matches!(
                ch2.open(&finish).unwrap(),
                WireFileRecord::Finish { sha256 } if sha256 == sha
            ));
            let commit = ch2.seal(&WireFileRecord::Commit { sha256: sha }).unwrap();
            t2.send(&commit).unwrap();
            // Keep open briefly until client closes or drops on next disconnect test.
            let _ = t2.receive();
            t2.close();
        });

        let srv3_tok = tok3.clone();
        let fixture3 = LoopbackFixture::spawn_scripted(&srv3_tok, generation + 1, |mut t3| {
            let _ = t3.receive();
            t3.close();
        });

        let tmp = temp_test_dir("nightjar-android-dl-resume");
        let dl_stage = tmp.join("download.part");
        std::fs::File::create(&dl_stage).unwrap();

        let opened =
            open_session(fixture1.open_params(&tok1, generation, Role::Control, false)).unwrap();
        set_capabilities(
            opened.handle,
            WorkstationCapabilities {
                files_download: true,
                ..Default::default()
            },
            false,
        )
        .unwrap();

        let bind_and_confirm_video = |handle: i64| {
            begin_video(handle, false).expect("begin video");
            let deadline = Instant::now() + Duration::from_secs(5);
            while Instant::now() < deadline {
                if poll_session(handle).unwrap().event == "video" {
                    break;
                }
                std::thread::sleep(Duration::from_millis(1));
            }
            let meta = peek_video_frame(handle).unwrap().expect("idr");
            let mut buf = vec![0u8; meta.length];
            let drained = drain_video_frame(handle, &mut buf).unwrap().unwrap();
            control_channel(
                handle,
                &serde_json::json!({
                    "op": "confirm_video_presented",
                    "window": window_id,
                    "incarnation": incarnation,
                    "revision": drained.revision
                })
                .to_string(),
            )
            .unwrap();
        };

        bind_and_confirm_video(opened.handle);

        begin_direct_file(
            opened.handle,
            dl_id,
            "download",
            share_id,
            source_id,
            version_id,
            source_id,
            payload.len() as u64,
            sha_hex,
            policy_rev,
            dl_stage.to_str().unwrap(),
            "report.bin",
        )
        .expect("begin direct download");

        // Wait for chunk 1 -> Ack -> disconnect -> resumable!
        let deadline = Instant::now() + Duration::from_secs(5);
        let mut saw_lost = false;
        let mut resumable_bytes = None;
        while Instant::now() < deadline && (!saw_lost || resumable_bytes.is_none()) {
            let p = poll_session(opened.handle).unwrap();
            if p.event == "connection_lost" {
                saw_lost = true;
            }
            while let Some(ev) = poll_file_event(opened.handle).unwrap() {
                if ev.id == dl_id && ev.state == "resumable" {
                    resumable_bytes = Some(ev.bytes_done);
                }
            }
            std::thread::sleep(Duration::from_millis(1));
        }
        assert!(saw_lost);
        assert_eq!(resumable_bytes, Some(MAX_CHUNK as u64));

        // Reconnect on the SAME generation -> resumable download survives and completes!
        reconnect_session(
            opened.handle,
            fixture2.port,
            &tok2,
            generation,
            "control",
            "1",
        )
        .expect("reconnect same gen");
        assert_eq!(surface_snapshot(opened.handle).unwrap().active_transfers, 1);
        bind_and_confirm_video(opened.handle);

        begin_resume_file(opened.handle, dl_id).expect("begin resume download");
        let deadline = Instant::now() + Duration::from_secs(5);
        let mut done_bytes = None;
        while Instant::now() < deadline && done_bytes.is_none() {
            let _ = poll_session(opened.handle).unwrap();
            while let Some(ev) = poll_file_event(opened.handle).unwrap() {
                assert_ne!(
                    ev.state, "failed",
                    "resumed download must not fail: {:?}",
                    ev.message
                );
                if ev.id == dl_id && ev.state == "done" {
                    done_bytes = Some(ev.bytes_done);
                }
            }
            std::thread::sleep(Duration::from_millis(1));
        }
        assert_eq!(done_bytes, Some(payload.len() as u64));

        // H10: Take ownership of the exact verified native file descriptor without path reopen!
        // Unix/Android POSIX fd ownership verification for committed downloads.
        #[cfg(unix)]
        {
            use std::io::Read;
            use std::os::fd::FromRawFd;
            let raw_fd = take_committed_download_fd(opened.handle, dl_id)
                .expect("take committed download fd");
            assert!(raw_fd >= 0);
            // Second take must fail (single-owner handoff).
            assert!(take_committed_download_fd(opened.handle, dl_id).is_err());
            // SAFETY: `take_committed_download_fd` returns a freshly dup'd CLOEXEC descriptor
            // exclusively owned by the caller.
            let mut adopted = unsafe { std::fs::File::from_raw_fd(raw_fd) };
            let mut read_back = Vec::new();
            adopted.read_to_end(&mut read_back).unwrap();
            assert_eq!(read_back, payload);
        }

        // Different-generation reconnect must drop any resumable transfers.
        SESSIONS
            .with(opened.handle, |state| {
                state.channels = None;
                state.file_transfers.insert(
                    dl_id + 1,
                    ManagedFile {
                        id: dl_id + 1,
                        name: "other.bin".to_owned(),
                        direction: FileDirection::Download,
                        file: dl_file,
                        transfer: None,
                        stream: None,
                        committed_file: None,
                        phase: ManagedFilePhase::Resumable,
                        bytes_done: 128,
                    },
                );
            })
            .unwrap();
        reconnect_session(
            opened.handle,
            fixture3.port,
            &tok3,
            generation + 1,
            "control",
            "1",
        )
        .expect("reconnect new gen");
        assert_eq!(
            surface_snapshot(opened.handle).unwrap().active_transfers,
            0,
            "different-generation reconnect must clear resumable transfers"
        );

        close_session(opened.handle, CloseReason::Disconnect).unwrap();
        fixture1.stop();
        fixture2.stop();
        fixture3.stop();
        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[test]
    fn upload_sha256_hashing_runs_outside_session_mutex_for_direct_and_clipboard_uploads() {
        use std::sync::atomic::{AtomicUsize, Ordering};

        let token = "android_work_h9_off_lock_hash";
        let generation = 61u64;
        let srv_tok = token.to_owned();

        let fixture = LoopbackFixture::spawn_scripted(token, generation, move |mut transport| {
            // 1. Receive and bind interleaved clipboard with files_write=true.
            let _raw_clip = transport.receive().expect("rwbn clipboard");
            let _clip_ch = transport
                .respond(|srv, raw, send| -> Result<_, WorkChannelError> {
                    let verified = srv.receive(&srv_tok, generation, raw)?;
                    let access = ClipboardAccess {
                        read: false,
                        write: true,
                        files_read: false,
                        files_write: true,
                    };
                    let (ch, reply) = verified.clipboard([0x44; 16], access)?;
                    if !send(&reply) {
                        return Err(WorkChannelError::Unavailable);
                    }
                    Ok(ch)
                })
                .expect("bind clipboard");

            // 2. Receive RWBN kind 11 direct upload request and refuse canonically so the
            //    session clears its pending file negotiation before the clipboard upload check.
            let raw_direct = transport.receive().expect("rwbn kind 11 upload");
            assert_eq!(&raw_direct[..4], b"RWBN");
            assert_eq!(raw_direct[5], 11);
            let refused = transport.respond(|srv, raw, _send| -> Result<(), WorkChannelError> {
                let _verified = srv.receive(&srv_tok, generation, raw)?;
                Err(WorkChannelError::Denied)
            });
            assert!(refused.is_err());

            // 3. Receive RWBN kind 7 clipboard upload request.
            let raw_clip_file = transport.receive().expect("rwbn kind 7 upload");
            assert_eq!(&raw_clip_file[..4], b"RWBN");
            assert_eq!(raw_clip_file[5], 7);
            transport.close();
        });

        let opened = open_session(fixture.open_params(token, generation, Role::Control, false))
            .expect("open h9 session");

        // Apply a focused surface snapshot with an accepted frame so WorkSession permits file transfers.
        apply_snapshot_json(
            opened.handle,
            r#"{"revision":1,"focused":{"window":1,"incarnation":1},"present_frame_revision":1,"surfaces":[{"window":1,"incarnation":1,"kind":"application","x":0,"y":0,"width":1280,"height":720}]}"#,
        )
        .expect("apply snapshot with accepted frame");

        let tmp = temp_test_dir("nightjar-android-h9-offlock");
        let upload_path = tmp.join("large.bin");
        let payload = vec![0x5Au8; 256 * 1024];
        std::fs::write(&upload_path, &payload).unwrap();
        let sha_hex = "81d0141af58569f91edf2d036b67a6b82c062d1829fd93aec50ed96b4773d225";

        // Install a test hook that runs right during upload hashing and re-acquires SESSIONS.with
        // on the SAME thread via surface_snapshot(handle). If the session mutex were held during
        // full-file hashing, this call would immediately deadlock!
        let handle = opened.handle;
        let reentrant_calls = Arc::new(AtomicUsize::new(0));
        let counter = Arc::clone(&reentrant_calls);
        TEST_UPLOAD_HASH_HOOK.with(|slot| {
            *slot.borrow_mut() = Some(Box::new(move || {
                let snap = surface_snapshot(handle)
                    .expect("SESSIONS.with must be unlocked while hashing upload");
                assert!(snap.channels_live);
                counter.fetch_add(1, Ordering::SeqCst);
            }));
        });

        // 1. Bind clipboard with write + files_write first while no file negotiation is active.
        control_channel(
            handle,
            r#"{"op":"begin_clipboard","read":false,"write":true,"files_read":false,"files_write":true,"interleaved":true}"#,
        )
        .expect("begin clipboard");
        wait_for_bound(handle, "clipboard");

        // 2. Direct upload (RWBN kind 11) with mismatched digest fails off-lock without leaking state.
        let bad_sha = "00".repeat(32);
        let bad_err = begin_direct_file(
            handle,
            101,
            "upload",
            3,
            11,
            1,
            12,
            payload.len() as u64,
            &bad_sha,
            9,
            upload_path.to_str().unwrap(),
            "large.bin",
        )
        .unwrap_err();
        assert!(!bad_err.is_empty());
        assert_eq!(reentrant_calls.load(Ordering::SeqCst), 1);
        assert!(!surface_snapshot(handle).unwrap().pending_file);

        // 3. Direct upload with matching digest hashes off-lock and enters Negotiating cleanly.
        let snap = begin_direct_file(
            handle,
            102,
            "upload",
            3,
            11,
            1,
            12,
            payload.len() as u64,
            sha_hex,
            9,
            upload_path.to_str().unwrap(),
            "large.bin",
        )
        .expect("begin_direct_file upload succeeds off-lock");
        assert_eq!(reentrant_calls.load(Ordering::SeqCst), 2);
        assert!(snap.pending_file);
        assert_eq!(snap.active_transfers, 1);

        // Poll until server's canonical refusal emits a failed FileEvent and clears pending negotiation.
        let deadline = Instant::now() + Duration::from_secs(5);
        let mut saw_direct_failed = false;
        while Instant::now() < deadline && !saw_direct_failed {
            let _ = poll_session(handle).unwrap();
            while let Some(ev) = poll_file_event(handle).unwrap() {
                if ev.id == 102 && ev.state == "failed" {
                    saw_direct_failed = true;
                }
            }
            if !saw_direct_failed {
                std::thread::sleep(Duration::from_millis(1));
            }
        }
        assert!(
            saw_direct_failed,
            "direct upload refusal must emit failed event and clear pending negotiation"
        );
        assert!(!surface_snapshot(handle).unwrap().pending_file);

        // 4. Verify begin_clipboard_file upload (RWBN kind 7) ALSO hashes off-lock.

        let snap2 = begin_clipboard_file(
            handle,
            103,
            "upload",
            1,
            103,
            1,
            1,
            payload.len() as u64,
            sha_hex,
            upload_path.to_str().unwrap(),
            "large.bin",
        )
        .expect("begin_clipboard_file upload succeeds off-lock");
        assert_eq!(reentrant_calls.load(Ordering::SeqCst), 3);
        assert!(snap2.pending_file);
        assert_eq!(snap2.active_transfers, 2);

        TEST_UPLOAD_HASH_HOOK.with(|slot| {
            *slot.borrow_mut() = None;
        });
        close_session(handle, CloseReason::Disconnect).unwrap();
        fixture.stop();
        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[test]
    fn deliberate_suspend_keeps_detached_handle_for_explicit_resume() {
        let token = "android_work_suspend_tok";
        let fixture = LoopbackFixture::start(token, 41);
        let opened = open_session(fixture.open_params(token, 41, Role::Control, false)).unwrap();
        assert_eq!(opened.phase, "attached");

        let snapshot = suspend_session(opened.handle).expect("suspend session");
        assert_eq!(snapshot.phase, "detached");
        assert!(!snapshot.channels_live);
        assert!(!snapshot.video_live);
        assert!(surface_snapshot(opened.handle).is_ok());
        assert!(poll_session(opened.handle).unwrap().phase == "detached");
        close_session(opened.handle, CloseReason::Disconnect).unwrap();
        fixture.stop();
    }

    #[test]
    fn resume_continuity_requires_exact_binding_generation_scope_role_and_new_token() {
        assert!(valid_resume_binding("fee1471200c4413891d90e8c64980b17"));
        assert!(valid_resume_binding("00000000000000000000000000000001"));
        for invalid in [
            "",
            "00000000000000000000000000000000",
            "FEE1471200C4413891D90E8C64980B17",
            "{fee1471200c4413891d90e8c64980b17}",
            "fee1471200c4413891d90e8c64980b1",
            "fee1471200c4413891d90e8c64980b170",
            "fee1471200c4413891d90e8c64980b1g",
        ] {
            assert!(!valid_resume_binding(invalid), "{invalid}");
        }
        assert!(continuation_generation(41, 41));
        assert!(continuation_generation(41, 42));
        assert!(!continuation_generation(41, 43));
        assert!(!continuation_generation(41, 40));
        assert!(!continuation_generation(u64::MAX, 0));
        assert!(continuation_generation(u64::MAX, u64::MAX));

        let binding = "fee1471200c4413891d90e8c64980b17";
        let other = "b59e25a0250d4c6997dc645da1169197";
        let token = "android_work_binding_tok";
        let fixture = LoopbackFixture::start(token, 41);
        let opened = open_session_with_binding(
            fixture.open_params(token, 41, Role::Control, false),
            Some(binding),
        )
        .unwrap();
        suspend_session(opened.handle).unwrap();

        SESSIONS
            .with(opened.handle, |state| {
                assert!(continuity_matches(
                    state,
                    41,
                    Role::Control,
                    "1",
                    Some(binding),
                    "new-token"
                ));
                assert!(continuity_matches(
                    state,
                    42,
                    Role::Control,
                    "1",
                    Some(binding),
                    "new-token"
                ));
                for (generation, binding_now, token_now) in [
                    (41, Some(other), "new-token"),
                    (42, Some(other), "new-token"),
                    (41, None, "new-token"),
                    (42, None, "new-token"),
                    (41, Some(binding), token),
                    (42, Some(binding), token),
                    (40, Some(binding), "new-token"),
                    (43, Some(binding), "new-token"),
                ] {
                    assert!(!continuity_matches(
                        state,
                        generation,
                        Role::Control,
                        "1",
                        binding_now,
                        token_now,
                    ));
                }
                assert!(!continuity_matches(
                    state,
                    42,
                    Role::Viewer,
                    "1",
                    Some(binding),
                    "new-token"
                ));
                assert!(!continuity_matches(
                    state,
                    42,
                    Role::Control,
                    "2",
                    Some(binding),
                    "new-token"
                ));
                for malformed in [
                    "FEE1471200C4413891D90E8C64980B17",
                    "00000000000000000000000000000000",
                    "{fee1471200c4413891d90e8c64980b17}",
                ] {
                    assert!(!continuity_matches(
                        state,
                        42,
                        Role::Control,
                        "1",
                        Some(malformed),
                        "new-token"
                    ));
                }

                // Legacy hosts omit the binding and may only continue on the same generation.
                state.resume_binding = None;
                assert!(continuity_matches(
                    state,
                    41,
                    Role::Control,
                    "1",
                    None,
                    "new-token"
                ));
                assert!(!continuity_matches(
                    state,
                    42,
                    Role::Control,
                    "1",
                    None,
                    "new-token"
                ));
                assert!(!continuity_matches(
                    state,
                    41,
                    Role::Control,
                    "1",
                    Some(binding),
                    "new-token"
                ));
            })
            .unwrap();
        close_session(opened.handle, CloseReason::Disconnect).unwrap();
        fixture.stop();
    }

    #[test]
    fn a_session_answers_and_closes_while_its_reconnect_waits_for_the_host() {
        let binding = "fee1471200c4413891d90e8c64980b17";
        let generation = 71u64;
        let fixture = LoopbackFixture::start("android_work_stalled_1", generation);
        let params =
            fixture.open_params("android_work_stalled_1", generation, Role::Control, false);
        let handle = open_session_with_binding(params, Some(binding))
            .unwrap()
            .handle;
        suspend_session(handle).unwrap();

        // A host that takes the connection and never says a word of TLS.
        let host = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = host.local_addr().unwrap().port();
        let reconnect = std::thread::spawn(move || {
            reconnect_session_with_binding(
                handle,
                port,
                "android_work_stalled_2",
                generation + 1,
                "control",
                "1",
                Some(binding),
            )
        });
        let (dialled, _) = host.accept().unwrap();

        let (done_tx, done) = mpsc::channel();
        std::thread::spawn(move || {
            let answered =
                set_capabilities(handle, WorkstationCapabilities::default(), false).is_ok();
            let closed = close_session(handle, CloseReason::Disconnect).is_ok();
            let _ = done_tx.send((answered, closed));
        });
        assert_eq!(
            done.recv_timeout(Duration::from_secs(2)),
            Ok((true, true)),
            "the session waits for its host"
        );

        drop(dialled);
        assert!(
            reconnect.join().unwrap().is_err(),
            "a closed session came back"
        );
        fixture.stop();
    }

    #[test]
    fn a_reconnect_does_not_come_back_to_a_session_closed_meanwhile() {
        let binding = "fee1471200c4413891d90e8c64980b17";
        let (token1, token2) = ("android_work_left_1", "android_work_left_2");
        let generation = 71u64;
        let fixture = LoopbackFixture::start(token1, generation);
        let params = fixture.open_params(token1, generation, Role::Control, false);
        let handle = open_session_with_binding(params, Some(binding))
            .unwrap()
            .handle;
        suspend_session(handle).unwrap();

        // The host answers only once the session is gone.
        let server = LoopbackFixture::bind_server(&fixture.server_id, &fixture.client_id);
        let port = server.port();
        let reconnect = std::thread::spawn(move || {
            reconnect_session_with_binding(
                handle,
                port,
                token2,
                generation + 1,
                "control",
                "1",
                Some(binding),
            )
        });
        while SESSIONS.with(handle, |state| lock(&state.controller).session().phase())
            == Some(Phase::Detached)
        {
            std::thread::yield_now();
        }
        close_session(handle, CloseReason::Disconnect).unwrap();
        let _served = server.accept_transport(token2, generation + 1, Duration::from_secs(5));

        assert_eq!(
            reconnect.join().unwrap().unwrap_err(),
            "unknown or closed Work session handle"
        );
        fixture.stop();
    }

    #[test]
    fn bound_exact_plus_one_reconnect_reattaches_detached_handle() {
        let binding = "fee1471200c4413891d90e8c64980b17";
        let token1 = "android_work_bound_plus_one_1";
        let token2 = "android_work_bound_plus_one_2";
        let generation = 71u64;
        let fixture = LoopbackFixture::start(token1, generation);
        // Reconnect on a second listener bound to the same paired identity and certificate.
        let params = fixture.open_params(token1, generation, Role::Control, false);
        let fixture2 = LoopbackFixture::start(token2, generation + 1);

        let opened = open_session_with_binding(params, Some(binding)).unwrap();
        suspend_session(opened.handle).unwrap();
        let reply = reconnect_session_with_binding(
            opened.handle,
            fixture2.port,
            token2,
            generation + 1,
            "control",
            "1",
            Some(binding),
        )
        .expect("bound +1 reconnect");
        assert_eq!(reply.generation, generation + 1);
        assert_eq!(reply.role, "control");
        assert_eq!(reply.phase, "attached");
        close_session(opened.handle, CloseReason::Disconnect).unwrap();
        fixture2.stop();
        fixture.stop();
    }

    #[test]
    fn presentation_switch_rotates_binding_preserves_local_presentation_and_continuity() {
        let binding1 = "fee1471200c4413891d90e8c64980b17";
        let binding2 = "b59e25a0250d4c6997dc645da1169197";
        assert!(rotated_switch_binding(Some(binding1), Some(binding2)));
        assert!(rotated_switch_binding(None, None));
        assert!(rotated_switch_binding(None, Some(binding2)));
        for rejected in [
            (Some(binding1), Some(binding1)),
            (Some(binding1), None),
            (Some(binding1), Some("FEE1471200C4413891D90E8C64980B17")),
            (Some(binding1), Some("00000000000000000000000000000000")),
            (None, Some("00000000000000000000000000000000")),
        ] {
            assert!(
                !rotated_switch_binding(rejected.0, rejected.1),
                "{rejected:?}"
            );
        }

        let token1 = "android_work_switch_1";
        let token2 = "android_work_switch_2";
        let generation = 81u64;
        let fixture = LoopbackFixture::start(token1, generation);
        let mut params = fixture.open_params(token1, generation, Role::Control, false);
        params.scope = "apps".into();
        let opened = open_session_with_binding(params, Some(binding1)).unwrap();
        let presentation = SESSIONS
            .with(opened.handle, |state| {
                assert_eq!(state.scope_raw, "apps");
                state.stamp.presentation
            })
            .unwrap();

        // Stale, wrong-role, same-scope, unrotated and malformed updates never mutate live state.
        for (label, token, switch_generation, role, scope, binding) in [
            (
                "stale token",
                "other-token",
                generation,
                "control",
                "desktop",
                Some(binding2),
            ),
            (
                "wrong role",
                token1,
                generation,
                "viewer",
                "desktop",
                Some(binding2),
            ),
            (
                "stale generation",
                token1,
                generation + 1,
                "control",
                "desktop",
                Some(binding2),
            ),
            (
                "same scope",
                token1,
                generation,
                "control",
                "apps",
                Some(binding2),
            ),
            (
                "missing binding",
                token1,
                generation,
                "control",
                "desktop",
                None,
            ),
            (
                "unrotated binding",
                token1,
                generation,
                "control",
                "desktop",
                Some(binding1),
            ),
            (
                "malformed binding",
                token1,
                generation,
                "control",
                "desktop",
                Some("bad"),
            ),
            (
                "empty scope",
                token1,
                generation,
                "control",
                "",
                Some(binding2),
            ),
            (
                "released ticket",
                token1,
                generation,
                "control",
                "released",
                Some(binding2),
            ),
        ] {
            assert!(
                apply_confirmed_presentation_switch(
                    opened.handle,
                    token,
                    switch_generation,
                    role,
                    scope,
                    binding
                )
                .is_err(),
                "{label} must be rejected"
            );
        }
        SESSIONS
            .with(opened.handle, |state| {
                assert_eq!(state.scope_raw, "apps");
                assert_eq!(state.resume_binding.as_deref(), Some(binding1));
                assert_eq!(state.ticket_token, token1);
                assert_eq!(state.stamp.presentation, presentation);
                assert_eq!(lock(&state.controller).session().phase(), Phase::Attached);
            })
            .unwrap();

        SESSIONS
            .with(opened.handle, |state| {
                state.file_transfers.insert(
                    17,
                    ManagedFile {
                        id: 17,
                        name: "paused.bin".to_owned(),
                        direction: FileDirection::Download,
                        file: WorkFile {
                            direction: FileDirection::Download,
                            share: 10,
                            source: 20,
                            version: 1,
                            destination: 20,
                            size: 100,
                            sha256: [0x11; 32],
                        },
                        transfer: None,
                        stream: None,
                        committed_file: None,
                        phase: ManagedFilePhase::Resumable,
                        bytes_done: 40,
                    },
                );
            })
            .unwrap();
        let switched = apply_confirmed_presentation_switch(
            opened.handle,
            token1,
            generation,
            "control",
            "desktop",
            Some(binding2),
        )
        .expect("confirmed switch");
        assert_eq!(switched.generation, generation);
        assert_eq!(switched.role, "control");
        assert_eq!(switched.phase, "attached");
        SESSIONS
            .with(opened.handle, |state| {
                assert_eq!(state.scope_raw, "desktop");
                assert_eq!(state.resume_binding.as_deref(), Some(binding2));
                assert_eq!(state.ticket_token, token1);
                assert_eq!(
                    state.stamp.presentation, presentation,
                    "local PresentationId must stay stable across the scope switch"
                );
                assert_eq!(
                    lock(&state.controller)
                        .session()
                        .scope()
                        .unwrap()
                        .presentation,
                    presentation
                );
                let paused = state
                    .file_transfers
                    .get(&17)
                    .expect("paused transfer survives switch");
                assert_eq!(paused.phase, ManagedFilePhase::Resumable);
                assert_eq!(paused.bytes_done, 40);
            })
            .unwrap();

        // Authorized reattach with the post-switch scope and same rotated binding stays continuous
        // and keeps the same stable local PresentationId.
        let fixture2 = LoopbackFixture::start(token2, generation + 1);
        suspend_session(opened.handle).unwrap();
        let reattached = reconnect_session_with_binding(
            opened.handle,
            fixture2.port,
            token2,
            generation + 1,
            "control",
            "desktop",
            Some(binding2),
        )
        .expect("post-switch reconnect");
        assert_eq!(reattached.generation, generation + 1);
        assert_eq!(reattached.phase, "attached");
        SESSIONS
            .with(opened.handle, |state| {
                assert_eq!(state.scope_raw, "desktop");
                assert_eq!(state.resume_binding.as_deref(), Some(binding2));
                assert_eq!(state.ticket_token, token2);
                assert_eq!(
                    state.stamp.presentation, presentation,
                    "authorized reattach keeps the stable local PresentationId"
                );
                assert_eq!(lock(&state.controller).session().phase(), Phase::Attached);
            })
            .unwrap();
        close_session(opened.handle, CloseReason::Disconnect).unwrap();
        fixture2.stop();
        fixture.stop();
    }
    #[test]
    fn cancel_during_direct_upload_hash_prevents_rwbn_and_clears_reservation() {
        use std::sync::atomic::{AtomicUsize, Ordering};

        let token = "android_work_cancel_upload_hash";
        let generation = 91u64;
        let fixture = LoopbackFixture::spawn_scripted(token, generation, |mut transport| {
            if transport.receive().is_ok() {
                panic!("cancelled direct upload must never send RWBN");
            }
        });
        // Open session after server spawn; connection handshake completes synchronously.
        let opened = open_session(fixture.open_params(token, generation, Role::Control, false))
            .expect("open session");
        apply_presented_snapshot(opened.handle);
        set_capabilities(
            opened.handle,
            WorkstationCapabilities {
                file_cancel: true,
                ..Default::default()
            },
            false,
        )
        .unwrap();

        let tmp = temp_test_dir("nightjar-cancel-hash");
        let upload_path = tmp.join("large.bin");
        let payload = vec![0x5Au8; 256 * 1024];
        std::fs::write(&upload_path, &payload).unwrap();
        let sha_hex = "81d0141af58569f91edf2d036b67a6b82c062d1829fd93aec50ed96b4773d225";
        let handle = opened.handle;
        let hook_calls = Arc::new(AtomicUsize::new(0));
        let counter = Arc::clone(&hook_calls);
        TEST_UPLOAD_HASH_HOOK.with(|slot| {
            *slot.borrow_mut() = Some(Box::new(move || {
                let snapshot = cancel_file(handle, 201).expect("cancel during hash");
                assert!(!snapshot.pending_file);
                assert_eq!(snapshot.active_transfers, 0);
                counter.fetch_add(1, Ordering::SeqCst);
            }));
        });
        let err = begin_direct_file(
            handle,
            201,
            "upload",
            3,
            11,
            1,
            12,
            payload.len() as u64,
            sha_hex,
            9,
            upload_path.to_str().unwrap(),
            "large.bin",
        )
        .unwrap_err();
        assert!(err.contains("cancelled"));
        assert_eq!(hook_calls.load(Ordering::SeqCst), 1);
        TEST_UPLOAD_HASH_HOOK.with(|slot| {
            *slot.borrow_mut() = None;
        });
        let snapshot = surface_snapshot(handle).unwrap();
        assert!(!snapshot.pending_file);
        assert_eq!(snapshot.active_transfers, 0);
        SESSIONS
            .with(handle, |state| {
                assert!(state.file_transfers.is_empty());
                assert!(state.file_preparations.is_empty());
                assert!(state.pending_file_reply.is_none());
                assert!(state.pending_file_cancels.is_empty());
            })
            .unwrap();
        close_session(handle, CloseReason::Disconnect).unwrap();
        fixture.stop();
        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[test]
    fn cancel_during_clipboard_upload_preparation_blocks_offer_and_wire_bind() {
        use std::sync::atomic::{AtomicUsize, Ordering};

        let token = "android_work_cancel_clip_prep";
        let generation = 92u64;
        let srv_tok = token.to_owned();
        let fixture = LoopbackFixture::spawn_scripted(token, generation, move |mut transport| {
            let clipboard_raw = transport.receive().expect("clipboard bind request");
            assert_eq!(&clipboard_raw[..4], b"RWBN");
            let _clip = transport
                .respond(|srv, raw, send| -> Result<_, WorkChannelError> {
                    let verified = srv.receive(&srv_tok, generation, raw)?;
                    let access = ClipboardAccess {
                        read: false,
                        write: true,
                        files_read: false,
                        files_write: true,
                    };
                    let (channel, reply) = verified.clipboard([0x42; 16], access)?;
                    if !send(&reply) {
                        return Err(WorkChannelError::Unavailable);
                    }
                    Ok(channel)
                })
                .expect("bind clipboard");
            if transport.receive().is_ok() {
                panic!("cancelled clipboard preparation must not announce or negotiate");
            }
        });
        let opened = open_session(fixture.open_params(token, generation, Role::Control, false))
            .expect("open session");
        apply_presented_snapshot(opened.handle);
        set_capabilities(
            opened.handle,
            WorkstationCapabilities {
                file_cancel: true,
                ..Default::default()
            },
            false,
        )
        .unwrap();
        control_channel(
            opened.handle,
            r#"{"op":"begin_clipboard","read":false,"write":true,"files_read":false,"files_write":true,"interleaved":true}"#,
        )
        .expect("begin clipboard");
        wait_for_bound(opened.handle, "clipboard");

        let tmp = temp_test_dir("nightjar-cancel-clip");
        let upload_path = tmp.join("clip.bin");
        let payload = vec![0x5Au8; 256 * 1024];
        std::fs::write(&upload_path, &payload).unwrap();
        let sha_hex = "81d0141af58569f91edf2d036b67a6b82c062d1829fd93aec50ed96b4773d225";
        let handle = opened.handle;
        let hook_calls = Arc::new(AtomicUsize::new(0));
        let counter = Arc::clone(&hook_calls);
        TEST_UPLOAD_HASH_HOOK.with(|slot| {
            *slot.borrow_mut() = Some(Box::new(move || {
                let snapshot = cancel_file(handle, 301).expect("cancel clipboard preparation");
                assert_eq!(snapshot.active_transfers, 0);
                counter.fetch_add(1, Ordering::SeqCst);
            }));
        });
        let err = prepare_clipboard_upload(
            handle,
            301,
            1,
            301,
            1,
            1,
            payload.len() as u64,
            sha_hex,
            upload_path.to_str().unwrap(),
            "clip.bin",
        )
        .unwrap_err();
        assert!(err.contains("cancelled"));
        assert_eq!(hook_calls.load(Ordering::SeqCst), 1);
        TEST_UPLOAD_HASH_HOOK.with(|slot| {
            *slot.borrow_mut() = None;
        });
        let copy_err = copy_clipboard_files(
            handle,
            vec![ClipboardFileEntryDto {
                share: 1,
                source: 301,
                version: 1,
                size: payload.len() as u64,
                sha256: sha_hex.to_owned(),
                name: "clip.bin".to_owned(),
            }],
        )
        .unwrap_err();
        assert!(copy_err.contains("cancelled"));
        let begin_err = begin_clipboard_file(
            handle,
            301,
            "upload",
            1,
            301,
            1,
            1,
            payload.len() as u64,
            sha_hex,
            upload_path.to_str().unwrap(),
            "clip.bin",
        )
        .unwrap_err();
        assert!(begin_err.contains("cancelled"));
        SESSIONS
            .with(handle, |state| {
                assert!(state.file_transfers.is_empty());
                assert!(state.pending_file_reply.is_none());
            })
            .unwrap();
        close_session(handle, CloseReason::Disconnect).unwrap();
        fixture.stop();
        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[test]
    fn cancel_after_clipboard_upload_preparation_releases_reservation_and_blocks_wire_bind() {
        let token = "android_work_cancel_prepared_clip";
        let generation = 95u64;
        let srv_tok = token.to_owned();
        let fixture = LoopbackFixture::spawn_scripted(token, generation, move |mut transport| {
            let clipboard_raw = transport.receive().expect("clipboard bind request");
            assert_eq!(&clipboard_raw[..4], b"RWBN");
            let _clip = transport
                .respond(|srv, raw, send| -> Result<_, WorkChannelError> {
                    let verified = srv.receive(&srv_tok, generation, raw)?;
                    let access = ClipboardAccess {
                        read: false,
                        write: true,
                        files_read: false,
                        files_write: true,
                    };
                    let (channel, reply) = verified.clipboard([0x43; 16], access)?;
                    if !send(&reply) {
                        return Err(WorkChannelError::Unavailable);
                    }
                    Ok(channel)
                })
                .expect("bind clipboard");
            if transport.receive().is_ok() {
                panic!("cancelled prepared clipboard upload must not announce or negotiate");
            }
        });
        let opened = open_session(fixture.open_params(token, generation, Role::Control, false))
            .expect("open session");
        apply_presented_snapshot(opened.handle);
        set_capabilities(
            opened.handle,
            WorkstationCapabilities {
                file_cancel: true,
                ..Default::default()
            },
            false,
        )
        .unwrap();
        control_channel(
            opened.handle,
            r#"{"op":"begin_clipboard","read":false,"write":true,"files_read":false,"files_write":true,"interleaved":true}"#,
        )
        .expect("begin clipboard");
        wait_for_bound(opened.handle, "clipboard");

        let tmp = temp_test_dir("nightjar-cancel-prepared");
        let upload_path = tmp.join("clip.bin");
        let payload = vec![0x5Au8; 256 * 1024];
        std::fs::write(&upload_path, &payload).unwrap();
        let sha_hex = "81d0141af58569f91edf2d036b67a6b82c062d1829fd93aec50ed96b4773d225";
        let handle = opened.handle;
        prepare_clipboard_upload(
            handle,
            401,
            1,
            401,
            1,
            1,
            payload.len() as u64,
            sha_hex,
            upload_path.to_str().unwrap(),
            "clip.bin",
        )
        .expect("prepare clipboard upload");
        SESSIONS
            .with(handle, |state| {
                let preparation = state
                    .file_preparations
                    .get(&401)
                    .expect("prepared reservation retained");
                assert!(preparation.prepared_upload.is_some());
            })
            .unwrap();

        cancel_file(handle, 401).expect("cancel prepared upload");
        SESSIONS
            .with(handle, |state| {
                assert!(
                    state.file_preparations.is_empty(),
                    "preparation must not leak"
                );
                assert!(state.file_transfers.is_empty());
                assert!(state.pending_file_reply.is_none());
                assert!(state.cancelled_file_preparations.contains(&401));
            })
            .unwrap();
        let copy_err = copy_clipboard_files(
            handle,
            vec![ClipboardFileEntryDto {
                share: 1,
                source: 401,
                version: 1,
                size: payload.len() as u64,
                sha256: sha_hex.to_owned(),
                name: "clip.bin".to_owned(),
            }],
        )
        .unwrap_err();
        assert!(copy_err.contains("cancelled"));
        let begin_err = begin_clipboard_file(
            handle,
            401,
            "upload",
            1,
            401,
            1,
            1,
            payload.len() as u64,
            sha_hex,
            upload_path.to_str().unwrap(),
            "clip.bin",
        )
        .unwrap_err();
        assert!(begin_err.contains("cancelled"));
        SESSIONS
            .with(handle, |state| {
                assert!(state.file_preparations.is_empty());
                assert!(state.file_transfers.is_empty());
                assert!(state.pending_file_reply.is_none());
            })
            .unwrap();
        close_session(handle, CloseReason::Disconnect).unwrap();
        fixture.stop();
        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[test]
    fn local_download_failure_cancels_exact_stream_and_keeps_connection_live() {
        use nightjar_core::work_files::Record as WireFileRecord;

        let token = "android_work_local_file_failure";
        let generation = 93u64;
        let file = test_download_file(6, [0x33; 32]);
        let policy_revision = 7;
        let srv_tok = token.to_owned();
        let fixture = LoopbackFixture::spawn_scripted(token, generation, move |mut transport| {
            let first = transport.receive().expect("first direct download");
            assert_eq!(&first[..4], b"RWBN");
            assert_eq!(first[5], 11);
            let mut channel = transport
                .respond(|srv, raw, send| -> Result<_, WorkChannelError> {
                    let verified = srv.receive(&srv_tok, generation, raw)?;
                    let (_, channel, reply) =
                        verified.direct_file([0x91; 16], file, policy_revision)?;
                    if !send(&reply) {
                        return Err(WorkChannelError::Unavailable);
                    }
                    Ok(channel)
                })
                .expect("accept first direct download");
            let wrong_offset = WireFileRecord::data(1, b"abcde").unwrap();
            let sealed = channel.seal(&wrong_offset).unwrap();
            transport.send(&sealed).expect("send wrong-offset chunk");
            let cancel = transport.receive().expect("RWFC after local failure");
            transport
                .handle_file_cancel(&cancel, |stream| {
                    assert_eq!(stream, [0x91; 16]);
                    Ok(())
                })
                .expect("host handles cancel");
            let second = transport.receive().expect("second direct download");
            assert_eq!(&second[..4], b"RWBN");
            assert_eq!(second[5], 11);
            let _channel = transport
                .respond(|srv, raw, send| -> Result<_, WorkChannelError> {
                    let verified = srv.receive(&srv_tok, generation, raw)?;
                    let (_, channel, reply) =
                        verified.direct_file([0x92; 16], file, policy_revision)?;
                    if !send(&reply) {
                        return Err(WorkChannelError::Unavailable);
                    }
                    Ok(channel)
                })
                .expect("accept second direct download");
            let _ = transport.receive();
        });
        let opened = open_session(fixture.open_params(token, generation, Role::Control, false))
            .expect("open session");
        apply_presented_snapshot(opened.handle);
        set_capabilities(
            opened.handle,
            WorkstationCapabilities {
                files_download: true,
                file_cancel: true,
                ..Default::default()
            },
            false,
        )
        .unwrap();
        let tmp = temp_test_dir("nightjar-local-fail");
        let stage = tmp.join("first.part");
        std::fs::File::create(&stage).unwrap();
        begin_direct_file(
            opened.handle,
            401,
            "download",
            10,
            20,
            1,
            20,
            6,
            &format_sha256_hex(&file.sha256),
            policy_revision,
            stage.to_str().unwrap(),
            "first.bin",
        )
        .expect("begin first download");
        let failed = wait_for_file_event(opened.handle, 401, "failed");
        assert!(!failed.message.unwrap_or_default().is_empty());
        assert!(
            surface_snapshot(opened.handle).unwrap().channels_live,
            "a successful RWFC keeps the live connection"
        );
        let stage2 = tmp.join("second.part");
        std::fs::File::create(&stage2).unwrap();
        begin_direct_file(
            opened.handle,
            402,
            "download",
            10,
            20,
            1,
            20,
            6,
            &format_sha256_hex(&file.sha256),
            policy_revision,
            stage2.to_str().unwrap(),
            "second.bin",
        )
        .expect("begin second download");
        wait_for_file_event(opened.handle, 402, "active");
        close_session(opened.handle, CloseReason::Disconnect).unwrap();
        fixture.stop();
        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[test]
    fn offline_cancel_replays_on_same_continuity_reconnect_before_new_transfer() {
        verify_cancel_replay(false);
    }

    #[test]
    fn unacknowledged_cancel_replays_only_on_verified_reconnect() {
        verify_cancel_replay(true);
    }

    fn verify_cancel_replay(cancel_before_disconnect: bool) {
        let token1 = "android_work_offline_cancel_1";
        let token2 = "android_work_offline_cancel_2";
        let token3 = "android_work_offline_cancel_3";
        let generation = 94u64;
        let file = test_download_file(5, [0x33; 32]);
        let policy_revision = 7;
        let tok1 = token1.to_owned();
        let fixture1 = LoopbackFixture::spawn_scripted(token1, generation, move |mut transport| {
            let raw = transport.receive().expect("initial download");
            assert_eq!(&raw[..4], b"RWBN");
            assert_eq!(raw[5], 11);
            let _channel = transport
                .respond(|srv, raw, send| -> Result<_, WorkChannelError> {
                    let verified = srv.receive(&tok1, generation, raw)?;
                    let (_, channel, reply) =
                        verified.direct_file([0x71; 16], file, policy_revision)?;
                    if !send(&reply) {
                        return Err(WorkChannelError::Unavailable);
                    }
                    Ok(channel)
                })
                .expect("accept initial download");
            let result = transport.receive();
            if cancel_before_disconnect {
                let raw = result.expect("cancel was written before disconnect");
                assert_eq!(&raw[..4], b"RWFC");
                // Drop before processing the request or sending a receipt.
            }
        });
        let tok2 = token2.to_owned();
        let fixture2 = LoopbackFixture::spawn_scripted(token2, generation, move |mut transport| {
            let cancel = transport
                .receive()
                .expect("reconnect delivers offline RWFC");
            transport
                .handle_file_cancel(&cancel, |stream| {
                    assert_eq!(stream, [0x71; 16]);
                    Ok(())
                })
                .expect("host cancels old paused job");
            let next = transport
                .receive()
                .expect("new transfer after cancel replay");
            assert_eq!(&next[..4], b"RWBN");
            assert_eq!(next[5], 11);
            let _channel = transport
                .respond(|srv, raw, send| -> Result<_, WorkChannelError> {
                    let verified = srv.receive(&tok2, generation, raw)?;
                    let (_, channel, reply) =
                        verified.direct_file([0x72; 16], file, policy_revision)?;
                    if !send(&reply) {
                        return Err(WorkChannelError::Unavailable);
                    }
                    Ok(channel)
                })
                .expect("accept new download");
            let _ = transport.receive();
        });
        let fixture3 = LoopbackFixture::spawn_scripted(token3, generation + 1, |mut transport| {
            if transport.receive().is_ok() {
                panic!("a cancel must never be forwarded across a different continuity");
            }
        });
        let opened = open_session(fixture1.open_params(token1, generation, Role::Control, false))
            .expect("open session");
        apply_presented_snapshot(opened.handle);
        set_capabilities(
            opened.handle,
            WorkstationCapabilities {
                files_download: true,
                file_cancel: true,
                ..Default::default()
            },
            false,
        )
        .unwrap();
        let tmp = temp_test_dir(&format!(
            "nightjar-offline-cancel-{cancel_before_disconnect}"
        ));
        let stage = tmp.join("one.part");
        std::fs::File::create(&stage).unwrap();
        begin_direct_file(
            opened.handle,
            501,
            "download",
            10,
            20,
            1,
            20,
            5,
            &format_sha256_hex(&file.sha256),
            policy_revision,
            stage.to_str().unwrap(),
            "one.bin",
        )
        .expect("begin first download");
        wait_for_file_event(opened.handle, 501, "active");
        if cancel_before_disconnect {
            cancel_file(opened.handle, 501).unwrap();
        }
        suspend_session(opened.handle).unwrap();
        if !cancel_before_disconnect {
            cancel_file(opened.handle, 501).unwrap();
        }
        SESSIONS
            .with(opened.handle, |state| {
                assert_eq!(state.pending_file_cancels.len(), 1);
            })
            .unwrap();
        fixture1.stop();
        reconnect_session(
            opened.handle,
            fixture2.port,
            token2,
            generation,
            "control",
            "1",
        )
        .expect("same continuity reconnect");
        SESSIONS
            .with(opened.handle, |state| {
                assert!(state.pending_file_cancels.is_empty());
                assert!(state.file_transfers.is_empty());
            })
            .unwrap();
        apply_presented_snapshot(opened.handle);
        let stage2 = tmp.join("two.part");
        std::fs::File::create(&stage2).unwrap();
        begin_direct_file(
            opened.handle,
            502,
            "download",
            10,
            20,
            1,
            20,
            5,
            &format_sha256_hex(&file.sha256),
            policy_revision,
            stage2.to_str().unwrap(),
            "two.bin",
        )
        .expect("begin second download");
        wait_for_file_event(opened.handle, 502, "active");
        suspend_session(opened.handle).unwrap();
        cancel_file(opened.handle, 502).unwrap();
        SESSIONS
            .with(opened.handle, |state| {
                assert_eq!(state.pending_file_cancels.len(), 1);
            })
            .unwrap();
        fixture2.stop();
        reconnect_session(
            opened.handle,
            fixture3.port,
            token3,
            generation + 1,
            "control",
            "1",
        )
        .expect("non-continuous reconnect clears pending cancellations");
        SESSIONS
            .with(opened.handle, |state| {
                assert!(state.pending_file_cancels.is_empty());
                assert!(state.file_transfers.is_empty());
            })
            .unwrap();
        close_session(opened.handle, CloseReason::Disconnect).unwrap();
        fixture3.stop();
        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[test]
    fn cancel_resumable_after_reconnect_before_first_frame_sends_rwfc_and_stays_live() {
        let token1 = "android_work_cancel_preframe_1";
        let token2 = "android_work_cancel_preframe_2";
        let generation = 95u64;
        let file = test_download_file(5, [0x33; 32]);
        let policy_revision = 7;
        let tok1 = token1.to_owned();
        let fixture1 = LoopbackFixture::spawn_scripted(token1, generation, move |mut transport| {
            let raw = transport.receive().expect("initial preframe download");
            assert_eq!(&raw[..4], b"RWBN");
            let _channel = transport
                .respond(|srv, raw, send| -> Result<_, WorkChannelError> {
                    let verified = srv.receive(&tok1, generation, raw)?;
                    let (_, channel, reply) =
                        verified.direct_file([0x81; 16], file, policy_revision)?;
                    if !send(&reply) {
                        return Err(WorkChannelError::Unavailable);
                    }
                    Ok(channel)
                })
                .expect("accept initial preframe download");
            let _ = transport.receive();
        });
        let (cancel_ack_tx, cancel_ack_rx) = mpsc::channel::<()>();
        let fixture2 = LoopbackFixture::spawn_scripted(token2, generation, move |mut transport| {
            let cancel = transport.receive().expect("RWFC before first frame");
            transport
                .handle_file_cancel(&cancel, |stream| {
                    assert_eq!(stream, [0x81; 16]);
                    Ok(())
                })
                .expect("host cancels resumable before frame");
            let _ = cancel_ack_tx.send(());
            let _ = transport.receive();
        });
        let opened = open_session(fixture1.open_params(token1, generation, Role::Control, false))
            .expect("open session");
        apply_presented_snapshot(opened.handle);
        set_capabilities(
            opened.handle,
            WorkstationCapabilities {
                files_download: true,
                file_cancel: true,
                ..Default::default()
            },
            false,
        )
        .unwrap();
        let tmp = temp_test_dir("nightjar-preframe-cancel");
        let stage = tmp.join("paused.part");
        std::fs::File::create(&stage).unwrap();
        begin_direct_file(
            opened.handle,
            601,
            "download",
            10,
            20,
            1,
            20,
            5,
            &format_sha256_hex(&file.sha256),
            policy_revision,
            stage.to_str().unwrap(),
            "paused.bin",
        )
        .expect("begin paused download");
        wait_for_file_event(opened.handle, 601, "active");
        suspend_session(opened.handle).unwrap();
        fixture1.stop();
        reconnect_session(
            opened.handle,
            fixture2.port,
            token2,
            generation,
            "control",
            "1",
        )
        .expect("reattach before first frame");
        assert!(!surface_snapshot(opened.handle).unwrap().video_live);
        let snapshot = cancel_file(opened.handle, 601).unwrap();
        assert!(
            snapshot.channels_live,
            "cancelling a pre-frame resumable transfer keeps channels live"
        );
        wait_for_file_event(opened.handle, 601, "cancelled");
        cancel_ack_rx
            .recv_timeout(Duration::from_secs(5))
            .expect("host acknowledged pre-frame cancel");
        close_session(opened.handle, CloseReason::Disconnect).unwrap();
        fixture2.stop();
        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[test]
    fn refused_resume_cancels_prior_paused_stream() {
        let token1 = "android_work_resume_refusal_1";
        let token2 = "android_work_resume_refusal_2";
        let generation = 96u64;
        let file = test_download_file(5, [0x33; 32]);
        let policy_revision = 7;
        let tok1 = token1.to_owned();
        let fixture1 = LoopbackFixture::spawn_scripted(token1, generation, move |mut transport| {
            let raw = transport.receive().expect("initial resume download");
            assert_eq!(&raw[..4], b"RWBN");
            let _channel = transport
                .respond(|srv, raw, send| -> Result<_, WorkChannelError> {
                    let verified = srv.receive(&tok1, generation, raw)?;
                    let (_, channel, reply) =
                        verified.direct_file([0x82; 16], file, policy_revision)?;
                    if !send(&reply) {
                        return Err(WorkChannelError::Unavailable);
                    }
                    Ok(channel)
                })
                .expect("accept initial resume download");
            let _ = transport.receive();
        });
        let tok2 = token2.to_owned();
        let (cancel_ack_tx, cancel_ack_rx) = mpsc::channel::<()>();
        let fixture2 = LoopbackFixture::spawn_scripted(token2, generation, move |mut transport| {
            let resume = transport.receive().expect("RWBN kind 8 resume");
            assert_eq!(&resume[..4], b"RWBN");
            assert_eq!(resume[5], 8);
            let refused = transport.respond(|srv, raw, _send| -> Result<(), WorkChannelError> {
                let _verified = srv.receive(&tok2, generation, raw)?;
                Err(WorkChannelError::Denied)
            });
            assert!(refused.is_err());
            let cancel = transport
                .receive()
                .expect("RWFC prior paused stream after refusal");
            transport
                .handle_file_cancel(&cancel, |stream| {
                    assert_eq!(stream, [0x82; 16]);
                    Ok(())
                })
                .expect("host cancels prior paused stream");
            let _ = cancel_ack_tx.send(());
            let _ = transport.receive();
        });
        let opened = open_session(fixture1.open_params(token1, generation, Role::Control, false))
            .expect("open session");
        apply_presented_snapshot(opened.handle);
        set_capabilities(
            opened.handle,
            WorkstationCapabilities {
                files_download: true,
                file_cancel: true,
                ..Default::default()
            },
            false,
        )
        .unwrap();
        let tmp = temp_test_dir("nightjar-resume-refusal");
        let stage = tmp.join("paused.part");
        std::fs::File::create(&stage).unwrap();
        begin_direct_file(
            opened.handle,
            701,
            "download",
            10,
            20,
            1,
            20,
            5,
            &format_sha256_hex(&file.sha256),
            policy_revision,
            stage.to_str().unwrap(),
            "paused.bin",
        )
        .expect("begin download before refusal");
        wait_for_file_event(opened.handle, 701, "active");
        suspend_session(opened.handle).unwrap();
        fixture1.stop();
        reconnect_session(
            opened.handle,
            fixture2.port,
            token2,
            generation,
            "control",
            "1",
        )
        .expect("reattach for resume refusal");
        apply_presented_snapshot(opened.handle);
        begin_resume_file(opened.handle, 701).expect("begin resume");
        let failed = wait_for_file_event(opened.handle, 701, "failed");
        assert!(failed.message.unwrap_or_default().contains("denied"));
        assert!(
            surface_snapshot(opened.handle).unwrap().channels_live,
            "cancelling the prior paused stream keeps the live connection"
        );
        cancel_ack_rx
            .recv_timeout(Duration::from_secs(5))
            .expect("host acknowledged prior paused stream cancel");
        close_session(opened.handle, CloseReason::Disconnect).unwrap();
        fixture2.stop();
        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[test]
    fn cancelled_pending_reply_cancel_failure_surfaces_connection_lost() {
        let token = "android_work_cancelled_reply_loss";
        let generation = 97u64;
        let srv_tok = token.to_owned();
        let fixture = LoopbackFixture::spawn_scripted(token, generation, move |mut transport| {
            let raw = transport.receive().expect("RWBN kind 11");
            assert_eq!(&raw[..4], b"RWBN");
            let refused = transport.respond(|srv, raw, _send| -> Result<(), WorkChannelError> {
                let _verified = srv.receive(&srv_tok, generation, raw)?;
                Err(WorkChannelError::Denied)
            });
            assert!(refused.is_err());
            let _ = transport.receive();
        });
        let opened = open_session(fixture.open_params(token, generation, Role::Control, false))
            .expect("open session");
        apply_presented_snapshot(opened.handle);
        let capabilities = WorkstationCapabilities {
            files_download: true,
            file_cancel: true,
            ..Default::default()
        };
        set_capabilities(opened.handle, capabilities, false).unwrap();
        let tmp = temp_test_dir("nightjar-cancel-reply-loss");
        let stage = tmp.join("pending.part");
        std::fs::File::create(&stage).unwrap();
        let file = test_download_file(5, [0x33; 32]);
        begin_direct_file(
            opened.handle,
            801,
            "download",
            10,
            20,
            1,
            20,
            5,
            &format_sha256_hex(&file.sha256),
            7,
            stage.to_str().unwrap(),
            "pending.bin",
        )
        .expect("begin pending download");
        cancel_file(opened.handle, 801).expect("cancel pending download");
        // Simulate capability withdrawal while the cancelled negotiation is waiting for its reply.
        set_capabilities(
            opened.handle,
            WorkstationCapabilities {
                files_download: true,
                file_cancel: false,
                ..Default::default()
            },
            false,
        )
        .unwrap();
        let deadline = Instant::now() + Duration::from_secs(5);
        let mut lost = false;
        while Instant::now() < deadline {
            let poll = poll_session(opened.handle).unwrap();
            if poll.event == "connection_lost" {
                lost = true;
                break;
            }
            std::thread::sleep(Duration::from_millis(1));
        }
        assert!(
            lost,
            "failed cancellation of a pending reply must surface connection_lost"
        );
        let snapshot = surface_snapshot(opened.handle).unwrap();
        assert!(!snapshot.channels_live);
        assert_eq!(snapshot.phase, "detached");
        close_session(opened.handle, CloseReason::Disconnect).unwrap();
        fixture.stop();
        let _ = std::fs::remove_dir_all(&tmp);
    }
}
