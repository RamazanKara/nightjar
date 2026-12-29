//! Keep profile edits responsive while an SDK drains or flushes its identity.

use super::*;
use io::Write as _;

pub(super) fn lock_file(root: &Path, id: &str) -> Result<fs::File, &'static str> {
    // Keep the lock outside the directory being deleted. Never unlink the lock
    // while a second instance might already have opened the same file.
    fs::File::options()
        .create(true)
        .read(true) // Windows cannot lock an append-only handle.
        .append(true)
        .open(root.join(format!("{id}.lock")))
        .map_err(|_| messages::LOCK)
}

pub(super) fn lease(root: &Path, id: &str) -> Result<fs::File, &'static str> {
    let file = lock_file(root, id)?;
    file.try_lock().map_err(|_| messages::IN_USE)?;
    Ok(file)
}

// Keep access to an active membership independent of our ability to prove
// ownership for destructive cleanup. A pending removal must use only the
// generation already committed by its requester.
pub(super) struct Lease {
    _file: fs::File,
    #[cfg_attr(target_os = "tvos", allow(dead_code))]
    generation: Option<String>,
}

impl Lease {
    #[cfg_attr(target_os = "tvos", allow(dead_code))]
    pub(super) fn new(file: fs::File, dir: &Path, removing: bool) -> Self {
        #[cfg(target_os = "tvos")]
        {
            let _ = (dir, removing);
            Self {
                _file: file,
                generation: None,
            }
        }
        #[cfg(not(target_os = "tvos"))]
        {
            Self {
                _file: file,
                generation: if removing { None } else { bind_node(dir).ok() },
            }
        }
    }

    // tvOS cleanup recognises credentials by content and verifies markers
    // without creating a new witness on an unverified node.
    #[cfg(any(target_os = "tvos", test))]
    pub(super) fn keychain(file: fs::File) -> Self {
        Self {
            _file: file,
            generation: None,
        }
    }
}

const OWNER: &str = ".rubylight-node";
const PREFIX: &str = "rubylight-node-v1-";

fn node_token(dir: &Path) -> io::Result<Option<String>> {
    match dir.symlink_metadata() {
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
        Ok(meta) if meta.is_dir() => {}
        Ok(_) => return Err(io::ErrorKind::InvalidData.into()),
        Err(e) => return Err(e),
    }
    let path = dir.join(OWNER);
    let meta = match path.symlink_metadata() {
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
        result => result?,
    };
    if !meta.is_file() || meta.len() != (PREFIX.len() + 32) as u64 {
        return Err(io::ErrorKind::InvalidData.into());
    }
    let token = fs::read_to_string(path)?;
    if !token
        .strip_prefix(PREFIX)
        .is_some_and(|s| s.len() == 32 && s.bytes().all(|b| b.is_ascii_hexdigit()))
    {
        return Err(io::ErrorKind::InvalidData.into());
    }
    Ok(Some(token))
}

// Check both directories and the token file itself. A restored backup can
// replace one or all three while preserving the original token bytes. Only
// the token's write time is stable while the SDK updates the node.
#[cfg(unix)]
fn entry_id(path: &Path, directory: bool) -> io::Result<String> {
    use std::os::unix::fs::MetadataExt;
    let meta = path.symlink_metadata()?;
    if directory && !meta.is_dir() || !directory && !meta.is_file() {
        return Err(io::ErrorKind::InvalidData.into());
    }
    let id = format!("{:x}-{:x}", meta.dev(), meta.ino());
    Ok(if directory {
        id
    } else {
        format!("{id}-{:x}-{:x}", meta.mtime(), meta.mtime_nsec())
    })
}

#[cfg(target_os = "windows")]
fn entry_id(path: &Path, directory: bool) -> io::Result<String> {
    use std::os::windows::{
        fs::OpenOptionsExt,
        io::{AsRawHandle, RawHandle},
    };
    #[repr(C)]
    #[derive(Default)]
    struct Information {
        attributes: u32,
        created: [u32; 2],
        accessed: [u32; 2],
        written: [u32; 2],
        volume: u32,
        size: [u32; 2],
        links: u32,
        index: [u32; 2],
    }
    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn GetFileInformationByHandle(file: RawHandle, info: *mut Information) -> i32;
    }
    // FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT.
    let file = fs::File::options()
        .access_mode(0)
        .custom_flags(0x0220_0000)
        .open(path)?;
    let mut info = Information::default();
    // SAFETY: the live handle and writable BY_HANDLE_FILE_INFORMATION
    // have the lifetime and layout required for this synchronous query.
    if unsafe { GetFileInformationByHandle(file.as_raw_handle(), &mut info) } == 0 {
        return Err(io::Error::last_os_error());
    }
    // Reject reparse points (including junctions) and unexpected file types.
    let attributes = if directory { 0x10 } else { 0 };
    if info.attributes & 0x410 != attributes || info.index == [0; 2] {
        return Err(io::ErrorKind::InvalidData.into());
    }
    let id = format!("{:x}-{:x}{:08x}", info.volume, info.index[0], info.index[1]);
    Ok(if directory {
        id
    } else {
        format!("{id}-{:x}{:08x}", info.written[1], info.written[0])
    })
}

#[cfg(not(any(unix, target_os = "windows")))]
fn entry_id(_: &Path, _: bool) -> io::Result<String> {
    Err(io::ErrorKind::Unsupported.into())
}

#[cfg(not(target_os = "tvos"))]
pub(super) fn prepare_fresh_node(dir: &Path) -> io::Result<()> {
    let node = dir.join("node");
    for entry in fs::read_dir(&node)? {
        if entry?.file_name() != OWNER {
            return Err(io::ErrorKind::AlreadyExists.into());
        }
    }
    // Completing a new enrollment in the same directories must invalidate
    // every request made before an interrupted first save or removal.
    if node_token(&node)?.is_some() {
        fs::remove_file(node.join(OWNER))?;
    }
    Ok(())
}

fn generation(dir: &Path) -> io::Result<String> {
    let node = dir.join("node");
    let parent = entry_id(dir, true)?;
    let id = entry_id(&node, true)?;
    let proof = entry_id(&node.join(OWNER), false)?;
    let token = node_token(&node)?.ok_or(io::ErrorKind::InvalidData)?;
    // Keep volume and file identifiers local. The persisted marker and cache
    // use the same fixed-size token format on every platform.
    let digest = crypto::sha256(&[
        parent.as_bytes(),
        b"/",
        id.as_bytes(),
        b"/",
        proof.as_bytes(),
        b"/",
        token.as_bytes(),
    ]);
    let value = u128::from_be_bytes(digest[..16].try_into().unwrap());
    Ok(format!("{PREFIX}{value:032x}"))
}

fn bind_node(dir: &Path) -> io::Result<String> {
    let node = dir.join("node");
    if node_token(&node)?.is_none() {
        let token = format!("{PREFIX}{:032x}", u128::from_ne_bytes(crypto::random()));
        publish_new(dir, &node.join(OWNER), |file| {
            file.write_all(token.as_bytes())
        })?;
    }
    generation(dir)
}

// A cache carries both halves of its proof. A rename can move them together,
// so bind the witness to the registry and selector outside that generation.
// File-backed removals already verify the selector in the removal record.
fn cache_binding(dir: &Path, generation: &str) -> io::Result<String> {
    let root = entry_id(dir.parent().ok_or(io::ErrorKind::InvalidInput)?, true)?;
    let selector = dir.file_name().ok_or(io::ErrorKind::InvalidInput)?;
    let digest = crypto::sha256(&[
        root.as_bytes(),
        b"/",
        selector.as_encoded_bytes(),
        b"/",
        generation.as_bytes(),
    ]);
    let value = u128::from_be_bytes(digest[..16].try_into().unwrap());
    Ok(format!("{PREFIX}{value:032x}"))
}

#[cfg(any(target_os = "tvos", test))]
pub(super) fn verified_node(dir: &Path) -> bool {
    let Some(expected) = node_token(dir).ok().flatten() else {
        return false;
    };
    let Ok(generation) = generation(dir) else {
        return false;
    };
    cache_binding(dir, &generation).is_ok_and(|current| current == expected)
}

#[cfg(any(target_os = "tvos", test))]
fn remove_tree(path: &Path) -> io::Result<()> {
    let meta = match path.symlink_metadata() {
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(()),
        result => result?,
    };
    if meta.is_dir() {
        for entry in fs::read_dir(path)? {
            remove_tree(&entry?.path())?;
        }
        fs::remove_dir(path)
    } else {
        match fs::remove_file(path) {
            Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(()),
            result => result,
        }
    }
}

// An empty or absent node can be bound safely. A non-empty node is bound only
// when its existing proof already matches; damaged or missing markers are no
// proof and are never repaired over unknown contents.
#[cfg(any(target_os = "tvos", test))]
pub(super) fn bind_cache(dir: &Path) -> io::Result<()> {
    match dir.symlink_metadata() {
        Ok(meta) if meta.is_dir() => {}
        Ok(_) => return Ok(()),
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(()),
        Err(e) => return Err(e),
    }
    if verified_node(dir) {
        return Ok(());
    }
    let node = dir.join("node");
    let fresh = match node.symlink_metadata() {
        Err(e) if e.kind() == io::ErrorKind::NotFound => {
            private_dir(dir)?;
            private_dir(&node)?;
            true
        }
        Ok(meta) if meta.is_dir() => fs::read_dir(&node)?.next().transpose()?.is_none(),
        Ok(_) => return Ok(()),
        Err(e) => return Err(e),
    };
    if !fresh {
        return Ok(());
    }
    let previous = match node_token(dir) {
        Ok(previous) => previous,
        Err(_) => return Ok(()),
    };
    let owner = dir.join(OWNER);
    let generation = cache_binding(dir, &bind_node(dir)?)?;
    if previous.as_deref() == Some(&generation) {
        return Ok(());
    }
    if previous.is_some() {
        return staged_write(
            dir,
            |file| file.write_all(generation.as_bytes()),
            |scratch| fs::rename(scratch, owner),
        );
    }
    publish_new(dir, &owner, |file| file.write_all(generation.as_bytes()))
}

#[cfg(any(target_os = "tvos", test))]
pub(super) fn clear_verified_cache(dir: &Path) -> io::Result<bool> {
    match dir.symlink_metadata() {
        Ok(meta) if meta.is_dir() => {}
        Ok(_) => return Ok(false),
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(false),
        Err(e) => return Err(e),
    }
    if !verified_node(dir) {
        return Ok(false);
    }
    let node = dir.join("node");
    for entry in fs::read_dir(&node)? {
        let entry = entry?;
        if entry.file_name() == OWNER {
            continue;
        }
        remove_tree(&entry.path())?;
    }
    fs::remove_file(node.join(OWNER))?;
    fs::remove_dir(&node)?;
    match fs::remove_file(dir.join(OWNER)) {
        Err(e) if e.kind() != io::ErrorKind::NotFound => return Err(e),
        _ => {}
    }
    let _ = fs::remove_dir(dir);
    Ok(true)
}

#[cfg(any(target_os = "tvos", test))]
pub(super) fn reset_cache(dir: &Path) -> io::Result<()> {
    clear_verified_cache(dir).map(|_| ())
}

// Keep the proof until every provider entry is gone. A locked SDK file
// must leave enough evidence to retry safely after a restart.
#[cfg(not(target_os = "tvos"))]
fn clear_bound_node(node: &Path) -> io::Result<()> {
    for entry in fs::read_dir(node)? {
        let entry = entry?;
        if entry.file_name() == OWNER {
            continue;
        }
        if entry.file_type()?.is_dir() {
            fs::remove_dir_all(entry.path())?;
        } else {
            fs::remove_file(entry.path())?;
        }
    }
    fs::remove_file(node.join(OWNER))?;
    fs::remove_dir(node)
}

#[cfg(not(target_os = "tvos"))]
fn erase_files(dir: &Path, marker: Option<PathBuf>, expected: Option<&str>) -> io::Result<()> {
    match dir.symlink_metadata() {
        Err(e) if marker.is_none() && e.kind() == io::ErrorKind::NotFound => return Ok(()),
        Ok(meta) if meta.is_dir() => (),
        _ => return Err(io::ErrorKind::InvalidData.into()),
    }
    let node = dir.join("node");
    let mut remove_owner = marker.is_none() && expected.is_some();
    match node.symlink_metadata() {
        Err(e) if e.kind() == io::ErrorKind::NotFound => (),
        Ok(meta) if meta.is_dir() => {
            let current = || {
                let value = generation(dir)?;
                if marker.is_none() {
                    cache_binding(dir, &value)
                } else {
                    Ok(value)
                }
            };
            if let Some(expected) = expected
                && current().as_deref().ok() == Some(expected)
            {
                // Older file-backed enrollments can still have a second copy
                // of the token beside the node. Only clear a matching pair.
                if marker.is_some()
                    && let Ok(Some(token)) = node_token(dir)
                {
                    remove_owner = node_token(&node)?.as_ref() == Some(&token);
                }
                clear_bound_node(&node)?;
            } else {
                // Older pending removals have no ownership evidence. They
                // can finish if the directory is already empty or absent.
                fs::remove_dir(&node)?;
            }
        }
        _ => return Err(io::ErrorKind::InvalidData.into()),
    }
    if remove_owner {
        fs::remove_file(dir.join(OWNER))?;
    }
    if let Some(marker) = marker {
        fs::remove_file(marker)?;
    }
    let _ = fs::remove_dir(dir);
    Ok(())
}

impl Profile {
    fn can_start(&self) -> bool {
        self.ready
            && self._lease.is_some()
            && !self.config.stop.load(Ordering::Acquire)
            && !self.removing.load(Ordering::Acquire)
    }

    // A profile restored without its lease only reports why it is unavailable.
    pub(super) fn check_lease(&self) -> Result<(), &'static str> {
        if self._lease.is_some() {
            return Ok(());
        }
        Err(match *self.status.lock().unwrap() {
            Status::Error(reason) => reason,
            _ => messages::IN_USE,
        })
    }

    pub(super) fn display_status(&self) -> Status {
        if self.config.stop.load(Ordering::Acquire) {
            return Status::Error(messages::STOPPING);
        }
        self.status.lock().unwrap().clone()
    }
}

fn activation_error(list: &[Arc<Profile>], p: &Profile) -> Option<&'static str> {
    if list.len() > LIMIT && !list.iter().take(LIMIT).any(|row| row.id == p.id) {
        return Some(messages::LIMIT);
    }
    None
}

impl Registry {
    pub(super) fn set_enabled(&'static self, enabled: bool) {
        #[cfg(not(target_os = "tvos"))]
        if self.enabled.load(Ordering::Acquire) == enabled {
            if enabled {
                self.refresh_if_idle();
            }
            return;
        }
        let _edit = self.edits.lock().unwrap();
        if self.enabled.load(Ordering::Acquire) == enabled {
            return;
        }
        #[cfg(not(target_os = "tvos"))]
        if enabled {
            let _ = self.refresh();
        }
        self.enabled.store(enabled, Ordering::Release);
        let list = self.profiles.lock().unwrap().clone();
        for p in list {
            if enabled {
                self.resume(&p);
            } else if p.check_lease().is_ok() {
                self.stop(&p);
            }
        }
    }

    // Called under edits after publishing a new snapshot. Leave healthy,
    // connecting and failed workers alone unless they have lost eligibility.
    #[cfg(not(target_os = "tvos"))]
    pub(super) fn reconcile(&'static self) {
        if !self.enabled.load(Ordering::Acquire) {
            return;
        }
        let list = self.profiles.lock().unwrap().clone();
        for p in &list {
            if !p.can_start() {
                continue;
            }
            if matches!(
                *p.status.lock().unwrap(),
                Status::Error(messages::OFF | messages::LIMIT)
            ) {
                self.resume(p);
            } else if activation_error(&list, p).is_some() {
                self.stop(p);
            }
        }
    }

    // All transitions are serialized by edits. A retiring worker owns the
    // profile until its final callback, even across a quick off/on toggle.
    pub(super) fn resume(&self, p: &Arc<Profile>) {
        if !p.can_start() {
            return;
        }
        if !self.enabled.load(Ordering::Acquire) {
            *p.status.lock().unwrap() = Status::Error(messages::OFF);
            return;
        }
        if let Some(reason) = activation_error(&self.profiles.lock().unwrap(), p) {
            *p.status.lock().unwrap() = Status::Error(reason);
            return;
        }
        if !installed(&p.provider, &p.config.library) {
            *p.status.lock().unwrap() = Status::Error(messages::COMPONENT);
            return;
        }
        #[cfg(test)]
        if FAKE_PROVIDERS.get().is_some() {
            *p.status.lock().unwrap() = Status::ApprovalPending;
            return;
        }
        let worker = p.clone();
        *p.status.lock().unwrap() = Status::Connecting;
        match thread::Builder::new()
            .name(format!("{} membership", p.provider))
            .spawn(move || worker.run())
        {
            Ok(handle) => *p.worker.lock().unwrap() = Some(handle),
            Err(_) => *p.status.lock().unwrap() = Status::Error(messages::START),
        }
    }

    #[cfg(not(target_os = "tvos"))]
    fn stop(&'static self, p: &Arc<Profile>) {
        if p.config.stop.swap(true, Ordering::AcqRel) {
            return;
        }
        if p.worker.lock().unwrap().is_none() {
            self.finish(p);
            return;
        }
        let profile = p.clone();
        // Never join an SDK worker on a settings, web or transport thread.
        let result = thread::Builder::new()
            .name("network shutdown".into())
            .spawn(move || {
                let worker = profile.worker.lock().unwrap().take().unwrap();
                if worker.join().is_err() {
                    // A failed worker cannot certify that state is idle. Leave the
                    // removal marker for the next process start.
                    return;
                }
                let _edit = self.edits.lock().unwrap();
                self.finish(&profile);
            });
        if result.is_err() {
            // Keep the stop request and identity in place until process exit.
            *p.status.lock().unwrap() = Status::Error(messages::RESTART);
        }
    }

    #[cfg(target_os = "tvos")]
    fn stop(&'static self, p: &Arc<Profile>) {
        self.stop_keychain(p);
    }

    #[cfg(any(target_os = "tvos", test))]
    pub(super) fn stop_keychain(&'static self, p: &Arc<Profile>) {
        if p.config.stop.swap(true, Ordering::AcqRel) {
            return;
        }
        if p.worker.lock().unwrap().is_none() {
            self.finish_keychain(p);
            return;
        }
        let profile = p.clone();
        let result = thread::Builder::new()
            .name("network shutdown".into())
            .spawn(move || {
                let worker = profile.worker.lock().unwrap().take().unwrap();
                if worker.join().is_err() {
                    return;
                }
                #[cfg(target_os = "tvos")]
                self.after_join(&profile, || keychain::snapshot(&profile, true));
                #[cfg(all(test, not(target_os = "tvos")))]
                self.after_join(&profile, || Ok(()));
            });
        if result.is_err() {
            *p.status.lock().unwrap() = Status::Error(messages::RESTART);
        }
    }

    // Retry once on the shutdown thread without holding the registry lock.
    // Removal marks the Keychain entry first, so a late save cannot revive it.
    #[cfg(any(target_os = "tvos", test))]
    fn after_join(&self, p: &Arc<Profile>, mut save: impl FnMut() -> Result<(), &'static str>) {
        let saved = save().or_else(|_| {
            thread::sleep(Duration::from_millis(100));
            save()
        });
        let _edit = self.edits.lock().unwrap();
        // Re-read the current preference and removal flag. When re-enabled,
        // the new worker retries persistence from its still-live cache.
        self.finish_keychain(p);
        if let Err(error) = saved
            && !p.removing.load(Ordering::Acquire)
            && !self.enabled.load(Ordering::Acquire)
        {
            *p.status.lock().unwrap() = Status::Error(error);
        }
    }

    #[cfg(not(target_os = "tvos"))]
    pub(super) fn finish(&self, p: &Arc<Profile>) {
        p.config.stop.store(false, Ordering::Release);
        if p.removing.load(Ordering::Acquire) {
            let Ok(_inventory) = self.lock_inventory(Duration::ZERO) else {
                *p.status.lock().unwrap() = Status::Error(messages::PENDING);
                return;
            };
            if self.erase_identity(p) {
                self.profiles
                    .lock()
                    .unwrap()
                    .retain(|other| !Arc::ptr_eq(other, p));
            }
        } else {
            self.resume(p);
        }
    }

    #[cfg(any(target_os = "tvos", test))]
    fn finish_keychain(&self, p: &Arc<Profile>) {
        p.config.stop.store(false, Ordering::Release);
        if p.removing.load(Ordering::Acquire) {
            if self.erase_identity_keychain(p) {
                self.profiles
                    .lock()
                    .unwrap()
                    .retain(|other| !Arc::ptr_eq(other, p));
            }
        } else {
            self.resume(p);
        }
    }

    #[cfg(not(target_os = "tvos"))]
    pub(super) fn erase_identity(&self, p: &Profile) -> bool {
        debug_assert!(p.check_lease().is_ok() && p.removing.load(Ordering::Acquire));
        let dir = self.root.join(&p.id);
        let active = p
            ._lease
            .as_ref()
            .and_then(|lease| lease.generation.as_deref());
        let Some(marker) = inventory::verified(&dir, &p.id, true) else {
            // A previous deletion can unlink the marker before failing to
            // remove its parent. Without a marker, only unlink an empty
            // directory after confirming the identity is already gone.
            if inventory::records_absent(&dir)
                && p.config
                    .state
                    .symlink_metadata()
                    .is_err_and(|e| e.kind() == io::ErrorKind::NotFound)
            {
                let _ = fs::remove_dir(&dir);
                return true;
            }
            *p.status.lock().unwrap() = Status::Error(messages::FORGET);
            return false;
        };
        let expected = marker["generation"].as_str();
        let result = if active.is_some() && active != expected {
            Err(io::ErrorKind::InvalidData.into())
        } else {
            erase_files(&dir, Some(dir.join("removing.json")), expected)
        };
        if result.is_err() {
            *p.status.lock().unwrap() = Status::Error(messages::FORGET);
            return false;
        }
        true
    }

    #[cfg(any(target_os = "tvos", test))]
    pub(super) fn erase_identity_keychain(&self, p: &Profile) -> bool {
        debug_assert!(p.check_lease().is_ok() && p.removing.load(Ordering::Acquire));
        let dir = self.root.join(&p.id);
        let result = match self.keychain {
            Some(store) => store.erase_membership(&dir, &p.id, &p.provider),
            None => Err(messages::REMOVE),
        };
        if result.is_err() {
            *p.status.lock().unwrap() = Status::Error(messages::FORGET);
            return false;
        }
        true
    }

    fn wait_removal_settled(
        &self,
        profile: &Arc<Profile>,
        timeout: Duration,
    ) -> Result<(), String> {
        let deadline = Instant::now() + timeout;
        while self
            .profiles
            .lock()
            .unwrap()
            .iter()
            .any(|p| Arc::ptr_eq(p, profile))
        {
            if matches!(profile.display_status(), Status::Error(messages::FORGET)) {
                return Err(messages::FORGET.into());
            }
            if Instant::now() >= deadline {
                return Err(messages::PENDING.into());
            }
            thread::sleep(Duration::from_millis(10));
        }
        Ok(())
    }

    #[cfg(any(target_os = "tvos", test))]
    pub(super) fn remove_keychain(
        &'static self,
        id: &str,
        timeout: Duration,
    ) -> Result<(), String> {
        let profile = {
            let _edit = self.edits.lock().unwrap();
            let p = self
                .profiles
                .lock()
                .unwrap()
                .iter()
                .find(|p| p.id == id)
                .cloned()
                .ok_or(messages::UNKNOWN)?;
            p.check_lease()?;
            if !p.removing.load(Ordering::Acquire) {
                let store = self.keychain.ok_or(messages::REMOVE)?;
                store.mark_removing(id)?;
                p.removing.store(true, Ordering::Release);
            }
            self.stop_keychain(&p);
            p
        };
        self.wait_removal_settled(&profile, timeout)
    }

    pub(super) fn remove(&'static self, id: &str, timeout: Duration) -> Result<(), String> {
        #[cfg(target_os = "tvos")]
        {
            self.remove_keychain(id, timeout)
        }
        #[cfg(not(target_os = "tvos"))]
        {
            let profile = {
                let inventory = self.lock_inventory(inventory::EDIT_WAIT)?;
                let _edit = self.edits.lock().unwrap();
                let p = self
                    .profiles
                    .lock()
                    .unwrap()
                    .iter()
                    .find(|p| p.id == id)
                    .cloned()
                    .ok_or(messages::UNKNOWN)?;
                p.check_lease()?;
                if !p.removing.load(Ordering::Acquire) {
                    let dir = self.root.join(id);
                    let mut data = inventory::verified(&dir, id, false).ok_or(messages::REMOVE)?;
                    let expected = p
                        ._lease
                        .as_ref()
                        .and_then(|lease| lease.generation.as_deref())
                        .ok_or(messages::REMOVE)?;
                    if generation(&dir).as_deref().ok() != Some(expected) {
                        return Err(messages::REMOVE.into());
                    }
                    // Stamp the verified active record before the atomic removal
                    // transition. A crash before the rename leaves it active.
                    data["generation"] = Value::String(expected.into());
                    let saved = dir.join("profile.json");
                    staged_write(
                        &dir,
                        |file| file.write_all(data.to_string().as_bytes()),
                        |scratch| fs::rename(scratch, &saved),
                    )
                    .and_then(|()| fs::rename(saved, dir.join("removing.json")))
                    .map_err(|_| messages::REMOVE)?;
                    p.removing.store(true, Ordering::Release);
                }
                drop(inventory);
                self.stop(&p);
                p
            };
            self.wait_removal_settled(&profile, timeout)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::mpsc;

    fn fixture() -> (&'static Registry, Arc<Profile>) {
        let root = std::env::temp_dir().join(format!(
            "network-test-{:x}",
            u64::from_ne_bytes(crypto::random())
        ));
        let id = selector("tailscale", "");
        let dir = root.join(&id);
        let state = dir.join("node");
        private_dir(&state).unwrap();
        bind_node(&dir).unwrap();
        fs::write(
            dir.join("profile.json"),
            r#"{"provider":"tailscale","network":""}"#,
        )
        .unwrap();
        fs::write(state.join("identity"), "fixture").unwrap();
        let p = Arc::new(Profile {
            id: id.clone(),
            provider: "tailscale".into(),
            config: Config {
                network: String::new(),
                state,
                library: root.join("missing.dll"),
                port: PORT,
                planet: None,
                accept_routes: Default::default(),
                hostname: "rubylight".into(),
                stop: Arc::new(AtomicBool::new(false)),
                refresh_login: Default::default(),
                login_seq: Default::default(),
            },
            socket: RwLock::new(None),
            routes: routing::Routes::new(),
            status: Mutex::new(Status::Connecting),
            removing: AtomicBool::new(false),
            ready: true,
            _lease: Some(Lease::new(lease(&root, &id).unwrap(), &dir, false)),
            worker: Mutex::new(None),
        });
        let reg = Box::leak(Box::new(Registry {
            host: true,
            keychain: None,
            enabled: AtomicBool::new(false),
            root,
            hostname: "rubylight".into(),
            edits: Mutex::new(()),
            profiles: Mutex::new(vec![p.clone()]),
        }));
        (reg, p)
    }

    #[test]
    fn generation_reset_refuses_an_unbound_cache_and_malformed_ownership() {
        let (reg, p) = fixture();
        let dir = reg.root.join(&p.id);
        let notes = dir.join(OWNER);
        reset_cache(&dir).unwrap();
        assert_eq!(fs::read(dir.join("node/identity")).unwrap(), b"fixture");
        fs::write(&notes, "rubylight-node-v1-user-notes").unwrap();
        let outcome = bind_cache(&dir);
        let kept = dir.join("node/identity").is_file();
        let contents = fs::read(&notes);
        drop(p);
        fs::remove_dir_all(&reg.root).unwrap();
        outcome.unwrap();
        assert!(kept);
        assert_eq!(contents.unwrap(), b"rubylight-node-v1-user-notes");
    }

    #[test]
    fn cache_reset_requires_the_original_registry_and_a_scoped_witness() {
        let (reg, p) = fixture();
        let dir = reg.root.join(&p.id);
        let state = dir.join("node");
        fs::remove_dir_all(&state).unwrap();
        private_dir(&state).unwrap();
        bind_cache(&dir).unwrap();
        fs::write(state.join("identity"), "fixture").unwrap();
        // An older witness has no location. It cannot authorize deletion.
        let scoped = fs::read(dir.join(OWNER)).unwrap();
        let stale = generation(&dir).unwrap();
        fs::write(dir.join(OWNER), &stale).unwrap();
        reset_cache(&dir).unwrap();
        assert!(state.join("identity").is_file());
        bind_cache(&dir).unwrap();
        assert_eq!(fs::read(dir.join(OWNER)).unwrap(), stale.as_bytes());
        fs::write(dir.join(OWNER), &scoped).unwrap();
        let other = reg.root.join("other");
        private_dir(&other).unwrap();
        let moved = other.join(&p.id);
        fs::rename(&dir, &moved).unwrap();
        reset_cache(&moved).unwrap();
        assert_eq!(fs::read(moved.join("node/identity")).unwrap(), b"fixture");
        fs::rename(&moved, &dir).unwrap();
        reset_cache(&dir).unwrap();
        assert!(!dir.join("node").exists());
        drop(p);
        fs::remove_dir_all(&reg.root).unwrap();
    }

    #[test]
    fn generation_reset_cannot_erase_another_cache_with_both_links() {
        let (reg, p) = fixture();
        let dir = reg.root.join(&p.id);
        fs::remove_dir_all(dir.join("node")).unwrap();
        private_dir(&dir.join("node")).unwrap();
        bind_cache(&dir).unwrap();
        fs::write(dir.join("node/identity"), "fixture").unwrap();
        let other = reg.root.join("other");
        private_dir(&other.join("node")).unwrap();
        bind_cache(&other).unwrap();
        fs::write(other.join("node/identity"), "replacement").unwrap();
        for name in ["node", OWNER] {
            fs::rename(dir.join(name), reg.root.join(name)).unwrap();
            fs::rename(other.join(name), dir.join(name)).unwrap();
        }
        reset_cache(&dir).unwrap();
        let identity = fs::read(dir.join("node/identity"));
        drop(p);
        fs::remove_dir_all(&reg.root).unwrap();
        assert_eq!(identity.unwrap(), b"replacement");
    }

    #[test]
    fn keychain_cache_removal_ignores_disk_profiles_and_handles_eviction() {
        let (reg, p) = fixture();
        let dir = reg.root.join(&p.id);
        let state = dir.join("node");
        let files = ["planet", "removing.json", "profile.json", "restored/note"];
        fs::create_dir(dir.join("restored")).unwrap();
        for name in files {
            fs::write(dir.join(name), name).unwrap();
        }
        // Simulate tvOS evicting only the node, then a successful Keychain
        // restore before the user explicitly removes the durable membership.
        fs::remove_dir_all(&state).unwrap();
        fs::create_dir(&state).unwrap();
        bind_cache(&dir).unwrap();
        fs::write(state.join("tailscaled.state"), "restored from Keychain").unwrap();
        reset_cache(&dir).unwrap();
        assert!(!state.exists());
        for name in files {
            assert_eq!(fs::read_to_string(dir.join(name)).unwrap(), name);
        }
        fs::remove_dir_all(&dir).unwrap();
        reset_cache(&dir).unwrap();
        drop(p);
        fs::remove_dir_all(&reg.root).unwrap();
    }

    #[test]
    fn foreground_during_shutdown_resumes_after_a_transient_snapshot_failure() {
        let (reg, p) = fixture();
        p.config.stop.store(true, Ordering::Release);
        reg.set_enabled(true);
        assert!(p.config.stop.load(Ordering::Acquire));
        let mut writes = 0;
        reg.after_join(&p, || {
            writes += 1;
            if writes == 1 { Err("busy") } else { Ok(()) }
        });
        assert_eq!(writes, 2);
        assert!(!p.config.stop.load(Ordering::Acquire));
        // The fixture has no SDK, so resume reaches the component check.
        assert!(matches!(
            p.display_status(),
            Status::Error("Network component is unavailable")
        ));
        reg.remove(&p.id, Duration::ZERO).unwrap();
        drop(p);
        fs::remove_dir_all(&reg.root).unwrap();
    }

    #[test]
    fn disabled_and_unavailable_memberships_stay_removable_without_loading() {
        let (reg, p) = fixture();
        reg.resume(&p);
        assert!(p.worker.lock().unwrap().is_none());
        assert!(matches!(p.display_status(), Status::Error(messages::OFF)));
        assert!(lease(&reg.root, &p.id).is_err());
        reg.set_enabled(true);
        assert!(p.worker.lock().unwrap().is_none());
        assert!(matches!(
            p.display_status(),
            Status::Error(messages::COMPONENT)
        ));
        assert!(p.config.state.join("identity").is_file());
        reg.remove(&p.id, Duration::ZERO).unwrap();
        assert!(!p.config.state.exists());
        drop(p);
        fs::remove_dir_all(&reg.root).unwrap();
    }

    #[test]
    fn a_stalled_worker_cannot_block_edits_reopen_or_lose_its_identity() {
        let (reg, p) = fixture();
        let (done, wait) = mpsc::channel();
        reg.enabled.store(true, Ordering::Release);
        *p.worker.lock().unwrap() = Some(thread::spawn(move || {
            wait.recv_timeout(Duration::from_secs(5)).unwrap();
        }));
        reg.set_enabled(false);
        reg.set_enabled(true);
        let start = Instant::now();
        let error = reg.remove(&p.id, Duration::from_millis(30)).unwrap_err();
        assert!(error.contains("pending"));
        assert!(start.elapsed() < Duration::from_secs(2));
        assert!(reg.edits.try_lock().is_ok());
        assert!(p.config.stop.load(Ordering::Acquire));
        assert!(p.config.state.join("identity").is_file());
        let dir = reg.root.join(&p.id);
        assert!(!dir.join("profile.json").exists());
        assert!(dir.join("removing.json").is_file());
        done.send(()).unwrap();
        while !reg.profiles.lock().unwrap().is_empty() {
            assert!(start.elapsed() < Duration::from_secs(4));
            thread::sleep(Duration::from_millis(10));
        }
        assert!(!dir.exists());
        drop(p);
        fs::remove_dir_all(&reg.root).unwrap();
    }
}
