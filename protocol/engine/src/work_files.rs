//! Private Work file transport for a single explicitly selected file.
//! A download stays in a caller-supplied exclusive staging handle until the
//! host authorizes publication. No path is derived from a clipboard name.

use crate::work_consent::{challenge, pin};
use nightjar_policy::workstation::{FrameStamp, Refusal, WorkSession, files::FileBinding};
use ring::digest::{Context, SHA256};
use rubylight_wire::work_clipboard::FileEntry;
use rubylight_wire::work_files::Channel;
#[doc(hidden)]
pub use rubylight_wire::work_files::Record;
pub use rubylight_wire::work_files::{Direction, Error, File, Invitation, MAX_CHUNK, Request};
use std::fs::File as Handle;
use std::io::{Read, Seek, SeekFrom, Write};
use std::sync::{Arc, Mutex, Weak};
use std::time::SystemTime;
use zeroize::Zeroizing;

/// The selected receiving object must be resolved locally. A display name
/// is never an object identity or a filesystem instruction.
pub fn reference(direction: Direction, entry: &FileEntry, destination: u64) -> Result<File, Error> {
    let file = File {
        direction,
        share: entry.share,
        source: entry.source,
        version: entry.version,
        destination,
        size: entry.size,
        sha256: entry.sha256,
    };
    file.validate()?;
    Ok(file)
}

fn denied(error: Refusal) -> Error {
    match error {
        Refusal::NotOwner => Error::Denied,
        Refusal::QueueFull => Error::Conflict,
        _ => Error::Stale,
    }
}

fn io(_: std::io::Error) -> Error {
    Error::Unavailable
}

struct Object {
    handle: Option<Handle>,
    modified: Option<SystemTime>,
    staged: bool,
}

impl Drop for Object {
    fn drop(&mut self) {
        // Arm cleanup only after checking a previously empty private
        // destination. Never truncate an upload or a rejected existing file.
        if self.staged
            && let Some(file) = &self.handle
        {
            let _ = file.set_len(0);
        }
    }
}

/// SHA-256 of data that arrives in pieces.
pub struct StreamingSha256(Context);

impl Default for StreamingSha256 {
    fn default() -> Self {
        Self(Context::new(&SHA256))
    }
}

impl StreamingSha256 {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn update(&mut self, data: &[u8]) {
        self.0.update(data);
    }

    pub fn finalize(self) -> [u8; 32] {
        let mut sha256 = [0; 32];
        sha256.copy_from_slice(self.0.finish().as_ref());
        sha256
    }
}

impl Object {
    fn verify(&mut self, length: u64) -> Result<&mut Handle, Error> {
        let handle = self.handle.as_mut().ok_or(Error::Stale)?;
        let metadata = handle.metadata().map_err(io)?;
        let modified = metadata.modified().map_err(io)?;
        if !metadata.is_file()
            || metadata.len() != length
            || self.modified.is_some_and(|stamp| stamp != modified)
        {
            return Err(Error::Conflict);
        }
        self.modified = Some(modified);
        Ok(handle)
    }

    fn digest(&mut self, file: File) -> Result<[u8; 32], Error> {
        let handle = self.verify(file.size)?;
        handle.rewind().map_err(io)?;
        let mut hash = StreamingSha256::new();
        let mut bytes = Zeroizing::new(vec![0; MAX_CHUNK]);
        let mut remaining = file.size;
        while remaining > 0 {
            let count = remaining.min(MAX_CHUNK as u64) as usize;
            handle.read_exact(&mut bytes[..count]).map_err(io)?;
            hash.update(&bytes[..count]);
            remaining -= count as u64;
        }
        self.verify(file.size)?.rewind().map_err(io)?;
        if hash.finalize() != file.sha256 {
            return Err(Error::Integrity);
        }
        Ok(file.sha256)
    }
}

/// An upload source handle whose metadata and full SHA-256 digest have already
/// been verified off the session lock. Passing it to [`Pending::new_verified_upload`]
/// re-checks file metadata (size and modification timestamp) under the session lock
/// without re-reading or re-hashing the file while holding a session mutex.
pub struct VerifiedUpload {
    handle: Handle,
    file: File,
    modified: SystemTime,
}

impl VerifiedUpload {
    /// Verifies `handle` against `file` (regular file, exact length, full SHA-256
    /// digest, and unchanged metadata across the read) without holding any session
    /// lock, then rewinds `handle` for transfer.
    pub fn prepare(file: File, handle: Handle) -> Result<Self, Error> {
        if file.direction != Direction::Upload {
            return Err(Error::Invalid);
        }
        file.validate()?;
        let mut object = Object {
            handle: Some(handle),
            modified: None,
            staged: false,
        };
        object.digest(file)?;
        let modified = object.modified.ok_or(Error::Conflict)?;
        let handle = object.handle.take().ok_or(Error::Stale)?;
        Ok(Self {
            handle,
            file,
            modified,
        })
    }

    /// The validated file descriptor metadata bound to this verified handle.
    pub fn file(&self) -> File {
        self.file
    }
}

/// Snapshot of a resumable upload handle extracted under a brief session lock so
/// full-file SHA-256 verification and prefix-hash reconstruction can run off-lock.
pub struct ResumeUploadProbe {
    handle: Handle,
    file: File,
    offset: u64,
    expected_modified: Option<SystemTime>,
}

/// Result of off-lock verification for resuming an upload without holding a
/// session mutex during full-file SHA-256 hashing.
pub struct VerifiedUploadResume {
    file: File,
    offset: u64,
    modified: SystemTime,
    prefix_hash: Context,
}

impl ResumeUploadProbe {
    /// Streams and verifies the entire upload handle against `file.sha256` off-lock,
    /// capturing the exact SHA-256 prefix context at `self.offset` so `Transfer::finish`
    /// can finalize without re-reading the file under a session lock.
    pub fn verify_off_lock(mut self) -> Result<VerifiedUploadResume, Error> {
        let metadata = self.handle.metadata().map_err(io)?;
        let modified = metadata.modified().map_err(io)?;
        if !metadata.is_file()
            || metadata.len() != self.file.size
            || self.offset > self.file.size
            || self
                .expected_modified
                .is_some_and(|stamp| stamp != modified)
        {
            return Err(Error::Conflict);
        }
        self.handle.rewind().map_err(io)?;
        let mut hash = Context::new(&SHA256);
        let mut prefix_hash = (self.offset == 0).then(|| hash.clone());
        let mut bytes = Zeroizing::new(vec![0; MAX_CHUNK]);
        let mut pos = 0u64;
        while pos < self.file.size {
            let mut step = (self.file.size - pos).min(MAX_CHUNK as u64);
            if pos < self.offset && pos + step > self.offset {
                step = self.offset - pos;
            }
            let count = step as usize;
            self.handle.read_exact(&mut bytes[..count]).map_err(io)?;
            hash.update(&bytes[..count]);
            pos += step;
            if pos == self.offset && prefix_hash.is_none() {
                prefix_hash = Some(hash.clone());
            }
        }
        let after = self.handle.metadata().map_err(io)?;
        let after_modified = after.modified().map_err(io)?;
        if !after.is_file() || after.len() != self.file.size || after_modified != modified {
            return Err(Error::Conflict);
        }
        let result = hash.finish();
        if result.as_ref() != self.file.sha256 {
            return Err(Error::Integrity);
        }
        Ok(VerifiedUploadResume {
            file: self.file,
            offset: self.offset,
            modified,
            prefix_hash: prefix_hash.ok_or(Error::Conflict)?,
        })
    }
}

/// One local consent for a new file or a reattached transfer. The host
/// must return a fresh invitation for this exact reference and offset.
pub struct Pending {
    transfer: Transfer,
    request: Request,
    resume: bool,
}

impl Pending {
    /// Uploads require an already approved, read-only source. Downloads
    /// require an empty private staging file with no other writers.
    pub fn new(
        session: &WorkSession,
        stamp: FrameStamp,
        file: File,
        handle: Handle,
    ) -> Result<Self, Error> {
        file.validate()?;
        let (binding, object) = session
            .begin_file(
                stamp,
                Mutex::new(Object {
                    handle: Some(handle),
                    modified: None,
                    staged: false,
                }),
            )
            .map_err(denied)?;
        Transfer {
            binding: Some(binding),
            object,
            channel: Weak::new(),
            file,
            offset: 0,
            outstanding: None,
            finishing: false,
            tls_paired: false,
            stream: None,
            upload_hash: (file.direction == Direction::Upload).then(|| (0, Context::new(&SHA256))),
            pending_upload_hash: None,
        }
        .negotiate(session, false)
    }

    /// Like [`Self::new`], for an upload whose full SHA-256 digest was already
    /// verified off the session lock via [`VerifiedUpload::prepare`]. Re-checks
    /// file size and modification time under the session lock without re-hashing.
    pub fn new_verified_upload(
        session: &WorkSession,
        stamp: FrameStamp,
        verified: VerifiedUpload,
    ) -> Result<Self, Error> {
        let VerifiedUpload {
            handle,
            file,
            modified,
        } = verified;
        if file.direction != Direction::Upload {
            return Err(Error::Invalid);
        }
        file.validate()?;
        let (binding, object) = session
            .begin_file(
                stamp,
                Mutex::new(Object {
                    handle: Some(handle),
                    modified: Some(modified),
                    staged: false,
                }),
            )
            .map_err(denied)?;
        Transfer {
            binding: Some(binding),
            object,
            channel: Weak::new(),
            file,
            offset: 0,
            outstanding: None,
            finishing: false,
            tls_paired: false,
            stream: None,
            upload_hash: Some((0, Context::new(&SHA256))),
            pending_upload_hash: None,
        }
        .negotiate_verified(session, false)
    }

    pub fn request(&self) -> Request {
        self.request
    }

    pub fn is_resume(&self) -> bool {
        self.resume
    }

    fn check_tls(
        &self,
        session: &WorkSession,
        tls: &rubylight_wire::work_bind::Client,
    ) -> Result<(), Error> {
        let stamp = self.transfer.binding()?.check(session).map_err(denied)?;
        if stamp.generation != tls.generation() {
            return Err(Error::Stale);
        }
        self.transfer.check_object(session)?;
        if !pin(session, stamp, tls) {
            return Err(Error::Stale);
        }
        Ok(())
    }

    /// Bind this local consent to the exact authenticated Work generation and
    /// produce the request bytes for the caller to send over TLS.
    pub fn negotiate(
        self,
        session: &WorkSession,
        tls: &mut rubylight_wire::work_bind::Client,
    ) -> Result<(Negotiation, [u8; rubylight_wire::work_bind::REQUEST_LEN]), Error> {
        if self.resume && !self.transfer.tls_paired {
            return Err(Error::Stale);
        }
        self.check_tls(session, tls)?;
        let (wire, bytes) = tls.begin_file(self.request, self.resume)?;
        Ok((
            Negotiation {
                pending: self,
                wire,
            },
            bytes,
        ))
    }

    /// Bind this local consent to the exact authenticated Work generation for a
    /// direct shared-folder transfer over `RWBN` kind `11` (`DIRECT_FILE_KIND`)
    /// without a prior clipboard offer. Sets `tls_paired = true` upon acceptance
    /// so a subsequent disconnect can resume over `RWBN` kind `8` via [`Self::negotiate`].
    pub fn negotiate_direct(
        self,
        session: &WorkSession,
        tls: &mut rubylight_wire::work_bind::Client,
        policy_revision: u64,
    ) -> Result<(Negotiation, [u8; rubylight_wire::work_bind::REQUEST_LEN]), Error> {
        if self.resume {
            return Err(Error::Invalid);
        }
        self.check_tls(session, tls)?;
        let (wire, bytes) = tls.begin_direct_file(self.request, policy_revision)?;
        Ok((
            Negotiation {
                pending: self,
                wire,
            },
            bytes,
        ))
    }

    pub fn accept(
        self,
        session: &WorkSession,
        attachment: &str,
        invite: Invitation,
    ) -> Result<Transfer, Error> {
        if self.transfer.tls_paired {
            return Err(Error::Stale);
        }
        self.install(session, attachment, invite)
    }

    pub(crate) fn install_paired(
        mut self,
        session: &WorkSession,
        tls: &rubylight_wire::work_bind::Client,
        invite: Invitation,
    ) -> Result<Transfer, Error> {
        self.check_tls(session, tls)?;
        self.transfer.tls_paired = true;
        self.install(session, tls.attachment(), invite)
    }

    fn install(
        mut self,
        session: &WorkSession,
        attachment: &str,
        invite: Invitation,
    ) -> Result<Transfer, Error> {
        let stamp = self.transfer.binding()?.check(session).map_err(denied)?;
        let channel = invite.accept(attachment, stamp.generation, self.request)?;
        self.transfer.check_object(session)?;
        self.transfer.stream = self.transfer.tls_paired.then(|| channel.stream_id());
        self.transfer.channel = self
            .transfer
            .binding()?
            .retain_channel(session, Mutex::new(channel))
            .map_err(denied)?;
        Ok(self.transfer)
    }
}

/// One outstanding TLS file negotiation retaining the local consent and the
/// authenticated wire request until the matching reply is consumed. Keep it
/// private: it cannot be cloned or formatted.
pub struct Negotiation {
    pending: Pending,
    wire: rubylight_wire::work_bind::Pending,
}

impl Negotiation {
    /// Authenticate the host outcome separately from local consent. If local
    /// validation subsequently fails the caller can retire the exact stream
    /// allocated by the host without installing a file channel.
    pub(crate) fn authenticate(
        self,
        tls: &mut rubylight_wire::work_bind::Client,
        response: &[u8],
    ) -> Result<(Pending, Invitation), rubylight_wire::work_bind::Error> {
        use rubylight_wire::work_bind::{Error, Invitation};
        match tls.finish(self.wire, response)? {
            Invitation::File(invite) => Ok((self.pending, invite)),
            _ => Err(Error::Invalid),
        }
    }

    /// Authenticate a reply after cancellation without touching the file
    /// again. A refusal created no remote job and needs no cancellation.
    pub(crate) fn cancelled_stream(
        self,
        tls: &mut rubylight_wire::work_bind::Client,
        response: &[u8],
    ) -> Result<Option<[u8; 16]>, rubylight_wire::work_bind::Error> {
        use rubylight_wire::work_bind::Error;
        match self.authenticate(tls, response) {
            Ok((_, invite)) => Ok(Some(invite.stream_id())),
            Err(Error::Denied) => Ok(None),
            Err(err) => Err(err),
        }
    }

    /// Validate local consent and generation again, then consume the matching
    /// TLS reply and install the authenticated file channel.
    pub fn accept(
        self,
        session: &WorkSession,
        tls: &mut rubylight_wire::work_bind::Client,
        response: &[u8],
    ) -> Result<Transfer, Error> {
        let (pending, invite) = self.authenticate(tls, response)?;
        pending.install_paired(session, tls, invite)
    }
}

/// Offsets advance only after an entire download chunk is staged, or a
/// matching authenticated upload acknowledgement is received.
pub struct Transfer {
    binding: Option<FileBinding>,
    object: Weak<Mutex<Object>>,
    channel: Weak<Mutex<Channel>>,
    file: File,
    offset: u64,
    outstanding: Option<u64>,
    finishing: bool,
    tls_paired: bool,
    // Pausing drops the channel keys. Keep only the opaque public id for
    // explicit cancellation on a fresh attachment of the same controller.
    stream: Option<[u8; 16]>,
    upload_hash: Option<(u64, Context)>,
    pending_upload_hash: Option<(u64, Context)>,
}

impl Transfer {
    /// Ephemeral binding id for cancelling a paused transfer. Only an
    /// authenticated controller can request cancellation from the host.
    pub fn paired_stream(&self) -> Option<[u8; 16]> {
        self.stream
    }

    pub fn offset(&self) -> u64 {
        self.offset
    }

    /// Clones the pinned upload file handle under a brief O(1) lock so callers
    /// can verify its full SHA-256 digest off-lock before calling
    /// [`Self::resume_verified`]. Returns `Ok(None)` for downloads.
    pub fn prepare_resume_upload(&self) -> Result<Option<ResumeUploadProbe>, Error> {
        if self.file.direction != Direction::Upload {
            return Ok(None);
        }
        let slot = self.object.upgrade().ok_or(Error::Stale)?;
        let object = slot.lock().map_err(|_| Error::Unavailable)?;
        let handle = object
            .handle
            .as_ref()
            .ok_or(Error::Stale)?
            .try_clone()
            .map_err(io)?;
        Ok(Some(ResumeUploadProbe {
            handle,
            file: self.file,
            offset: self.offset,
            expected_modified: object.modified,
        }))
    }

    fn binding(&self) -> Result<&FileBinding, Error> {
        self.binding.as_ref().ok_or(Error::Stale)
    }

    /// Reject a delayed callback on a detached session without disrupting
    /// its private file. Once actual I/O begins, any error is terminal.
    /// Drop both the traffic keys and the staging handle immediately.
    fn process<T>(
        &mut self,
        session: &WorkSession,
        operation: impl FnOnce(&mut Self) -> Result<T, Error>,
    ) -> Result<T, Error> {
        self.channel(session)?;
        let result = operation(self);
        if result.is_err() {
            self.binding = None;
        }
        result
    }

    fn object(&self, session: &WorkSession) -> Result<Arc<Mutex<Object>>, Error> {
        self.binding()?.check(session).map_err(denied)?;
        self.object.upgrade().ok_or(Error::Stale)
    }

    fn check_object(&self, session: &WorkSession) -> Result<(), Error> {
        let len = match self.file.direction {
            Direction::Upload => self.file.size,
            Direction::Download => self.offset,
        };
        self.object(session)?
            .lock()
            .map_err(|_| Error::Unavailable)?
            .verify(len)?;
        Ok(())
    }

    fn negotiate(self, session: &WorkSession, resume: bool) -> Result<Pending, Error> {
        self.check_object(session)?;
        if self.file.direction == Direction::Upload {
            // Verify the exact selected object before sending any bytes,
            // including on a fresh rebind after disconnection.
            self.object(session)?
                .lock()
                .map_err(|_| Error::Unavailable)?
                .digest(self.file)?;
        }
        self.finish_negotiate(resume)
    }

    fn negotiate_verified(self, session: &WorkSession, resume: bool) -> Result<Pending, Error> {
        // Re-check file size and mtime against the off-lock VerifiedUpload snapshot.
        self.check_object(session)?;
        self.finish_negotiate(resume)
    }

    fn finish_negotiate(self, resume: bool) -> Result<Pending, Error> {
        let challenge = challenge().ok_or(Error::Unavailable)?;
        let request = Request {
            challenge,
            file: self.file,
            offset: self.offset,
        };
        request.validate()?;
        Ok(Pending {
            transfer: self,
            request,
            resume,
        })
    }

    /// Requires a clean disconnect followed by explicit fresh consent on
    /// this same Work session. A pending upload is re-read from its last
    /// acknowledged offset. The host authenticates the retry independently.
    pub fn resume(mut self, session: &WorkSession, stamp: FrameStamp) -> Result<Pending, Error> {
        self.binding
            .as_mut()
            .ok_or(Error::Stale)?
            .resume(session, stamp)
            .map_err(denied)?;
        self.outstanding = None;
        self.pending_upload_hash = None;
        self.finishing = false;
        self.negotiate(session, true)
    }

    /// Like [`Self::resume`], accepting an upload digest already verified off-lock
    /// via [`Self::prepare_resume_upload`] and [`ResumeUploadProbe::verify_off_lock`].
    /// Re-verifies file size and modification timestamp in O(1) under the session lock.
    pub fn resume_verified(
        mut self,
        session: &WorkSession,
        stamp: FrameStamp,
        verified: Option<VerifiedUploadResume>,
    ) -> Result<Pending, Error> {
        self.binding
            .as_mut()
            .ok_or(Error::Stale)?
            .resume(session, stamp)
            .map_err(denied)?;
        self.outstanding = None;
        self.pending_upload_hash = None;
        self.finishing = false;
        if self.file.direction == Direction::Upload {
            let verified = verified.ok_or(Error::Invalid)?;
            if verified.file != self.file || verified.offset != self.offset {
                return Err(Error::Conflict);
            }
            {
                let slot = self.object(session)?;
                let mut object = slot.lock().map_err(|_| Error::Unavailable)?;
                object.verify(self.file.size)?;
                if object.modified != Some(verified.modified) {
                    return Err(Error::Conflict);
                }
            }
            self.upload_hash = Some((self.offset, verified.prefix_hash));
            self.negotiate_verified(session, true)
        } else {
            self.negotiate(session, true)
        }
    }

    fn channel(&self, session: &WorkSession) -> Result<Arc<Mutex<Channel>>, Error> {
        self.binding()?.check(session).map_err(denied)?;
        self.channel.upgrade().ok_or(Error::Stale)
    }

    fn seal(&self, session: &WorkSession, record: &Record) -> Result<Vec<u8>, Error> {
        self.channel(session)?
            .lock()
            .map_err(|_| Error::Unavailable)?
            .seal(record)
    }

    fn open(&self, session: &WorkSession, bytes: &[u8]) -> Result<Record, Error> {
        self.channel(session)?
            .lock()
            .map_err(|_| Error::Unavailable)?
            .open(bytes)
    }

    fn chunk_len(&self, direction: Direction) -> Result<usize, Error> {
        if self.file.direction != direction {
            return Err(Error::Denied);
        }
        if self.finishing || self.outstanding.is_some() || self.offset >= self.file.size {
            return Err(Error::Conflict);
        }
        Ok((self.file.size - self.offset).min(MAX_CHUNK as u64) as usize)
    }

    /// Read at most one chunk from a known file. Never fetch the next chunk
    /// while the fate of the previous one is unknown.
    pub fn upload(&mut self, session: &WorkSession) -> Result<Vec<u8>, Error> {
        let count = self.chunk_len(Direction::Upload)?;
        self.process(session, |transfer| {
            let mut bytes = Zeroizing::new(vec![0; count]);
            {
                let slot = transfer.object(session)?;
                let mut object = slot.lock().map_err(|_| Error::Unavailable)?;
                let handle = object.verify(transfer.file.size)?;
                handle.seek(SeekFrom::Start(transfer.offset)).map_err(io)?;
                handle.read_exact(&mut bytes).map_err(io)?;
                object.verify(transfer.file.size)?;
            }
            let next_hash = transfer
                .upload_hash
                .as_ref()
                .filter(|(hashed, _)| *hashed == transfer.offset)
                .map(|(_, ctx)| {
                    let mut updated = ctx.clone();
                    updated.update(&bytes);
                    (transfer.offset + count as u64, updated)
                });
            let record = transfer.seal(
                session,
                &Record::Data {
                    offset: transfer.offset,
                    bytes,
                },
            )?;
            transfer.outstanding = Some(transfer.offset + count as u64);
            transfer.pending_upload_hash = next_hash;
            Ok(record)
        })
    }

    pub fn acknowledge(&mut self, session: &WorkSession, record: &[u8]) -> Result<(), Error> {
        let expected = self.outstanding.ok_or(Error::Conflict)?;
        self.process(session, |transfer| {
            let Record::Ack { offset } = transfer.open(session, record)? else {
                return Err(Error::Invalid);
            };
            if expected != offset {
                return Err(Error::Stale);
            }
            transfer.check_object(session)?;
            transfer.offset = offset;
            transfer.outstanding = None;
            if let Some(next) = transfer.pending_upload_hash.take()
                && next.0 == offset
            {
                transfer.upload_hash = Some(next);
            }
            Ok(())
        })
    }

    /// Authenticate and stage exactly the next chunk. The caller must send
    /// this acknowledgement on the original attachment.
    pub fn download(&mut self, session: &WorkSession, record: &[u8]) -> Result<Vec<u8>, Error> {
        let count = self.chunk_len(Direction::Download)?;
        self.process(session, |transfer| {
            let Record::Data { offset, bytes } = transfer.open(session, record)? else {
                return Err(Error::Invalid);
            };
            if offset != transfer.offset || bytes.len() != count {
                return Err(Error::Stale);
            }
            let next = offset + count as u64;
            {
                let slot = transfer.object(session)?;
                let mut object = slot.lock().map_err(|_| Error::Unavailable)?;
                object.verify(offset)?;
                object.staged = true;
                let handle = object.handle.as_mut().ok_or(Error::Stale)?;
                handle.seek(SeekFrom::Start(offset)).map_err(io)?;
                handle.write_all(&bytes).map_err(io)?;
                handle.flush().map_err(io)?;
                object.modified = None;
                object.verify(next)?;
            }
            transfer.offset = next;
            transfer.seal(session, &Record::Ack { offset: next })
        })
    }

    /// Check actual bytes even for empty transfers. Keep the handle private
    /// until the host has separately checked its grant and worker identity.
    pub fn finish(&mut self, session: &WorkSession) -> Result<Vec<u8>, Error> {
        if self.finishing || self.outstanding.is_some() || self.offset != self.file.size {
            return Err(Error::Conflict);
        }
        self.process(session, |transfer| {
            let slot = transfer.object(session)?;
            let mut object = slot.lock().map_err(|_| Error::Unavailable)?;
            let sha256 = if transfer.file.direction == Direction::Download {
                object.verify(transfer.file.size)?.sync_all().map_err(io)?;
                object.digest(transfer.file)?
            } else {
                object.verify(transfer.file.size)?;
                if let Some((hashed, ctx)) = transfer.upload_hash.take()
                    && hashed == transfer.file.size
                {
                    let result = ctx.finish();
                    if result.as_ref() != transfer.file.sha256 {
                        return Err(Error::Integrity);
                    }
                    transfer.file.sha256
                } else {
                    object.digest(transfer.file)?
                }
            };
            let record = transfer.seal(session, &Record::Finish { sha256 })?;
            transfer.finishing = true;
            Ok(record)
        })
    }

    /// The only path exposing a downloaded handle. For uploads, the
    /// confirmation reports success and the source is closed.
    pub fn commit(
        self,
        session: &WorkSession,
        confirmation: &[u8],
    ) -> Result<Option<Handle>, Error> {
        if !self.finishing {
            return Err(Error::Conflict);
        }
        let sha256 = match self.open(session, confirmation)? {
            Record::Commit { sha256 } => sha256,
            Record::PublicationFailed { sha256 } if self.file.direction == Direction::Upload => {
                return Err(if self.file.sha256 == sha256 {
                    Error::Publication
                } else {
                    Error::Integrity
                });
            }
            _ => return Err(Error::Invalid),
        };
        if self.file.sha256 != sha256 {
            return Err(Error::Integrity);
        }
        if self.file.direction == Direction::Upload {
            return Ok(None);
        }
        let slot = self.object(session)?;
        let mut object = slot.lock().map_err(|_| Error::Unavailable)?;
        object.digest(self.file)?;
        self.binding()?.check(session).map_err(denied)?;
        Ok(object.handle.take())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::work_consent::fixtures::{attach, presented};
    use nightjar_policy::workstation::Role;
    use ring::digest::digest;

    #[test]
    fn verified_upload_validates_digest_and_detects_post_prepare_mutation() {
        let tmp =
            std::env::temp_dir().join(format!("nightjar-work-files-h9-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&tmp);
        std::fs::create_dir_all(&tmp).unwrap();
        let path = tmp.join("upload.bin");
        let payload = b"off-lock-verified-upload-payload";
        std::fs::write(&path, payload).unwrap();
        let sha: [u8; 32] = digest(&SHA256, payload).as_ref().try_into().unwrap();
        let file = File {
            direction: Direction::Upload,
            share: 3,
            source: 11,
            version: 1,
            destination: 12,
            size: payload.len() as u64,
            sha256: sha,
        };

        // 1. Mismatched SHA-256 fails cleanly during off-lock prepare().
        let mut bad_file = file;
        bad_file.sha256[0] ^= 0xFF;
        let handle = Handle::open(&path).unwrap();
        assert_eq!(
            VerifiedUpload::prepare(bad_file, handle).err(),
            Some(Error::Integrity)
        );

        // 2. Wrong size fails with Conflict during off-lock prepare().
        let mut wrong_size = file;
        wrong_size.size += 1;
        let handle = Handle::open(&path).unwrap();
        assert_eq!(
            VerifiedUpload::prepare(wrong_size, handle).err(),
            Some(Error::Conflict)
        );

        // 3. Matching file succeeds and creates a Pending request via new_verified_upload().
        let handle = Handle::open(&path).unwrap();
        let verified = VerifiedUpload::prepare(file, handle).expect("prepare matching upload");
        assert!(verified.file() == file);
        let (session, stamp) = presented(1, Role::Control, 1);
        let pending = Pending::new_verified_upload(&session, stamp, verified)
            .expect("new_verified_upload accepts intact verified handle");
        assert!(pending.request().file == file);
        assert_eq!(pending.request().offset, 0);

        // 4. Mutating the file size between prepare() and new_verified_upload() fails with Conflict.
        let path2 = tmp.join("mutated.bin");
        std::fs::write(&path2, payload).unwrap();
        let handle2 = Handle::open(&path2).unwrap();
        let verified2 = VerifiedUpload::prepare(file, handle2).expect("prepare before mutation");
        std::fs::write(&path2, b"changed-length-after-prepare!").unwrap();
        let (session2, stamp2) = presented(1, Role::Control, 1);
        assert_eq!(
            Pending::new_verified_upload(&session2, stamp2, verified2).err(),
            Some(Error::Conflict)
        );

        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[test]
    fn resume_verified_and_incremental_upload_finish_work_off_lock() {
        let tmp = std::env::temp_dir().join(format!(
            "nightjar-work-files-h9-resume-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&tmp);
        std::fs::create_dir_all(&tmp).unwrap();
        let path = tmp.join("resume.bin");
        let payload: Vec<u8> = (0..(MAX_CHUNK + 123)).map(|i| (i % 251) as u8).collect();
        std::fs::write(&path, &payload).unwrap();
        let sha: [u8; 32] = digest(&SHA256, &payload).as_ref().try_into().unwrap();
        let file = File {
            direction: Direction::Upload,
            share: 4,
            source: 21,
            version: 1,
            destination: 22,
            size: payload.len() as u64,
            sha256: sha,
        };

        let (mut session, stamp) = presented(1, Role::Control, 1);
        let verified = VerifiedUpload::prepare(file, Handle::open(&path).unwrap()).unwrap();
        let pending = Pending::new_verified_upload(&session, stamp, verified).unwrap();
        let req = pending.request();
        let mut secret1 = [0x42u8; 32];
        let (mut host_ch, invite) =
            Channel::pair(&mut secret1, [0x11u8; 16], "att", stamp.generation, req).unwrap();
        let mut transfer = pending.accept(&session, "att", invite).unwrap();

        // Upload and acknowledge first chunk, leaving second chunk pending.
        let chunk1 = transfer.upload(&session).unwrap();
        let Record::Data { offset, bytes } = host_ch.open(&chunk1).unwrap() else {
            panic!("expected Data record");
        };
        assert_eq!(offset, 0);
        assert_eq!(bytes.as_slice(), &payload[..MAX_CHUNK]);
        let ack1 = host_ch
            .seal(&Record::Ack {
                offset: MAX_CHUNK as u64,
            })
            .unwrap();
        transfer.acknowledge(&session, &ack1).unwrap();
        assert_eq!(transfer.offset(), MAX_CHUNK as u64);

        // Clean disconnect pauses the file binding; reattach on generation 2.
        session.disconnect();
        let stamp2 = attach(&mut session, 1, Role::Control, 2);
        session.accept_frame(stamp2).unwrap();

        // Prepare resume probe under lock while paused, verify full digest & prefix hash OFF lock!
        let probe = transfer
            .prepare_resume_upload()
            .unwrap()
            .expect("upload probe");
        let verified_resume = probe.verify_off_lock().expect("off-lock resume verify");
        let pending2 = transfer
            .resume_verified(&session, stamp2, Some(verified_resume))
            .expect("resume_verified succeeds in O(1)");
        assert_eq!(pending2.request().offset, MAX_CHUNK as u64);

        let mut secret2 = [0x43u8; 32];
        let (mut host_ch2, invite2) = Channel::pair(
            &mut secret2,
            [0x12u8; 16],
            "att",
            stamp2.generation,
            pending2.request(),
        )
        .unwrap();
        let mut transfer2 = pending2.accept(&session, "att", invite2).unwrap();

        // Upload and acknowledge final chunk; finish() uses incremental prefix+tail SHA-256!
        let chunk2 = transfer2.upload(&session).unwrap();
        let Record::Data {
            offset: off2,
            bytes: b2,
        } = host_ch2.open(&chunk2).unwrap()
        else {
            panic!("expected second Data record");
        };
        assert_eq!(off2, MAX_CHUNK as u64);
        assert_eq!(b2.as_slice(), &payload[MAX_CHUNK..]);
        let ack2 = host_ch2
            .seal(&Record::Ack {
                offset: payload.len() as u64,
            })
            .unwrap();
        transfer2.acknowledge(&session, &ack2).unwrap();

        let finish_rec = transfer2.finish(&session).expect("incremental finish");
        let Record::Finish { sha256: fin_sha } = host_ch2.open(&finish_rec).unwrap() else {
            panic!("expected Finish record");
        };
        assert_eq!(fin_sha, sha);

        let _ = std::fs::remove_dir_all(&tmp);
    }
}
