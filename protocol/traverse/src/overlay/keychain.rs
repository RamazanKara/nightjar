//! tvOS may discard the entire caches directory. One device-only Keychain item
//! commits the membership index and the providers' identities together.

use super::*;
use serde_json::Map;

const KEY: &str = "networks.v1";
const READ: &str = "Cannot read networks";
const SAVE: &str = messages::SAVE;
const REMOVE: &str = messages::REMOVE;
type Index = Map<String, Value>;
type Write = dyn Fn(&str, &[u8]) -> bool + Send + Sync;

pub(super) struct Store {
    index: Mutex<Index>,
    write: Box<Write>,
}

#[cfg(target_os = "tvos")]
static STORE: OnceLock<Result<Store, &'static str>> = OnceLock::new();

/// Register the device-only Keychain bridge before initializing private networks.
#[cfg(target_os = "tvos")]
pub fn register_keychain(
    read: fn(&str) -> io::Result<Option<Vec<u8>>>,
    write: fn(&str, &[u8]) -> bool,
) {
    STORE.get_or_init(|| Store::load(read, write));
}

#[cfg(target_os = "tvos")]
pub(super) fn get() -> Result<&'static Store, &'static str> {
    STORE.get().ok_or(READ)?.as_ref().map_err(|e| *e)
}

#[cfg(target_os = "tvos")]
pub(super) fn snapshot(p: &Profile, stopping: bool) -> Result<(), &'static str> {
    get()?.snapshot(&p.id, &p.config.state, stopping)
}

// tsnet uses a JSON FileStore. libzt writes the printable private identity.
// Never back up roots, peers, logs or other SDK caches.
fn filename(provider: &str) -> &'static str {
    match provider {
        "tailscale" => "tailscaled.state",
        "zerotier" => "identity.secret",
        _ => unreachable!(),
    }
}

// Enough key material to tell a truncated copy of our own key from another
// node's truncated temporary file by content alone.
const PARTIAL_KEY: usize = 32;

fn machine_key_value(value: &str) -> bool {
    value.len() >= 88
        && value.len().is_multiple_of(4)
        && value
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'+' | b'/' | b'='))
}

fn machine_key(data: &str) -> Option<String> {
    let values: Index = serde_json::from_str(data).ok()?;
    if !values.values().all(Value::is_string) {
        return None;
    }
    ["_machinekey", "_machinekeyset"].iter().find_map(|key| {
        values
            .get(*key)
            .and_then(Value::as_str)
            .filter(|value| machine_key_value(value))
            .map(str::to_owned)
    })
}

fn valid(provider: &str, data: &str) -> bool {
    if provider == "tailscale" {
        // FileStore contains base64 values. Do not replace an enrolled
        // machine with an empty store or one containing preferences only.
        return machine_key(data).is_some();
    }
    let parts: Vec<_> = data.split(':').collect();
    matches!(parts.as_slice(), [id, "0", public, secret]
        if id.len() == 10 && public.len() == 128 && secret.len() == 128 && [id, public, secret].iter().all(|s|
            !s.is_empty() && s.bytes().all(|b| b.is_ascii_hexdigit())))
}

fn tailscale_field_matches(bytes: &[u8], key: &[u8], min_partial: usize) -> bool {
    let ws = |b: u8| matches!(b, b' ' | b'\t' | b'\r' | b'\n');
    if bytes.iter().copied().find(|&b| !ws(b)) != Some(b'{') {
        return false;
    }
    for field in [
        b"\"_machinekey\"".as_slice(),
        b"\"_machinekeyset\"".as_slice(),
    ] {
        let mut pos = 0;
        while let Some(rel) = bytes[pos..].windows(field.len()).position(|w| w == field) {
            let start = pos + rel;
            pos = start + field.len();
            let before = bytes[..start].iter().rev().copied().find(|&b| !ws(b));
            if !matches!(before, Some(b'{' | b',')) {
                continue;
            }
            let after_field = &bytes[pos..];
            let Some(colon) = after_field.iter().position(|&b| !ws(b)) else {
                continue;
            };
            if after_field[colon] != b':' {
                continue;
            }
            let after_colon = &after_field[colon + 1..];
            let Some(quote) = after_colon.iter().position(|&b| !ws(b)) else {
                continue;
            };
            if after_colon[quote] != b'"' {
                continue;
            }
            let rest = &after_colon[quote + 1..];
            if rest.strip_prefix(key).is_some_and(|t| t.starts_with(b"\""))
                || (rest.len() >= min_partial && key.starts_with(rest))
            {
                return true;
            }
        }
    }
    false
}

fn zerotier_public_start(expected: &str) -> Option<usize> {
    let first = expected.find(':')?;
    let second = expected[first + 1..].find(':')?;
    Some(first + second + 2)
}

fn matches_identity(provider: &str, expected: &str, bytes: &[u8]) -> bool {
    if !valid(provider, expected) {
        return false;
    }
    match provider {
        "tailscale" => {
            let Some(key) = machine_key(expected) else {
                return false;
            };
            if let Ok(text) = std::str::from_utf8(bytes)
                && let Some(found) = machine_key(text)
            {
                return found == key;
            }
            // Match truncated or reordered JSON that carries our full machine key
            // or a prefix of at least PARTIAL_KEY bytes inside the key field.
            tailscale_field_matches(bytes, key.as_bytes(), PARTIAL_KEY)
        }
        "zerotier" => {
            let Ok(text) = std::str::from_utf8(bytes) else {
                return false;
            };
            let trimmed = text.trim_end_matches(['\r', '\n']);
            if trimmed == expected && valid(provider, trimmed) {
                return true;
            }
            // Match once at least PARTIAL_KEY (128 bits) of the 512-bit public key
            // is present, covering files truncated in the public or early secret key.
            let Some(public_start) = zerotier_public_start(expected) else {
                return false;
            };
            bytes.len() >= public_start + PARTIAL_KEY
                && bytes.len() < expected.len()
                && expected.as_bytes().starts_with(bytes)
        }
        _ => false,
    }
}

fn is_empty_state(name: &str, bytes: &[u8]) -> bool {
    bytes.is_empty()
        || (name == "tailscaled.state"
            && std::str::from_utf8(bytes).is_ok_and(|text| {
                serde_json::from_str::<Index>(text).is_ok_and(|map| map.is_empty())
            }))
}

fn is_truncated_canonical(provider: &str, expected: &str, bytes: &[u8]) -> bool {
    if !valid(provider, expected) || bytes.is_empty() {
        return false;
    }
    if std::str::from_utf8(bytes)
        .is_ok_and(|text| valid("tailscale", text) || valid("zerotier", text))
    {
        return false;
    }
    match provider {
        "tailscale" => {
            let Some(key) = machine_key(expected) else {
                return false;
            };
            (bytes.len() < expected.len() && expected.as_bytes().starts_with(bytes))
                || tailscale_field_matches(bytes, key.as_bytes(), 1)
        }
        "zerotier" => bytes.len() < expected.len() && expected.as_bytes().starts_with(bytes),
        _ => false,
    }
}

fn walk_regular_files(dir: &Path, visit: &mut impl FnMut(&Path)) -> io::Result<()> {
    for entry in fs::read_dir(dir)? {
        let entry = entry?;
        let path = entry.path();
        let meta = match path.symlink_metadata() {
            Err(error) if error.kind() == io::ErrorKind::NotFound => continue,
            result => result?,
        };
        if meta.is_file() {
            visit(&path);
        } else if meta.is_dir() {
            walk_regular_files(&path, visit)?;
        }
    }
    Ok(())
}

#[cfg(all(test, unix))]
thread_local! {
    static SCANS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

#[cfg(all(test, unix))]
pub(super) fn reset_scan_count() {
    SCANS.with(|count| count.set(0));
}

#[cfg(all(test, unix))]
pub(super) fn scan_count() -> usize {
    SCANS.with(|count| count.get())
}

// Regular files in the node and in direct subfolders of the network folder.
// Symlinks are skipped, never followed.
fn visit_regular_files(dir: &Path, visit: &mut impl FnMut(&Path)) -> io::Result<()> {
    #[cfg(all(test, unix))]
    SCANS.with(|count| count.set(count.get() + 1));
    let meta = match dir.symlink_metadata() {
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(()),
        result => result?,
    };
    if !meta.is_dir() {
        return Ok(());
    }
    let node = dir.join("node");
    match node.symlink_metadata() {
        Err(error) if error.kind() == io::ErrorKind::NotFound => {}
        Ok(meta) if meta.is_dir() => walk_regular_files(&node, visit)?,
        Ok(_) => {}
        Err(error) => return Err(error),
    }
    for entry in fs::read_dir(dir)? {
        let entry = entry?;
        let name = entry.file_name();
        if name == "node" {
            continue;
        }
        let path = entry.path();
        let meta = match path.symlink_metadata() {
            Err(error) if error.kind() == io::ErrorKind::NotFound => continue,
            result => result?,
        };
        if !meta.is_dir() {
            continue;
        }
        for child in fs::read_dir(&path)? {
            let child = child?;
            let path = child.path();
            let meta = match path.symlink_metadata() {
                Err(error) if error.kind() == io::ErrorKind::NotFound => continue,
                result => result?,
            };
            if meta.is_file() {
                visit(&path);
            }
        }
    }
    Ok(())
}

fn contains_credentials(dir: &Path) -> io::Result<bool> {
    let node = dir.join("node");
    match node.symlink_metadata() {
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(false),
        Ok(meta) if meta.is_dir() => {}
        Ok(_) => return Err(io::ErrorKind::InvalidData.into()),
        Err(error) => return Err(error),
    }
    let mut found = false;
    let mut check = |path: &Path| {
        if found {
            return;
        }
        let name = path.file_name().unwrap_or_default();
        match fs::read(path) {
            Ok(bytes) => {
                if let Some(name) = name.to_str()
                    && matches!(name, "tailscaled.state" | "identity.secret")
                {
                    if !is_empty_state(name, &bytes) {
                        found = true;
                    }
                    return;
                }
                if let Ok(text) = std::str::from_utf8(&bytes)
                    && (valid("tailscale", text) || valid("zerotier", text))
                {
                    found = true;
                }
            }
            Err(error) if error.kind() == io::ErrorKind::NotFound => {}
            Err(_) => found = true,
        }
    };
    walk_regular_files(&node, &mut check)?;
    Ok(found)
}

#[cfg(test)]
thread_local! {
    static FAIL_DELETE: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

#[cfg(test)]
pub(super) fn fail_delete(enable: bool) {
    FAIL_DELETE.with(|flag| flag.set(enable));
}

#[cfg(test)]
fn deletion_blocked() -> bool {
    FAIL_DELETE.with(|flag| flag.get())
}

fn scan_and_delete(dir: &Path, provider: &str, identity: &str) -> io::Result<()> {
    let mut failure = None;
    let walk = {
        let mut remove_matches = |path: &Path| {
            let bytes = match fs::read(path) {
                Ok(bytes) => bytes,
                Err(error) if error.kind() == io::ErrorKind::NotFound => return,
                Err(error) => {
                    if failure.is_none() {
                        failure = Some(error);
                    }
                    return;
                }
            };
            if !matches_identity(provider, identity, &bytes) {
                return;
            }
            #[cfg(test)]
            if deletion_blocked() {
                if failure.is_none() {
                    failure = Some(io::Error::new(
                        io::ErrorKind::PermissionDenied,
                        "delete blocked",
                    ));
                }
                return;
            }
            match fs::remove_file(path) {
                Ok(()) => {}
                Err(error) if error.kind() == io::ErrorKind::NotFound => {}
                Err(error) => {
                    if failure.is_none() {
                        failure = Some(error);
                    }
                }
            }
        };
        visit_regular_files(dir, &mut remove_matches)
    };
    if let Err(error) = walk
        && failure.is_none()
    {
        failure = Some(error);
    }
    match failure {
        Some(error) => Err(error),
        None => Ok(()),
    }
}

fn remove_canonical_fragment(dir: &Path, provider: &str, identity: Option<&str>) -> io::Result<()> {
    let name = filename(provider);
    for folder in [dir, &dir.join("node")] {
        match folder.symlink_metadata() {
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(()),
            Ok(meta) if meta.is_dir() => {}
            Ok(_) => return Ok(()),
            Err(error) => return Err(error),
        }
    }
    let path = dir.join("node").join(name);
    match path.symlink_metadata() {
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(()),
        Ok(meta) if meta.is_file() => {}
        Ok(_) => return Ok(()),
        Err(error) => return Err(error),
    }
    let bytes = match fs::read(&path) {
        Ok(bytes) => bytes,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(()),
        Err(error) => return Err(error),
    };
    if !is_empty_state(name, &bytes)
        && !identity.is_some_and(|expected| is_truncated_canonical(provider, expected, &bytes))
    {
        return Ok(());
    }
    #[cfg(test)]
    if deletion_blocked() {
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            "delete blocked",
        ));
    }
    match fs::remove_file(&path) {
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
        result => result,
    }
}

// Remove every copy of the key we can identify by content, then clear the
// whole node only when both ownership markers still prove it is ours.
fn cleanup_identity(dir: &Path, provider: &str, identity: Option<&str>) -> io::Result<()> {
    if let Some(identity) = identity {
        if !valid(provider, identity) {
            return Err(io::ErrorKind::InvalidData.into());
        }
        scan_and_delete(dir, provider, identity)?;
    }
    remove_canonical_fragment(dir, provider, identity)?;
    lifecycle::clear_verified_cache(dir)?;
    Ok(())
}

fn is_removing(entry: &Value) -> bool {
    entry.get("removing").and_then(Value::as_bool) == Some(true)
}

fn restore_file(
    dir: &Path,
    state: &Path,
    target: &Path,
    provider: &str,
    data: &str,
) -> io::Result<()> {
    match target.symlink_metadata() {
        Ok(meta) if meta.is_file() => {
            let existing = fs::read(target)?;
            if existing == data.as_bytes() {
                return Ok(());
            }
            let foreign_key = std::str::from_utf8(&existing)
                .is_ok_and(|text| valid("tailscale", text) || valid("zerotier", text));
            if foreign_key
                && !matches_identity(provider, data, &existing)
                && !lifecycle::verified_node(dir)
            {
                return Err(io::ErrorKind::InvalidData.into());
            }
        }
        Ok(meta) if meta.is_dir() => return Err(io::ErrorKind::InvalidData.into()),
        Ok(_) => {}
        Err(error) if error.kind() == io::ErrorKind::NotFound => {}
        Err(error) => return Err(error),
    }
    super::disk_available()?;
    let temp = state.join("restoring");
    match temp.symlink_metadata() {
        Ok(meta) if meta.is_dir() => return Err(io::ErrorKind::InvalidData.into()),
        Ok(_) => match fs::remove_file(&temp) {
            Err(error) if error.kind() != io::ErrorKind::NotFound => return Err(error),
            _ => {}
        },
        Err(error) if error.kind() == io::ErrorKind::NotFound => {}
        Err(error) => return Err(error),
    }
    {
        use io::Write as _;
        let mut file = fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&temp)?;
        if let Err(error) = file.write_all(data.as_bytes()) {
            drop(file);
            let _ = fs::remove_file(&temp);
            return Err(error);
        }
    }
    match fs::rename(&temp, target) {
        Ok(()) => Ok(()),
        Err(error) => {
            let _ = fs::remove_file(&temp);
            Err(error)
        }
    }
}

fn remove_restored_file(dir: &Path, target: &Path) -> io::Result<()> {
    match target.symlink_metadata() {
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
        Ok(meta) if meta.is_dir() => Err(io::ErrorKind::InvalidData.into()),
        Ok(meta) => {
            if meta.is_file()
                && !lifecycle::verified_node(dir)
                && let Ok(existing) = fs::read(target)
                && let Ok(text) = std::str::from_utf8(&existing)
                && (valid("tailscale", text) || valid("zerotier", text))
            {
                return Err(io::ErrorKind::InvalidData.into());
            }
            match fs::remove_file(target) {
                Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
                result => result,
            }
        }
        Err(error) => Err(error),
    }
}

// Both SDKs may publish a prompt only once. Retry a transient Keychain
// failure on the membership worker before acknowledging that prompt.
pub(super) fn save_prompt(
    save: impl Fn() -> Result<(), &'static str>,
    mut retry: impl FnMut(&'static str) -> bool,
) -> bool {
    while let Err(error) = save() {
        if !retry(error) {
            return false;
        }
    }
    true
}

impl Store {
    fn load(
        read: impl FnOnce(&str) -> io::Result<Option<Vec<u8>>>,
        write: impl Fn(&str, &[u8]) -> bool + Send + Sync + 'static,
    ) -> Result<Self, &'static str> {
        let index: Index = match read(KEY).map_err(|_| READ)? {
            Some(data) => serde_json::from_slice(&data).map_err(|_| READ)?,
            None => Index::new(),
        };
        for (id, entry) in &index {
            let provider = entry["provider"].as_str().ok_or(READ)?;
            let network = entry["network"].as_str().ok_or(READ)?;
            if validate(provider, network).as_deref() != Ok(network)
                || *id != selector(provider, network)
                || !entry["acceptRoutes"].is_boolean()
                || entry
                    .get("removing")
                    .is_some_and(|value| !value.is_boolean())
                || !matches!(entry.get("identity"), Some(Value::Null))
                    && !entry["identity"]
                        .as_str()
                        .is_some_and(|s| valid(provider, s))
            {
                return Err(READ);
            }
        }
        Ok(Self {
            index: Mutex::new(index),
            write: Box::new(write),
        })
    }

    pub(super) fn members(&self) -> Vec<(String, String, bool)> {
        self.index
            .lock()
            .unwrap()
            .values()
            .filter(|entry| !is_removing(entry))
            .map(|entry| {
                (
                    entry["provider"].as_str().unwrap().to_owned(),
                    entry["network"].as_str().unwrap().to_owned(),
                    entry["acceptRoutes"] == true,
                )
            })
            .collect()
    }

    pub(super) fn set_routes(&self, id: &str, accept: bool) -> Result<(), &'static str> {
        let mut index = self.index.lock().unwrap();
        let mut next = index.clone();
        let entry = next.get_mut(id).ok_or(messages::UNKNOWN)?;
        if is_removing(entry) {
            return Err(messages::REMOVING);
        }
        entry["acceptRoutes"] = json!(accept);
        self.commit(&mut index, next)
    }

    fn commit(&self, index: &mut Index, next: Index) -> Result<(), &'static str> {
        let bytes = serde_json::to_vec(&next).map_err(|_| SAVE)?;
        if !(self.write)(KEY, &bytes) {
            return Err(SAVE);
        }
        *index = next;
        Ok(())
    }

    fn finish_pending_removal(&self, dir: &Path, id: &str) -> Result<(), &'static str> {
        let pending = {
            let index = self.index.lock().unwrap();
            index
                .get(id)
                .filter(|entry| is_removing(entry))
                .map(|entry| {
                    let provider = entry["provider"].as_str().unwrap_or_default();
                    let identity = entry["identity"].as_str().map(str::to_owned);
                    (provider.to_owned(), identity)
                })
        };
        let Some((provider, identity)) = pending else {
            return Ok(());
        };
        cleanup_identity(dir, &provider, identity.as_deref()).map_err(|_| messages::FORGET)?;
        self.erase(id).map_err(|_| messages::FORGET)
    }

    // Only called under the profile lease. A previous removal may have been
    // interrupted before its Keychain entry was erased.
    pub(super) fn prepare(
        &self,
        dir: &Path,
        id: &str,
        new: Option<Value>,
    ) -> Result<(), &'static str> {
        if new.is_some() {
            self.finish_pending_removal(dir, id)?;
        }
        let mut index = self.index.lock().unwrap();
        if let Some(mut profile) = new {
            if index.contains_key(id) {
                return Err(messages::DUPLICATE);
            }
            // Markers prove an old node is ours. Without both markers only key
            // files are removed during removal; foreign data stays unclaimed.
            lifecycle::reset_cache(dir).map_err(|_| SAVE)?;
            private_dir(dir).map_err(|_| SAVE)?;
            let state = dir.join("node");
            private_dir(&state).map_err(|_| SAVE)?;
            if contains_credentials(dir).map_err(|_| SAVE)? {
                return Err(SAVE);
            }
            // Bind only an empty node before publishing so a failed Keychain
            // write leaves a cache that can be safely retried.
            lifecycle::bind_cache(dir).map_err(|_| SAVE)?;
            profile["identity"] = Value::Null;
            let mut next = index.clone();
            next.insert(id.to_owned(), profile);
            self.commit(&mut index, next)?;
        } else {
            let (provider, identity) = {
                let entry = index.get(id).ok_or(READ)?;
                if is_removing(entry) {
                    return Err(messages::REMOVING);
                }
                (
                    entry["provider"].as_str().unwrap().to_owned(),
                    entry["identity"].as_str().map(str::to_owned),
                )
            };
            drop(index);
            private_dir(dir).map_err(|_| SAVE)?;
            let state = dir.join("node");
            private_dir(&state).map_err(|_| SAVE)?;
            lifecycle::bind_cache(dir).map_err(|_| SAVE)?;
            let file = state.join(filename(&provider));
            // The Keychain is authoritative. Never promote unverified cache
            // contents during restore. An interrupted enrollment can leave an
            // empty FileStore, so let its SDK start fresh if no snapshot exists.
            match identity {
                None => remove_restored_file(dir, &file).map_err(|_| READ)?,
                Some(data) => {
                    restore_file(dir, &state, &file, &provider, &data).map_err(|_| SAVE)?
                }
            }
        }
        Ok(())
    }

    fn snapshot(&self, id: &str, state: &Path, stopping: bool) -> Result<(), &'static str> {
        let mut index = self.index.lock().unwrap();
        // A late monitor callback must never recreate an erased membership.
        let Some(entry) = index.get(id) else {
            return Ok(());
        };
        if is_removing(entry) {
            return Ok(());
        }
        let provider = entry["provider"].as_str().unwrap();
        let data = match fs::read_to_string(state.join(filename(provider))) {
            Err(e)
                if stopping
                    && entry["identity"].is_null()
                    && e.kind() == io::ErrorKind::NotFound =>
            {
                return Ok(());
            }
            result => result.map_err(|_| SAVE)?,
        };
        // tsnet creates an empty FileStore before registering its machine.
        // A quick suspend/resume can stop the first worker at this point.
        if stopping
            && entry["identity"].is_null()
            && provider == "tailscale"
            && serde_json::from_str::<Index>(&data).is_ok_and(|map| map.is_empty())
        {
            return Ok(());
        }
        if entry["identity"] == data {
            return Ok(());
        }
        if !valid(provider, &data) {
            return Err(SAVE);
        }
        let mut next = index.clone();
        next[id]["identity"] = Value::String(data);
        self.commit(&mut index, next)
    }

    pub(super) fn erase(&self, id: &str) -> Result<(), &'static str> {
        let mut index = self.index.lock().unwrap();
        let mut next = index.clone();
        next.remove(id);
        self.commit(&mut index, next).map_err(|_| REMOVE)
    }

    pub(super) fn mark_removing(&self, id: &str) -> Result<(), &'static str> {
        let mut index = self.index.lock().unwrap();
        let Some(entry) = index.get(id) else {
            return Err(REMOVE);
        };
        if is_removing(entry) {
            return Ok(());
        }
        let mut next = index.clone();
        next[id]["removing"] = Value::Bool(true);
        self.commit(&mut index, next).map_err(|_| REMOVE)
    }

    pub(super) fn erase_membership(
        &self,
        dir: &Path,
        id: &str,
        provider: &str,
    ) -> Result<(), &'static str> {
        let entry = self.index.lock().unwrap().get(id).cloned();
        let Some(entry) = entry else {
            return Ok(());
        };
        if entry["provider"].as_str() != Some(provider) {
            return Err(messages::FORGET);
        }
        cleanup_identity(dir, provider, entry["identity"].as_str())
            .map_err(|_| messages::FORGET)?;
        self.erase(id).map_err(|_| messages::FORGET)
    }

    fn pending_removals(&self) -> Vec<(String, String, Option<String>)> {
        self.index
            .lock()
            .unwrap()
            .iter()
            .filter(|(_, entry)| is_removing(entry))
            .map(|(id, entry)| {
                (
                    id.clone(),
                    entry["provider"].as_str().unwrap().to_owned(),
                    entry["identity"].as_str().map(str::to_owned),
                )
            })
            .collect()
    }
}

// Finish interrupted removals before the member list is shown. A failed
// entry stays marked and filtered; it never blocks another network.
#[cfg(any(target_os = "tvos", test))]
pub(super) fn recover(root: &Path, store: &Store) {
    for (id, provider, identity) in store.pending_removals() {
        let dir = root.join(&id);
        let result = cleanup_identity(&dir, &provider, identity.as_deref())
            .map_err(|_| messages::FORGET)
            .and_then(|()| store.erase(&id).map_err(|_| messages::FORGET));
        if let Err(error) = result {
            eprintln!("nightjar: could not finish private network removal: {error}");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Barrier;

    #[derive(Default)]
    struct Mock {
        bytes: Mutex<Option<Vec<u8>>>,
        fail: AtomicBool,
    }

    impl Mock {
        fn open(self: &Arc<Self>) -> Store {
            let mock = self.clone();
            Store::load(
                |key| {
                    assert_eq!(key, KEY);
                    Ok(self.bytes.lock().unwrap().clone())
                },
                move |key, data| {
                    assert_eq!(key, KEY);
                    if mock.fail.load(Ordering::Acquire) {
                        return false;
                    }
                    *mock.bytes.lock().unwrap() = Some(data.to_vec());
                    true
                },
            )
            .unwrap()
        }
    }

    fn fixture() -> PathBuf {
        std::env::temp_dir().canonicalize().unwrap().join(format!(
            "network-test-{:x}",
            u64::from_ne_bytes(crypto::random())
        ))
    }

    fn enroll(store: &Store, dir: &Path, provider: &str, network: &str) -> String {
        let id = selector(provider, network);
        let profile = json!({"provider":provider,"network":network,"acceptRoutes":true});
        store.prepare(dir, &id, Some(profile)).unwrap();
        id
    }

    const PROVIDERS: [(&str, &str); 2] = [("tailscale", ""), ("zerotier", "1122334455667788")];

    fn test_identity(provider: &str, tag: u8) -> String {
        match provider {
            "tailscale" => {
                let value = (b'A' + tag % 26) as char;
                json!({
                    "_machinekey": value.to_string().repeat(96),
                    "profile-1": "a".repeat(64),
                })
                .to_string()
            }
            "zerotier" => {
                let alphabet = b"0123456789abcdef";
                let public = alphabet[usize::from(tag) % 16] as char;
                let secret = alphabet[(usize::from(tag) + 7) % 16] as char;
                format!(
                    "123456abcd:0:{}:{}",
                    public.to_string().repeat(128),
                    secret.to_string().repeat(128)
                )
            }
            _ => unreachable!(),
        }
    }

    fn leaked_store(mock: &Arc<Mock>) -> &'static Store {
        Box::leak(Box::new(mock.open()))
    }

    fn tvos_profile(
        root: &Path,
        id: &str,
        provider: &str,
        network: &str,
        life: fs::File,
    ) -> Arc<Profile> {
        Arc::new(Profile {
            id: id.to_owned(),
            provider: provider.into(),
            config: Config {
                library: root.join("missing.dll"),
                state: root.join(id).join("node"),
                port: PORT,
                network: network.into(),
                hostname: "rubylight".into(),
                planet: None,
                accept_routes: Default::default(),
                stop: Arc::new(AtomicBool::new(false)),
                refresh_login: Arc::new(AtomicBool::new(false)),
                login_seq: Arc::new(AtomicU64::new(0)),
            },
            status: Mutex::new(Status::Connecting),
            socket: RwLock::new(None),
            routes: routing::Routes::new(),
            removing: AtomicBool::new(false),
            ready: true,
            _lease: Some(lifecycle::Lease::keychain(life)),
            worker: Mutex::new(None),
        })
    }

    fn tvos_registry(
        root: &Path,
        store: &'static Store,
        profiles: Vec<Arc<Profile>>,
    ) -> &'static Registry {
        Box::leak(Box::new(Registry {
            root: root.to_owned(),
            host: true,
            keychain: Some(store),
            hostname: "rubylight".into(),
            enabled: AtomicBool::new(false),
            edits: Mutex::new(()),
            profiles: Mutex::new(profiles),
        }))
    }

    fn enroll_tvos(
        root: &Path,
        store: &'static Store,
        provider: &str,
        network: &str,
    ) -> (&'static Registry, Arc<Profile>) {
        let id = selector(provider, network);
        fs::create_dir_all(root).unwrap();
        let life = lifecycle::lease(root, &id).unwrap();
        let profile = json!({
            "provider": provider,
            "network": network,
            "acceptRoutes": false,
        });
        store.prepare(&root.join(&id), &id, Some(profile)).unwrap();
        let p = tvos_profile(root, &id, provider, network, life);
        let reg = tvos_registry(root, store, vec![p.clone()]);
        (reg, p)
    }

    fn restore_tvos(
        root: &Path,
        store: &'static Store,
        provider: &str,
        network: &str,
    ) -> Result<(&'static Registry, Arc<Profile>), &'static str> {
        let id = selector(provider, network);
        fs::create_dir_all(root).unwrap();
        let life = lifecycle::lease(root, &id).unwrap();
        store.prepare(&root.join(&id), &id, None)?;
        let p = tvos_profile(root, &id, provider, network, life);
        Ok((tvos_registry(root, store, vec![p.clone()]), p))
    }

    fn close(reg: &'static Registry, p: Arc<Profile>) {
        reg.profiles.lock().unwrap().clear();
        drop(p);
    }

    fn save_key(store: &Store, p: &Profile, provider: &str, identity: &str) {
        fs::write(p.config.state.join(filename(provider)), identity).unwrap();
        store.snapshot(&p.id, &p.config.state, false).unwrap();
    }

    fn has_key_under(root: &Path, provider: &str, identity: &str) -> bool {
        let meta = match root.symlink_metadata() {
            Ok(meta) => meta,
            Err(_) => return false,
        };
        if meta.is_file() {
            return fs::read(root).is_ok_and(|bytes| matches_identity(provider, identity, &bytes));
        }
        if !meta.is_dir() {
            return false;
        }
        fs::read_dir(root).is_ok_and(|entries| {
            entries
                .flatten()
                .any(|entry| has_key_under(&entry.path(), provider, identity))
        })
    }

    fn member_list(mock: &Arc<Mock>) -> Vec<(String, String, bool)> {
        mock.open().members()
    }

    fn key_file(state: &Path, provider: &str) -> PathBuf {
        state.join(filename(provider))
    }

    #[test]
    fn subnet_route_changes_survive_reopen_per_membership_and_failed_writes() {
        let root = fixture();
        let mock = Arc::new(Mock::default());
        let store = mock.open();
        let a = "1122334455667788";
        let b = "1122334455667789";
        enroll(&store, &root.join("a"), "zerotier", a);
        let id = enroll(&store, &root.join("b"), "zerotier", b);
        store.set_routes(&id, false).unwrap();
        mock.fail.store(true, Ordering::Release);
        assert_eq!(store.set_routes(&id, true), Err(SAVE));
        mock.fail.store(false, Ordering::Release);
        let members = mock.open().members();
        assert!(members.contains(&("zerotier".into(), a.into(), true)));
        assert!(members.contains(&("zerotier".into(), b.into(), false)));
        assert_eq!(store.members(), members);
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn restores_only_identities_after_eviction_and_retries_failed_stop() {
        let root = fixture();
        let mock = Arc::new(Mock::default());
        let store = mock.open();
        let ts = root.join("ts");
        let zt = root.join("zt");
        let a = enroll(&store, &ts, "tailscale", "");
        let b = enroll(&store, &zt, "zerotier", "abcd123456781234");
        let state =
            json!({"_machinekey": "Z".repeat(96), "profile-1": "a".repeat(32 * 1024)}).to_string();
        let secret = format!("123456abcd:0:{}:{}", "a".repeat(128), "b".repeat(128));
        fs::write(ts.join("node/tailscaled.state"), &state).unwrap();
        fs::write(zt.join("node/identity.secret"), &secret).unwrap();
        fs::write(zt.join("node/roots"), "unrelated").unwrap();
        store.snapshot(&a, &ts.join("node"), false).unwrap();
        store.snapshot(&b, &zt.join("node"), false).unwrap();
        mock.fail.store(true, Ordering::Release);
        // No write for an unchanged snapshot.
        store.snapshot(&a, &ts.join("node"), false).unwrap();
        let rotated = state.replace("aaaa", "cccc");
        fs::write(ts.join("node/tailscaled.state"), &rotated).unwrap();
        assert_eq!(store.snapshot(&a, &ts.join("node"), true), Err(SAVE));
        assert_eq!(store.erase(&b), Err(REMOVE));
        assert_eq!(mock.open().members().len(), 2);
        mock.fail.store(false, Ordering::Release);
        // A later successful worker snapshot commits the rotation.
        store.snapshot(&a, &ts.join("node"), true).unwrap();
        // A reset cache must never replace a good device identity.
        fs::write(ts.join("node/tailscaled.state"), "{}").unwrap();
        fs::write(zt.join("node/identity.secret"), "a:0:b:c").unwrap();
        let recovering = mock.open();
        recovering.prepare(&ts, &a, None).unwrap();
        recovering.prepare(&zt, &b, None).unwrap();
        assert_eq!(
            fs::read_to_string(ts.join("node/tailscaled.state")).unwrap(),
            rotated
        );
        assert_eq!(
            fs::read_to_string(zt.join("node/identity.secret")).unwrap(),
            secret
        );
        let incomplete = json!({"_machinekey": "A".repeat(96)}).to_string();
        fs::write(ts.join("node/tailscaled.state"), incomplete).unwrap();
        recovering.prepare(&ts, &a, None).unwrap();
        assert_eq!(
            fs::read_to_string(ts.join("node/tailscaled.state")).unwrap(),
            rotated
        );
        fs::remove_dir_all(&root).unwrap();
        let restored = mock.open();
        restored.prepare(&ts, &a, None).unwrap();
        restored.prepare(&zt, &b, None).unwrap();
        assert_eq!(
            fs::read_to_string(ts.join("node/tailscaled.state")).unwrap(),
            rotated
        );
        assert_eq!(
            fs::read_to_string(zt.join("node/identity.secret")).unwrap(),
            secret
        );
        assert!(!zt.join("node/roots").exists());
        fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn removal_wins_against_concurrent_and_late_snapshots() {
        let dir = fixture();
        let mock = Arc::new(Mock::default());
        let store = mock.open();
        let id = enroll(&store, &dir, "tailscale", "");
        let state = dir.join("node");
        store.snapshot(&id, &state, true).unwrap();
        fs::write(state.join("tailscaled.state"), "{}").unwrap();
        // Shutdown must allow the foreground callback to restart this profile.
        store.snapshot(&id, &state, true).unwrap();
        mock.open().prepare(&dir, &id, None).unwrap();
        assert!(!state.join("tailscaled.state").exists());
        fs::write(
            state.join("tailscaled.state"),
            json!({"_machinekey": "Z".repeat(96)}).to_string(),
        )
        .unwrap();
        // A temporary Keychain error must not consume the sign-in prompt.
        mock.fail.store(true, Ordering::Release);
        let mut retries = 0;
        assert!(save_prompt(
            || store.snapshot(&id, &state, false),
            |_| {
                retries += 1;
                mock.fail.store(false, Ordering::Release);
                true
            }
        ));
        assert_eq!(retries, 1);
        assert!(!save_prompt(|| Err(SAVE), |_| false));
        let start = Barrier::new(2);
        thread::scope(|scope| {
            scope.spawn(|| {
                start.wait();
                store.snapshot(&id, &state, false).unwrap();
            });
            start.wait();
            store.erase(&id).unwrap();
        });
        store.snapshot(&id, &state, true).unwrap();
        let restored = mock.open();
        assert!(restored.members().is_empty());
        // Crash before cache deletion, then explicit reenrollment.
        enroll(&restored, &dir, "tailscale", "");
        assert!(!state.join("tailscaled.state").exists());
        fs::remove_dir_all(&dir).unwrap();
    }

    // Before the SDK starts, the ownership witness is the only file.
    fn witness(node: &Path) -> PathBuf {
        let mut files = node.read_dir().unwrap();
        let file = files.next().unwrap().unwrap().path();
        assert!(file.is_file() && files.next().is_none());
        file
    }

    #[test]
    fn reenrollment_resets_only_the_node_even_after_a_failed_commit() {
        let dir = fixture();
        let mock = Arc::new(Mock::default());
        let store = mock.open();
        let network = "abcd123456781234";
        let id = enroll(&store, &dir, "zerotier", network);
        let state = dir.join("node");
        let marker = witness(&state);
        let files = ["planet", "removing.json", "profile.json", "restored/note"];
        fs::create_dir(dir.join("restored")).unwrap();
        for name in files {
            fs::write(dir.join(name), name).unwrap();
        }
        // Only the Keychain is authoritative on tvOS, including on restore.
        let profile = json!({"provider":"zerotier","network":network,"acceptRoutes":true});
        fs::write(state.join("identity.secret"), "old").unwrap();
        assert_eq!(
            store.prepare(&dir, &id, Some(profile.clone())),
            Err(messages::DUPLICATE)
        );
        assert!(state.join("identity.secret").exists());
        store.erase(&id).unwrap();
        mock.fail.store(true, Ordering::Release);
        assert_eq!(store.prepare(&dir, &id, Some(profile)), Err(SAVE));
        assert!(mock.open().members().is_empty());
        assert!(!state.join("identity.secret").exists());

        mock.fail.store(false, Ordering::Release);
        fs::write(state.join("identity.public"), "stale").unwrap();
        assert_eq!(enroll(&mock.open(), &dir, "zerotier", network), id);
        assert_eq!(witness(&state), marker);
        let recovered = mock.open();
        recovered.prepare(&dir, &id, None).unwrap();
        assert_eq!(
            recovered.members(),
            [("zerotier".into(), network.into(), true)]
        );
        for name in files {
            assert_eq!(fs::read_to_string(dir.join(name)).unwrap(), name);
        }
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn reenrollment_after_restart_never_claims_a_replacement_node() {
        let dir = fixture();
        let mock = Arc::new(Mock::default());
        let store = mock.open();
        let id = enroll(&store, &dir, "tailscale", "");
        store.erase(&id).unwrap();
        // The Keychain deletion survived, but cleanup did not. A restore
        // replaced the node before Nightjar next acquired the profile lease.
        let state = dir.join("node");
        let original = dir.join("original");
        fs::rename(&state, &original).unwrap();
        fs::create_dir(&state).unwrap();
        let restored = state.join("tailscaled.state");
        fs::write(&restored, "restored").unwrap();
        let profile = json!({"provider":"tailscale","network":"","acceptRoutes":false});
        for copied in [false, true] {
            if copied {
                // A backup may restore copies of the original ownership files
                // without preserving the link between them.
                let marker = witness(&original);
                fs::copy(&marker, state.join(marker.file_name().unwrap())).unwrap();
            }
            for fail in [true, false] {
                mock.fail.store(fail, Ordering::Release);
                assert_eq!(
                    mock.open().prepare(&dir, &id, Some(profile.clone())),
                    Err(SAVE)
                );
                assert_eq!(fs::read(&restored).unwrap(), b"restored");
                assert!(mock.open().members().is_empty());
            }
        }

        // After tvOS evicts only the replacement directory, a fresh
        // enrollment can proceed without reviving the original identity.
        fs::remove_dir_all(&state).unwrap();
        assert_eq!(enroll(&mock.open(), &dir, "tailscale", ""), id);
        assert!(!restored.exists());
        assert_eq!(mock.open().members().len(), 1);
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn reenrollment_after_restart_preserves_a_relocated_membership() {
        let root = fixture();
        let mock = Arc::new(Mock::default());
        let store = mock.open();
        let id = selector("tailscale", "");
        let dir = root.join(&id);
        let other = root.join(selector("zerotier", "abcd123456781234"));
        enroll(&store, &dir, "tailscale", "");
        enroll(&store, &other, "zerotier", "abcd123456781234");
        fs::write(other.join("node/identity.secret"), "replacement").unwrap();
        store.erase(&id).unwrap();
        drop(store);

        // A same-volume rename preserves every identifier inside the tree.
        let original = root.join("original");
        fs::rename(&dir, &original).unwrap();
        fs::rename(&other, &dir).unwrap();
        fs::create_dir(&other).unwrap();
        let profile = json!({"provider":"tailscale","network":"","acceptRoutes":true});
        let result = mock.open().prepare(&dir, &id, Some(profile));
        let identity = fs::read(dir.join("node/identity.secret"));
        assert_eq!(result, Err(SAVE));
        assert_eq!(identity.unwrap(), b"replacement");
        assert_eq!(mock.open().members().len(), 1);

        fs::remove_dir(&other).unwrap();
        fs::rename(&dir, &other).unwrap();
        fs::rename(&original, &dir).unwrap();
        assert_eq!(enroll(&mock.open(), &dir, "tailscale", ""), id);
        assert_eq!(mock.open().members().len(), 2);
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn removal_deletes_key_copies_and_clears_verified_node() {
        for (provider, network) in PROVIDERS {
            let root = fixture();
            let mock = Arc::new(Mock::default());
            let store = leaked_store(&mock);
            let (reg, p) = enroll_tvos(&root, store, provider, network);
            let id = p.id.clone();
            let dir = root.join(&id);
            let identity = test_identity(provider, 1);
            save_key(store, &p, provider, &identity);
            let temp = match provider {
                "tailscale" => "tailscaled.state.tmp1234",
                _ => "identity.secret.tmp1234",
            };
            fs::write(p.config.state.join(temp), &identity).unwrap();
            fs::write(p.config.state.join("restoring"), &identity).unwrap();
            fs::write(p.config.state.join("identity.public"), "public").unwrap();
            fs::create_dir(p.config.state.join("peers.d")).unwrap();
            fs::write(p.config.state.join("peers.d/peer"), "peer").unwrap();
            fs::write(p.config.state.join("notes"), "keep me").unwrap();
            fs::create_dir_all(dir.join("archive")).unwrap();
            fs::write(dir.join("archive/note"), "outside").unwrap();

            reg.remove_keychain(&id, Duration::ZERO).unwrap();
            assert!(member_list(&mock).is_empty());
            assert!(!p.config.state.exists());
            assert!(!has_key_under(&root, provider, &identity));
            assert_eq!(
                fs::read_to_string(dir.join("archive/note")).unwrap(),
                "outside"
            );
            drop(p);
            fs::remove_dir_all(&root).unwrap();
        }
    }

    #[test]
    fn missing_markers_delete_key_by_content_and_preserve_foreign_files() {
        for (provider, network) in PROVIDERS {
            for lost in ["inner", "outer", "both"] {
                for lose_after_restore in [false, true] {
                    let root = fixture();
                    let mock = Arc::new(Mock::default());
                    let store = leaked_store(&mock);
                    let (reg, p) = enroll_tvos(&root, store, provider, network);
                    let id = p.id.clone();
                    let dir = root.join(&id);
                    let state = dir.join("node");
                    let identity = test_identity(provider, 2);
                    let other = test_identity(provider, 3);
                    save_key(store, &p, provider, &identity);
                    let temp = match provider {
                        "tailscale" => "tailscaled.state.tmp777",
                        _ => "identity.secret.tmp777",
                    };
                    fs::write(state.join(temp), &identity).unwrap();
                    fs::write(state.join("restoring"), &identity).unwrap();
                    fs::write(state.join("notes"), "keep me").unwrap();
                    fs::create_dir(dir.join("archive")).unwrap();
                    fs::write(dir.join("archive/note"), "archive").unwrap();
                    fs::write(dir.join("archive/other"), &other).unwrap();
                    let inner = state.join(".rubylight-node");
                    let outer = dir.join(".rubylight-node");

                    let drop_markers = || {
                        if lost != "outer" {
                            fs::remove_file(&inner).unwrap();
                        }
                        if lost != "inner" {
                            fs::remove_file(&outer).unwrap();
                        }
                    };
                    // `lost` names the marker that is gone.
                    if lose_after_restore {
                        close(reg, p);
                        if lost != "outer" {
                            fs::remove_file(&inner).unwrap();
                        }
                        if lost != "inner" {
                            fs::remove_file(&outer).unwrap();
                        }
                        let (reg, p) = restore_tvos(&root, store, provider, network).unwrap();
                        assert_eq!(inner.exists(), lost == "outer");
                        assert_eq!(outer.exists(), lost == "inner");
                        reg.remove_keychain(&id, Duration::ZERO).unwrap();
                        drop(p);
                    } else {
                        drop_markers();
                        reg.remove_keychain(&id, Duration::ZERO).unwrap();
                        drop(p);
                    }
                    assert!(member_list(&mock).is_empty());
                    assert!(!has_key_under(&root, provider, &identity));
                    assert!(has_key_under(&root, provider, &other));
                    assert!(fs::read(dir.join("archive/other")).unwrap() == other.as_bytes());
                    assert_eq!(fs::read_to_string(state.join("notes")).unwrap(), "keep me");
                    assert_eq!(
                        fs::read_to_string(dir.join("archive/note")).unwrap(),
                        "archive"
                    );
                    fs::remove_dir_all(&root).unwrap();
                }
            }
        }
    }

    #[cfg(unix)]
    #[test]
    fn restoring_unchanged_key_uses_no_disk_write() {
        use std::os::unix::fs::MetadataExt;
        let dir = fixture();
        let mock = Arc::new(Mock::default());
        let store = mock.open();
        let id = enroll(&store, &dir, "tailscale", "");
        let state = dir.join("node/tailscaled.state");
        fs::write(&state, json!({"_machinekey": "Z".repeat(96)}).to_string()).unwrap();
        store.snapshot(&id, &dir.join("node"), true).unwrap();
        store.prepare(&dir, &id, None).unwrap();
        let before = fs::metadata(&state).unwrap().ino();
        store.prepare(&dir, &id, None).unwrap();
        assert_eq!(fs::metadata(&state).unwrap().ino(), before);
        fs::remove_dir_all(&dir).unwrap();
    }

    fn stored_entry(mock: &Arc<Mock>, id: &str) -> Option<Value> {
        let bytes = mock.bytes.lock().unwrap();
        let value: Value = serde_json::from_slice(bytes.as_ref()?).ok()?;
        value.get(id).cloned()
    }

    fn truncated_identity(provider: &str, identity: &str, key_chars: usize) -> String {
        match provider {
            "tailscale" => {
                let key = machine_key(identity).unwrap();
                let start = identity.find(&key).unwrap();
                identity[..start + key_chars].to_owned()
            }
            "zerotier" => {
                let start = zerotier_public_start(identity).unwrap();
                identity[..start + key_chars].to_owned()
            }
            _ => unreachable!(),
        }
    }

    #[test]
    fn removal_crash_at_every_step_finishes_at_next_start() {
        for (provider, network) in PROVIDERS {
            for step in [
                "before_mark",
                "after_mark",
                "after_stop",
                "during_delete",
                "after_delete",
                "after_clear",
                "after_erase",
            ] {
                let root = fixture();
                let mock = Arc::new(Mock::default());
                let store = leaked_store(&mock);
                let (reg, p) = enroll_tvos(&root, store, provider, network);
                let id = p.id.clone();
                let dir = root.join(&id);
                let state = dir.join("node");
                let identity = test_identity(provider, 4);
                save_key(store, &p, provider, &identity);
                fs::write(state.join("restoring"), &identity).unwrap();
                fs::write(state.join("notes"), "keep me").unwrap();
                fs::create_dir(dir.join("archive")).unwrap();
                fs::write(dir.join("archive/note"), "archive").unwrap();

                match step {
                    "before_mark" => {}
                    "after_mark" | "after_stop" => {
                        store.mark_removing(&id).unwrap();
                    }
                    "during_delete" => {
                        store.mark_removing(&id).unwrap();
                        fs::remove_file(key_file(&state, provider)).unwrap();
                    }
                    "after_delete" => {
                        store.mark_removing(&id).unwrap();
                        fs::remove_file(key_file(&state, provider)).unwrap();
                        fs::remove_file(state.join("restoring")).unwrap();
                    }
                    "after_clear" => {
                        store.mark_removing(&id).unwrap();
                        cleanup_identity(&dir, provider, Some(&identity)).unwrap();
                    }
                    "after_erase" => {
                        store.mark_removing(&id).unwrap();
                        cleanup_identity(&dir, provider, Some(&identity)).unwrap();
                        store.erase(&id).unwrap();
                    }
                    _ => unreachable!(),
                }
                close(reg, p);
                let store = leaked_store(&mock);
                recover(&root, store);
                assert_eq!(
                    fs::read_to_string(dir.join("archive/note")).unwrap(),
                    "archive"
                );
                if step == "before_mark" {
                    assert_eq!(member_list(&mock).len(), 1);
                    assert!(key_file(&state, provider).is_file());
                    let (reg, p) = restore_tvos(&root, store, provider, network).unwrap();
                    reg.remove_keychain(&id, Duration::ZERO).unwrap();
                    drop(p);
                } else {
                    assert!(member_list(&mock).is_empty());
                    assert!(!has_key_under(&root, provider, &identity));
                    assert!(stored_entry(&mock, &id).is_none());
                    assert!(!state.exists());
                }
                fs::remove_dir_all(&root).unwrap();
            }
        }
    }

    #[test]
    fn restore_crash_at_every_step_recovers_and_removes_cleanly() {
        for (provider, network) in PROVIDERS {
            for step in [
                "before_restore",
                "markers_only",
                "temp_written",
                "key_without_markers",
                "after_restore",
            ] {
                let root = fixture();
                let mock = Arc::new(Mock::default());
                let store = leaked_store(&mock);
                let (reg, p) = enroll_tvos(&root, store, provider, network);
                let id = p.id.clone();
                let dir = root.join(&id);
                let state = dir.join("node");
                let identity = test_identity(provider, 6);
                save_key(store, &p, provider, &identity);
                close(reg, p);
                fs::remove_dir_all(&dir).unwrap();

                match step {
                    "before_restore" => {}
                    "markers_only" => {
                        fs::create_dir_all(&state).unwrap();
                        lifecycle::bind_cache(&dir).unwrap();
                    }
                    "temp_written" => {
                        fs::create_dir_all(&state).unwrap();
                        lifecycle::bind_cache(&dir).unwrap();
                        fs::write(state.join("restoring"), &identity).unwrap();
                    }
                    "key_without_markers" => {
                        fs::create_dir_all(&state).unwrap();
                        fs::write(key_file(&state, provider), &identity).unwrap();
                        fs::write(state.join("notes"), "keep me").unwrap();
                    }
                    "after_restore" => {
                        let (reg, p) = restore_tvos(&root, store, provider, network).unwrap();
                        close(reg, p);
                    }
                    _ => unreachable!(),
                }

                let store = leaked_store(&mock);
                fs::create_dir_all(dir.join("archive")).unwrap();
                fs::write(dir.join("archive/note"), "archive").unwrap();
                let (reg, p) = restore_tvos(&root, store, provider, network).unwrap();
                assert!(fs::read(key_file(&state, provider)).unwrap() == identity.as_bytes());
                assert_eq!(member_list(&mock).len(), 1);
                assert!(!state.join("restoring").exists());
                if step == "key_without_markers" {
                    assert!(!dir.join(".rubylight-node").exists());
                    assert!(!state.join(".rubylight-node").exists());
                    assert_eq!(fs::read_to_string(state.join("notes")).unwrap(), "keep me");
                }
                reg.remove_keychain(&id, Duration::ZERO).unwrap();
                assert!(member_list(&mock).is_empty());
                assert!(!has_key_under(&root, provider, &identity));
                assert_eq!(
                    fs::read_to_string(dir.join("archive/note")).unwrap(),
                    "archive"
                );
                if step == "key_without_markers" {
                    assert_eq!(fs::read_to_string(state.join("notes")).unwrap(), "keep me");
                } else {
                    assert!(!state.exists());
                }
                drop(p);
                fs::remove_dir_all(&root).unwrap();
            }
        }
    }

    #[test]
    fn truncated_temporary_key_files_follow_the_content_rule() {
        for (provider, network) in PROVIDERS {
            let root = fixture();
            let mock = Arc::new(Mock::default());
            let store = leaked_store(&mock);
            let (reg, p) = enroll_tvos(&root, store, provider, network);
            let id = p.id.clone();
            let dir = root.join(&id);
            let state = dir.join("node");
            let identity = test_identity(provider, 1);
            let other = test_identity(provider, 5);
            save_key(store, &p, provider, &identity);

            let full_temp = state.join("full-temp");
            let restoring = state.join("restoring");
            let short = state.join("short");
            let other_full = state.join("other-full");
            let other_partial = state.join("other-partial");
            let foreign = state.join("foreign");
            fs::write(&full_temp, &identity).unwrap();
            fs::write(&restoring, truncated_identity(provider, &identity, 40)).unwrap();
            fs::write(&short, truncated_identity(provider, &identity, 10)).unwrap();
            fs::write(&other_full, &other).unwrap();
            fs::write(&other_partial, truncated_identity(provider, &other, 40)).unwrap();
            fs::write(&foreign, "not a key").unwrap();
            fs::remove_file(dir.join(".rubylight-node")).unwrap();
            fs::remove_file(state.join(".rubylight-node")).unwrap();

            reg.remove_keychain(&id, Duration::ZERO).unwrap();
            assert!(member_list(&mock).is_empty());
            assert!(!key_file(&state, provider).exists());
            assert!(!full_temp.exists());
            assert!(!restoring.exists());
            assert!(short.is_file());
            assert!(other_full.is_file());
            assert!(other_partial.is_file());
            assert!(fs::read_to_string(&foreign).unwrap() == "not a key");
            assert!(!has_key_under(&root, provider, &identity));
            assert!(fs::read(&other_full).unwrap() == other.as_bytes());
            drop(p);
            fs::remove_dir_all(&root).unwrap();
        }
    }

    #[cfg(unix)]
    #[test]
    fn cleanup_never_follows_links() {
        use std::os::unix::fs::symlink;

        for (provider, network) in PROVIDERS {
            let root = fixture();
            let outside = root.with_file_name(format!(
                "outside-{:x}",
                u64::from_ne_bytes(crypto::random())
            ));
            fs::create_dir_all(outside.join("nested")).unwrap();
            let mock = Arc::new(Mock::default());
            let store = leaked_store(&mock);
            let (reg, p) = enroll_tvos(&root, store, provider, network);
            let id = p.id.clone();
            let dir = root.join(&id);
            let state = dir.join("node");
            let identity = test_identity(provider, 2);
            save_key(store, &p, provider, &identity);
            fs::write(outside.join("secret"), &identity).unwrap();
            fs::write(outside.join("nested/key"), &identity).unwrap();
            fs::write(key_file(&state, provider), &identity).unwrap();
            symlink(outside.join("secret"), state.join("linked-file")).unwrap();
            symlink(&outside, state.join("linked-dir")).unwrap();
            symlink(&outside, dir.join("linked-archive")).unwrap();
            fs::create_dir(dir.join("archive")).unwrap();
            fs::write(dir.join("archive/key"), &identity).unwrap();
            fs::write(dir.join("archive/keep"), "keep me").unwrap();
            fs::remove_file(dir.join(".rubylight-node")).unwrap();
            fs::remove_file(state.join(".rubylight-node")).unwrap();

            reg.remove_keychain(&id, Duration::ZERO).unwrap();
            assert!(member_list(&mock).is_empty());
            assert!(!has_key_under(&root, provider, &identity));
            assert!(!key_file(&state, provider).exists());
            assert!(!dir.join("archive/key").exists());
            assert_eq!(
                fs::read_to_string(dir.join("archive/keep")).unwrap(),
                "keep me"
            );
            assert!(state.join("linked-file").symlink_metadata().is_ok());
            assert!(state.join("linked-dir").symlink_metadata().is_ok());
            assert!(dir.join("linked-archive").symlink_metadata().is_ok());
            assert!(fs::read(outside.join("secret")).unwrap() == identity.as_bytes());
            assert!(fs::read(outside.join("nested/key")).unwrap() == identity.as_bytes());
            drop(p);
            fs::remove_dir_all(&root).unwrap();
            fs::remove_dir_all(&outside).unwrap();
        }

        // A network folder replaced by a link is never traversed.
        let root = fixture();
        let outside = root.with_file_name(format!(
            "outside-{:x}",
            u64::from_ne_bytes(crypto::random())
        ));
        fs::create_dir_all(&outside).unwrap();
        let mock = Arc::new(Mock::default());
        let store = leaked_store(&mock);
        let (reg, p) = enroll_tvos(&root, store, "tailscale", "");
        let id = p.id.clone();
        let dir = root.join(&id);
        let identity = test_identity("tailscale", 4);
        save_key(store, &p, "tailscale", &identity);
        close(reg, p);
        fs::write(outside.join("key"), &identity).unwrap();
        fs::remove_dir_all(&dir).unwrap();
        symlink(&outside, &dir).unwrap();
        let life = lifecycle::lease(&root, &id).unwrap();
        let p = tvos_profile(&root, &id, "tailscale", "", life);
        let reg = tvos_registry(&root, store, vec![p.clone()]);
        reg.remove_keychain(&id, Duration::ZERO).unwrap();
        assert!(member_list(&mock).is_empty());
        assert!(fs::read(outside.join("key")).unwrap() == identity.as_bytes());
        assert!(dir.symlink_metadata().is_ok());
        drop(p);
        fs::remove_dir_all(&root).unwrap();
        fs::remove_dir_all(&outside).unwrap();
    }

    #[test]
    fn replaced_folder_and_another_network_key_are_preserved() {
        for (provider, network) in PROVIDERS {
            let root = fixture();
            let mock = Arc::new(Mock::default());
            let store = leaked_store(&mock);
            let other_network = if provider == "tailscale" {
                "https://other.invalid"
            } else {
                "2233445566778899"
            };
            let (reg_a, p_a) = enroll_tvos(&root, store, provider, network);
            let (reg_b, p_b) = enroll_tvos(&root, store, provider, other_network);
            let id_a = p_a.id.clone();
            let id_b = p_b.id.clone();
            let dir_a = root.join(&id_a);
            let state_a = dir_a.join("node");
            let key_a = test_identity(provider, 1);
            let key_b = test_identity(provider, 2);
            save_key(store, &p_a, provider, &key_a);
            save_key(store, &p_b, provider, &key_b);
            close(reg_b, p_b);

            // Replace A's node with a new directory holding B's key and A's
            // key under another name. The old outer marker no longer matches.
            fs::remove_dir_all(&state_a).unwrap();
            fs::create_dir_all(&state_a).unwrap();
            fs::write(key_file(&state_a, provider), &key_b).unwrap();
            fs::write(state_a.join("ours-later"), &key_a).unwrap();
            fs::write(state_a.join("keep"), "keep me").unwrap();

            reg_a.remove_keychain(&id_a, Duration::ZERO).unwrap();
            assert!(!has_key_under(&root, provider, &key_a));
            assert!(has_key_under(&root, provider, &key_b));
            assert!(fs::read(key_file(&state_a, provider)).unwrap() == key_b.as_bytes());
            assert_eq!(fs::read_to_string(state_a.join("keep")).unwrap(), "keep me");
            let members = member_list(&mock);
            assert_eq!(members.len(), 1);
            assert!(members[0].1 == other_network);
            assert!(stored_entry(&mock, &id_a).is_none());
            assert!(stored_entry(&mock, &id_b).is_some());
            drop(p_a);

            // Joining A again must not load B's identity from the same node.
            let life = lifecycle::lease(&root, &id_a).unwrap();
            let profile = json!({
                "provider": provider,
                "network": network,
                "acceptRoutes": false,
            });
            assert_eq!(
                store.prepare(&dir_a, &id_a, Some(profile)),
                Err(messages::SAVE)
            );
            assert!(has_key_under(&root, provider, &key_b));
            assert!(stored_entry(&mock, &id_a).is_none());
            drop(life);
            fs::remove_dir_all(&root).unwrap();
        }
    }

    #[test]
    fn damaged_or_stale_markers_are_no_proof_and_hide_nothing() {
        for (provider, network) in PROVIDERS {
            for mode in [
                "damaged_outer",
                "stale_outer",
                "stale_both",
                "damaged_inner",
            ] {
                let root = fixture();
                let mock = Arc::new(Mock::default());
                let store = leaked_store(&mock);
                let (reg, p) = enroll_tvos(&root, store, provider, network);
                let id = p.id.clone();
                let dir = root.join(&id);
                let state = dir.join("node");
                let identity = test_identity(provider, 7);
                save_key(store, &p, provider, &identity);
                fs::write(state.join("notes"), "keep me").unwrap();
                let outer = dir.join(".rubylight-node");
                let inner = state.join(".rubylight-node");
                let expected_marker = match mode {
                    "damaged_outer" => {
                        fs::write(&outer, "not a marker").unwrap();
                        b"not a marker".to_vec()
                    }
                    "stale_outer" | "stale_both" => {
                        let mut bytes = fs::read(&outer).unwrap();
                        let last = bytes.len() - 1;
                        bytes[last] = if bytes[last] == b'0' { b'1' } else { b'0' };
                        fs::write(&outer, &bytes).unwrap();
                        if mode == "stale_both" {
                            let mut inner_bytes = fs::read(&inner).unwrap();
                            let last = inner_bytes.len() - 1;
                            inner_bytes[last] = if inner_bytes[last] == b'0' {
                                b'1'
                            } else {
                                b'0'
                            };
                            fs::write(&inner, &inner_bytes).unwrap();
                        }
                        bytes
                    }
                    "damaged_inner" => {
                        fs::write(&inner, "bad").unwrap();
                        fs::read(&outer).unwrap()
                    }
                    _ => unreachable!(),
                };
                close(reg, p);
                let store = leaked_store(&mock);
                recover(&root, store);
                let (reg, p) = restore_tvos(&root, store, provider, network).unwrap();
                assert_eq!(member_list(&mock).len(), 1);
                assert!(fs::read(&outer).unwrap() == expected_marker);
                reg.remove_keychain(&id, Duration::ZERO).unwrap();
                assert!(member_list(&mock).is_empty());
                assert!(!has_key_under(&root, provider, &identity));
                assert!(stored_entry(&mock, &id).is_none());
                assert_eq!(fs::read_to_string(state.join("notes")).unwrap(), "keep me");
                assert_eq!(fs::read(&outer).unwrap(), expected_marker);
                drop(p);
                fs::remove_dir_all(&root).unwrap();
            }
        }
    }

    #[test]
    fn keychain_refusal_keeps_the_entry_and_removal_can_retry() {
        for (provider, network) in PROVIDERS {
            let root = fixture();
            let mock = Arc::new(Mock::default());
            let store = leaked_store(&mock);
            let (reg, p) = enroll_tvos(&root, store, provider, network);
            let id = p.id.clone();
            let dir = root.join(&id);
            let state = dir.join("node");
            let identity = test_identity(provider, 8);
            save_key(store, &p, provider, &identity);

            mock.fail.store(true, Ordering::Release);
            assert_eq!(
                reg.remove_keychain(&id, Duration::ZERO).unwrap_err(),
                messages::REMOVE
            );
            assert!(key_file(&state, provider).is_file());
            assert!(!p.removing.load(Ordering::Acquire));
            let entry = stored_entry(&mock, &id).unwrap();
            assert!(entry.get("removing").is_none());
            mock.fail.store(false, Ordering::Release);

            reg.remove_keychain(&id, Duration::ZERO).unwrap();
            assert!(member_list(&mock).is_empty());
            assert!(!has_key_under(&root, provider, &identity));
            assert!(stored_entry(&mock, &id).is_none());
            drop(p);
            fs::remove_dir_all(&root).unwrap();
        }

        // A Keychain that refuses the final erase keeps the pending entry,
        // reports failure and finishes on an explicit retry.
        for (provider, network) in PROVIDERS {
            let root = fixture();
            let mock = Arc::new(Mock::default());
            let store = leaked_store(&mock);
            let (reg, p) = enroll_tvos(&root, store, provider, network);
            let id = p.id.clone();
            let identity = test_identity(provider, 9);
            save_key(store, &p, provider, &identity);
            store.mark_removing(&id).unwrap();
            mock.fail.store(true, Ordering::Release);
            assert_eq!(
                reg.remove_keychain(&id, Duration::ZERO).unwrap_err(),
                messages::FORGET
            );
            assert!(stored_entry(&mock, &id).is_some_and(|entry| is_removing(&entry)));
            assert!(!has_key_under(&root, provider, &identity));
            assert!(member_list(&mock).is_empty());
            mock.fail.store(false, Ordering::Release);
            reg.remove_keychain(&id, Duration::ZERO).unwrap();
            assert!(stored_entry(&mock, &id).is_none());
            assert!(member_list(&mock).is_empty());
            drop(p);
            fs::remove_dir_all(&root).unwrap();
        }
    }

    #[test]
    fn failed_key_delete_keeps_the_entry_and_finishes_later() {
        for (provider, network) in PROVIDERS {
            let root = fixture();
            let mock = Arc::new(Mock::default());
            let store = leaked_store(&mock);
            let (reg, p) = enroll_tvos(&root, store, provider, network);
            let id = p.id.clone();
            let dir = root.join(&id);
            let state = dir.join("node");
            let identity = test_identity(provider, 10);
            save_key(store, &p, provider, &identity);
            fs::write(state.join("restoring"), &identity).unwrap();
            fail_delete(true);
            let result = reg.remove_keychain(&id, Duration::ZERO);
            fail_delete(false);
            assert_eq!(result.unwrap_err(), messages::FORGET);
            assert!(key_file(&state, provider).is_file());
            assert_eq!(member_list(&mock).len(), 0);
            assert!(stored_entry(&mock, &id).is_some_and(|entry| is_removing(&entry)));
            assert!(matches!(
                p.display_status(),
                Status::Error(messages::FORGET)
            ));

            reg.remove_keychain(&id, Duration::ZERO).unwrap();
            assert!(member_list(&mock).is_empty());
            assert!(!has_key_under(&root, provider, &identity));
            assert!(stored_entry(&mock, &id).is_none());
            drop(p);
            fs::remove_dir_all(&root).unwrap();
        }

        // The same failure during startup recovery leaves the entry pending
        // and can be retried on the next start.
        for (provider, network) in PROVIDERS {
            let root = fixture();
            let mock = Arc::new(Mock::default());
            let store = leaked_store(&mock);
            let (reg, p) = enroll_tvos(&root, store, provider, network);
            let id = p.id.clone();
            let identity = test_identity(provider, 11);
            save_key(store, &p, provider, &identity);
            store.mark_removing(&id).unwrap();
            close(reg, p);
            fail_delete(true);
            let store = leaked_store(&mock);
            recover(&root, store);
            fail_delete(false);
            assert!(stored_entry(&mock, &id).is_some_and(|entry| is_removing(&entry)));
            assert!(member_list(&mock).is_empty());
            assert!(has_key_under(&root, provider, &identity));
            recover(&root, store);
            assert!(stored_entry(&mock, &id).is_none());
            assert!(member_list(&mock).is_empty());
            assert!(!has_key_under(&root, provider, &identity));
            fs::remove_dir_all(&root).unwrap();
        }
    }

    #[test]
    fn full_disk_does_not_prevent_removal_or_recovery() {
        for (provider, network) in PROVIDERS {
            let root = fixture();
            let mock = Arc::new(Mock::default());
            let store = leaked_store(&mock);
            let (reg, p) = enroll_tvos(&root, store, provider, network);
            let id = p.id.clone();
            let dir = root.join(&id);
            let state = dir.join("node");
            let identity = test_identity(provider, 12);
            save_key(store, &p, provider, &identity);
            fs::write(state.join("restoring"), &identity).unwrap();
            fail_disk_writes(true);
            let result = reg.remove_keychain(&id, Duration::ZERO);
            fail_disk_writes(false);
            result.unwrap();
            assert!(member_list(&mock).is_empty());
            assert!(!has_key_under(&root, provider, &identity));
            assert!(stored_entry(&mock, &id).is_none());
            drop(p);
            fs::remove_dir_all(&root).unwrap();
        }

        for (provider, network) in PROVIDERS {
            let root = fixture();
            let mock = Arc::new(Mock::default());
            let store = leaked_store(&mock);
            let (reg, p) = enroll_tvos(&root, store, provider, network);
            let id = p.id.clone();
            let identity = test_identity(provider, 13);
            save_key(store, &p, provider, &identity);
            store.mark_removing(&id).unwrap();
            close(reg, p);
            fail_disk_writes(true);
            let store = leaked_store(&mock);
            recover(&root, store);
            fail_disk_writes(false);
            assert!(member_list(&mock).is_empty());
            assert!(!has_key_under(&root, provider, &identity));
            assert!(stored_entry(&mock, &id).is_none());
            fs::remove_dir_all(&root).unwrap();
        }
    }

    #[test]
    fn rejoin_with_non_key_leftovers_works_without_claiming_them() {
        for (provider, network) in PROVIDERS {
            let root = fixture();
            let mock = Arc::new(Mock::default());
            let store = leaked_store(&mock);
            let (reg, p) = enroll_tvos(&root, store, provider, network);
            let id = p.id.clone();
            let dir = root.join(&id);
            let state = dir.join("node");
            let identity = test_identity(provider, 14);
            save_key(store, &p, provider, &identity);
            fs::write(state.join("notes"), "keep me").unwrap();
            fs::write(state.join("identity.public"), "public only").unwrap();
            fs::remove_file(dir.join(".rubylight-node")).unwrap();
            fs::remove_file(state.join(".rubylight-node")).unwrap();
            reg.remove_keychain(&id, Duration::ZERO).unwrap();
            assert!(!has_key_under(&root, provider, &identity));
            assert_eq!(fs::read_to_string(state.join("notes")).unwrap(), "keep me");
            assert!(stored_entry(&mock, &id).is_none());
            drop(p);

            let (reg, p) = enroll_tvos(&root, store, provider, network);
            assert!(!dir.join(".rubylight-node").exists());
            assert!(!state.join(".rubylight-node").exists());
            let next = test_identity(provider, 15);
            save_key(store, &p, provider, &next);
            assert_eq!(fs::read_to_string(state.join("notes")).unwrap(), "keep me");
            reg.remove_keychain(&id, Duration::ZERO).unwrap();
            assert!(member_list(&mock).is_empty());
            assert!(!has_key_under(&root, provider, &next));
            assert_eq!(fs::read_to_string(state.join("notes")).unwrap(), "keep me");
            assert!(stored_entry(&mock, &id).is_none());
            drop(p);
            fs::remove_dir_all(&root).unwrap();
        }
    }

    #[test]
    fn leave_and_rejoin_ten_times_without_leftovers() {
        for (provider, network) in PROVIDERS {
            let root = fixture();
            let mock = Arc::new(Mock::default());
            for cycle in 0u8..10 {
                let store = leaked_store(&mock);
                let (reg, p) = enroll_tvos(&root, store, provider, network);
                let id = p.id.clone();
                let dir = root.join(&id);
                let state = dir.join("node");
                let identity = test_identity(provider, cycle + 1);
                save_key(store, &p, provider, &identity);
                fs::write(state.join("restoring"), &identity).unwrap();
                if cycle % 3 == 2 {
                    store.mark_removing(&id).unwrap();
                    close(reg, p);
                    let store = leaked_store(&mock);
                    recover(&root, store);
                } else {
                    reg.remove_keychain(&id, Duration::ZERO).unwrap();
                    drop(p);
                }
                assert!(member_list(&mock).is_empty());
                assert!(!has_key_under(&root, provider, &identity));
                assert!(!dir.exists());
                assert!(
                    fs::read_dir(&root)
                        .unwrap()
                        .flatten()
                        .all(|entry| entry.file_name().to_string_lossy().ends_with(".lock"))
                );
            }
            fs::remove_dir_all(&root).unwrap();
        }
    }

    #[cfg(unix)]
    fn tree_snapshot(root: &Path) -> Vec<(PathBuf, bool, u64, i64, i64, u64)> {
        use std::os::unix::fs::MetadataExt;
        fn walk(path: &Path, rows: &mut Vec<(PathBuf, bool, u64, i64, i64, u64)>) {
            let meta = path.symlink_metadata().unwrap();
            rows.push((
                path.to_owned(),
                meta.is_dir(),
                meta.len(),
                meta.mtime(),
                meta.mtime_nsec(),
                meta.ino(),
            ));
            if meta.is_dir() {
                for entry in fs::read_dir(path).unwrap() {
                    walk(&entry.unwrap().path(), rows);
                }
            }
        }
        let mut rows = Vec::new();
        walk(root, &mut rows);
        rows.sort_by(|a, b| a.0.cmp(&b.0));
        rows
    }

    #[cfg(unix)]
    #[test]
    fn healthy_start_scans_no_folders_and_writes_nothing() {
        for (provider, network) in PROVIDERS {
            let root = fixture();
            let mock = Arc::new(Mock::default());
            let store = leaked_store(&mock);
            let (reg, p) = enroll_tvos(&root, store, provider, network);
            let id = p.id.clone();
            let identity = test_identity(provider, 16);
            save_key(store, &p, provider, &identity);
            close(reg, p);
            let before = tree_snapshot(&root);
            reset_scan_count();
            let store = leaked_store(&mock);
            recover(&root, store);
            let (reg, p) = restore_tvos(&root, store, provider, network).unwrap();
            assert_eq!(scan_count(), 0);
            let after = tree_snapshot(&root);
            assert!(before == after);
            assert_eq!(member_list(&mock).len(), 1);
            reg.remove_keychain(&id, Duration::ZERO).unwrap();
            assert!(member_list(&mock).is_empty());
            assert!(!has_key_under(&root, provider, &identity));
            drop(p);
            fs::remove_dir_all(&root).unwrap();
        }
    }

    #[test]
    fn old_keychain_entries_load_and_keep_their_shape() {
        let root = fixture();
        fs::create_dir_all(&root).unwrap();
        let mock = Arc::new(Mock::default());
        let ts_network = "";
        let zt_network = "1122334455667788";
        let ts_id = selector("tailscale", ts_network);
        let zt_id = selector("zerotier", zt_network);
        let ts_identity = test_identity("tailscale", 17);
        let zt_identity = test_identity("zerotier", 17);
        let original = json!({
            ts_id.clone(): {
                "provider": "tailscale",
                "network": ts_network,
                "acceptRoutes": false,
                "identity": ts_identity,
            },
            zt_id.clone(): {
                "provider": "zerotier",
                "network": zt_network,
                "acceptRoutes": true,
                "identity": zt_identity,
            },
        });
        let raw = serde_json::to_vec(&original).unwrap();
        *mock.bytes.lock().unwrap() = Some(raw.clone());
        let store = leaked_store(&mock);
        assert_eq!(member_list(&mock).len(), 2);
        recover(&root, store);
        assert_eq!(mock.bytes.lock().unwrap().as_deref(), Some(raw.as_slice()));

        let (reg, p) = restore_tvos(&root, store, "tailscale", ts_network).unwrap();
        let ts_path = key_file(&p.config.state, "tailscale");
        assert!(fs::read(&ts_path).unwrap() == ts_identity.as_bytes());
        let entry = stored_entry(&mock, &ts_id).unwrap();
        assert!(entry.get("removing").is_none());
        assert_eq!(entry["provider"], "tailscale");
        assert_eq!(entry["network"], ts_network);
        assert_eq!(entry["acceptRoutes"], false);
        assert!(entry["identity"].as_str() == Some(ts_identity.as_str()));
        store.mark_removing(&ts_id).unwrap();
        let marked = stored_entry(&mock, &ts_id).unwrap();
        assert_eq!(marked["provider"], "tailscale");
        assert_eq!(marked["network"], ts_network);
        assert_eq!(marked["acceptRoutes"], false);
        assert!(marked["identity"].as_str() == Some(ts_identity.as_str()));
        assert!(marked["removing"] == true);
        reg.remove_keychain(&ts_id, Duration::ZERO).unwrap();
        assert!(stored_entry(&mock, &ts_id).is_none());
        assert!(stored_entry(&mock, &zt_id).is_some());
        assert!(
            stored_entry(&mock, &zt_id)
                .unwrap()
                .get("removing")
                .is_none()
        );
        drop(p);

        let with_false = json!({
            zt_id.clone(): {
                "provider": "zerotier",
                "network": zt_network,
                "acceptRoutes": true,
                "identity": zt_identity,
                "removing": false,
            },
        });
        let bytes = serde_json::to_vec(&with_false).unwrap();
        let store = Store::load(|_| Ok(Some(bytes)), |_, _| true).unwrap();
        assert_eq!(store.members().len(), 1);
        let bad = json!({
            zt_id.clone(): {
                "provider": "zerotier",
                "network": zt_network,
                "acceptRoutes": true,
                "identity": zt_identity,
                "removing": "yes",
            },
        });
        let bytes = serde_json::to_vec(&bad).unwrap();
        assert!(Store::load(|_| Ok(Some(bytes)), |_, _| true).is_err());
        fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn one_failed_entry_does_not_hide_or_block_another_network() {
        let root = fixture();
        let mock = Arc::new(Mock::default());
        let store = leaked_store(&mock);
        let (reg_a, p_a) = enroll_tvos(&root, store, "tailscale", "");
        let (reg_b, p_b) = enroll_tvos(&root, store, "zerotier", "1122334455667788");
        let id_a = p_a.id.clone();
        let id_b = p_b.id.clone();
        let key_a = test_identity("tailscale", 18);
        let key_b = test_identity("zerotier", 18);
        save_key(store, &p_a, "tailscale", &key_a);
        save_key(store, &p_b, "zerotier", &key_b);
        store.mark_removing(&id_a).unwrap();
        close(reg_a, p_a);
        close(reg_b, p_b);

        fail_delete(true);
        let store = leaked_store(&mock);
        recover(&root, store);
        fail_delete(false);
        assert!(stored_entry(&mock, &id_a).is_some_and(|entry| is_removing(&entry)));
        assert!(has_key_under(&root, "tailscale", &key_a));
        let members = member_list(&mock);
        assert_eq!(members.len(), 1);
        assert!(members[0].0 == "zerotier");

        let (reg, p) = restore_tvos(&root, store, "zerotier", "1122334455667788").unwrap();
        assert_eq!(member_list(&mock).len(), 1);
        assert!(fs::read(key_file(&p.config.state, "zerotier")).unwrap() == key_b.as_bytes());
        reg.remove_keychain(&id_b, Duration::ZERO).unwrap();
        assert!(member_list(&mock).is_empty());
        assert!(!has_key_under(&root, "zerotier", &key_b));
        assert!(stored_entry(&mock, &id_b).is_none());
        drop(p);

        recover(&root, store);
        assert!(stored_entry(&mock, &id_a).is_none());
        assert!(member_list(&mock).is_empty());
        assert!(!has_key_under(&root, "tailscale", &key_a));
        fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn removal_marks_keychain_before_waiting_for_worker() {
        for (provider, network) in PROVIDERS {
            let root = fixture();
            let mock = Arc::new(Mock::default());
            let store = leaked_store(&mock);
            let (reg, p) = enroll_tvos(&root, store, provider, network);
            let id = p.id.clone();
            let dir = root.join(&id);
            let state = dir.join("node");
            let identity = test_identity(provider, 19);
            save_key(store, &p, provider, &identity);
            let (done, wait) = std::sync::mpsc::channel::<()>();
            *p.worker.lock().unwrap() = Some(std::thread::spawn(move || {
                let _ = wait.recv_timeout(Duration::from_secs(5));
            }));
            let start = std::time::Instant::now();
            let error = reg
                .remove_keychain(&id, Duration::from_millis(30))
                .unwrap_err();
            assert!(error.contains("pending"));
            assert!(start.elapsed() < Duration::from_secs(2));
            assert!(stored_entry(&mock, &id).is_some_and(|entry| is_removing(&entry)));
            assert!(key_file(&state, provider).is_file());
            assert!(p.removing.load(Ordering::Acquire));
            assert!(p.config.stop.load(Ordering::Acquire));
            assert!(reg.edits.try_lock().is_ok());
            fs::write(key_file(&state, provider), test_identity(provider, 23)).unwrap();
            store.snapshot(&id, &state, false).unwrap();
            let entry = stored_entry(&mock, &id).unwrap();
            assert!(entry["identity"].as_str() == Some(identity.as_str()));
            assert!(entry["removing"] == true);
            done.send(()).unwrap();
            let deadline = std::time::Instant::now() + Duration::from_secs(4);
            while !reg.profiles.lock().unwrap().is_empty() {
                assert!(std::time::Instant::now() < deadline);
                thread::sleep(Duration::from_millis(10));
            }
            assert!(stored_entry(&mock, &id).is_none());
            assert!(!has_key_under(&root, provider, &identity));
            assert!(!state.exists());
            drop(p);
            fs::remove_dir_all(&root).unwrap();
        }
    }

    #[test]
    fn restore_never_overwrites_another_networks_key() {
        for (provider, network) in PROVIDERS {
            let root = fixture();
            let mock = Arc::new(Mock::default());
            let store = leaked_store(&mock);
            let (reg, p) = enroll_tvos(&root, store, provider, network);
            let id = p.id.clone();
            let dir = root.join(&id);
            let state = dir.join("node");
            let key_a = test_identity(provider, 20);
            let key_b = test_identity(provider, 21);
            save_key(store, &p, provider, &key_a);
            close(reg, p);
            fs::remove_dir_all(&state).unwrap();
            fs::create_dir_all(&state).unwrap();
            fs::write(key_file(&state, provider), &key_b).unwrap();
            fs::write(state.join("keep"), "keep me").unwrap();
            let store = leaked_store(&mock);
            assert_eq!(
                restore_tvos(&root, store, provider, network).err(),
                Some(messages::SAVE)
            );
            assert!(fs::read(key_file(&state, provider)).unwrap() == key_b.as_bytes());
            assert_eq!(fs::read_to_string(state.join("keep")).unwrap(), "keep me");
            assert_eq!(member_list(&mock).len(), 1);

            let life = lifecycle::lease(&root, &id).unwrap();
            let p = tvos_profile(&root, &id, provider, network, life);
            let reg = tvos_registry(&root, store, vec![p.clone()]);
            reg.remove_keychain(&id, Duration::ZERO).unwrap();
            assert!(stored_entry(&mock, &id).is_none());
            assert!(has_key_under(&root, provider, &key_b));
            assert!(fs::read(key_file(&state, provider)).unwrap() == key_b.as_bytes());
            drop(p);
            fs::remove_dir_all(&root).unwrap();
        }

        // An entry without a saved identity also preserves an unverified
        // foreign key instead of deleting it during restore.
        for (provider, network) in PROVIDERS {
            let root = fixture();
            let mock = Arc::new(Mock::default());
            let store = leaked_store(&mock);
            let id = selector(provider, network);
            fs::create_dir_all(&root).unwrap();
            let life = lifecycle::lease(&root, &id).unwrap();
            store
                .prepare(
                    &root.join(&id),
                    &id,
                    Some(json!({
                        "provider": provider,
                        "network": network,
                        "acceptRoutes": false,
                    })),
                )
                .unwrap();
            drop(life);
            let dir = root.join(&id);
            let state = dir.join("node");
            fs::remove_dir_all(&state).unwrap();
            fs::create_dir_all(&state).unwrap();
            let key_b = test_identity(provider, 22);
            fs::write(key_file(&state, provider), &key_b).unwrap();
            assert_eq!(
                restore_tvos(&root, store, provider, network).err(),
                Some(READ)
            );
            assert!(fs::read(key_file(&state, provider)).unwrap() == key_b.as_bytes());
            assert_eq!(member_list(&mock).len(), 1);
            fs::remove_dir_all(&root).unwrap();
        }
    }

    #[test]
    fn unreadable_credentials_never_become_an_empty_index() {
        for result in [
            Err(io::Error::other("locked")),
            Ok(Some(b"{".to_vec())),
            Ok(Some(br#"{"member":{}}"#.to_vec())),
        ] {
            assert!(Store::load(|_| result, |_, _| panic!()).is_err());
        }
    }

    #[test]
    fn tailscale_truncated_temp_with_reordered_keys_is_deleted() {
        let root = fixture();
        let mock = Arc::new(Mock::default());
        let store = leaked_store(&mock);
        let (reg, p) = enroll_tvos(&root, store, "tailscale", "");
        let id = p.id.clone();
        let dir = root.join(&id);
        let state = dir.join("node");
        let identity = test_identity("tailscale", 1);
        let other = test_identity("tailscale", 2);
        let our_key = machine_key(&identity).unwrap();
        let other_key = machine_key(&other).unwrap();
        save_key(store, &p, "tailscale", &identity);

        let full_reordered = state.join("tailscaled.state.tmp101");
        let partial_reordered = state.join("tailscaled.state.tmp102");
        let keyset_reordered = state.join("tailscaled.state.tmp103");
        let other_partial = state.join("tailscaled.state.tmp104");
        let other_complete = state.join("tailscaled.state.tmp105");
        fs::write(
            &full_reordered,
            format!(
                "{{\n\t\"_current-profile\": \"NWY2\",\n\t\"_daemon\": \"YWJj\",\n\t\"_machinekey\": \"{our_key}\",\n\t\"_profiles\": \"eHl6"
            ),
        )
        .unwrap();
        fs::write(
            &partial_reordered,
            format!(
                "{{\n\t\"_current-profile\": \"NWY2\",\n\t\"_machinekey\": \"{}",
                &our_key[..40]
            ),
        )
        .unwrap();
        fs::write(
            &keyset_reordered,
            format!(
                "{{\n\t\"_debug_flag\": \"MQ==\",\n\t\"_machinekeyset\": \"{our_key}\",\n\t\"_profiles\": \"eHl6"
            ),
        )
        .unwrap();
        fs::write(
            &other_partial,
            format!(
                "{{\n\t\"_current-profile\": \"NWY2\",\n\t\"_machinekey\": \"{}",
                &other_key[..40]
            ),
        )
        .unwrap();
        fs::write(
            &other_complete,
            format!(
                "{{\n\t\"_current-profile\": \"NWY2\",\n\t\"_machinekey\": \"{other_key}\",\n\t\"_profiles\": \"eHl6"
            ),
        )
        .unwrap();
        fs::remove_file(dir.join(".rubylight-node")).unwrap();
        fs::remove_file(state.join(".rubylight-node")).unwrap();

        reg.remove_keychain(&id, Duration::ZERO).unwrap();
        assert!(member_list(&mock).is_empty());
        assert!(!full_reordered.exists());
        assert!(!partial_reordered.exists());
        assert!(!keyset_reordered.exists());
        assert!(other_partial.is_file());
        assert!(other_complete.is_file());
        assert!(!has_key_under(&root, "tailscale", &identity));
        drop(p);
        fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn reenrollment_succeeds_after_empty_state_cancel_and_foreign_archive() {
        // Path A: cancel Tailscale before login on an unverified node after tsnet wrote "{}".
        {
            let root = fixture();
            let mock = Arc::new(Mock::default());
            let store = leaked_store(&mock);
            let (reg, p) = enroll_tvos(&root, store, "tailscale", "");
            let id = p.id.clone();
            let dir = root.join(&id);
            let state = dir.join("node");
            fs::write(state.join("notes"), "keep me").unwrap();
            fs::write(state.join("tailscaled.state"), "{}").unwrap();
            fs::remove_file(dir.join(".rubylight-node")).unwrap();
            fs::remove_file(state.join(".rubylight-node")).unwrap();

            reg.remove_keychain(&id, Duration::ZERO).unwrap();
            assert!(!state.join("tailscaled.state").exists());
            assert_eq!(fs::read_to_string(state.join("notes")).unwrap(), "keep me");
            drop(p);

            let (reg, p) = enroll_tvos(&root, store, "tailscale", "");
            assert_eq!(member_list(&mock).len(), 1);
            reg.remove_keychain(&id, Duration::ZERO).unwrap();
            drop(p);
            fs::remove_dir_all(&root).unwrap();
        }

        // Path B: 0-byte identity.secret and <32-char truncated canonical state on unverified node.
        for (provider, network) in PROVIDERS {
            let root = fixture();
            let mock = Arc::new(Mock::default());
            let store = leaked_store(&mock);
            let (reg, p) = enroll_tvos(&root, store, provider, network);
            let id = p.id.clone();
            let dir = root.join(&id);
            let state = dir.join("node");
            let identity = test_identity(provider, 3);
            save_key(store, &p, provider, &identity);
            let tiny = match provider {
                "tailscale" => {
                    let key = machine_key(&identity).unwrap();
                    format!("{{\"_machinekey\":\"{}", &key[..10])
                }
                _ => identity[..23].to_owned(),
            };
            fs::write(key_file(&state, provider), &tiny).unwrap();
            fs::remove_file(dir.join(".rubylight-node")).unwrap();
            fs::remove_file(state.join(".rubylight-node")).unwrap();

            reg.remove_keychain(&id, Duration::ZERO).unwrap();
            assert!(!key_file(&state, provider).exists());
            drop(p);

            let (reg, p) = enroll_tvos(&root, store, provider, network);
            assert_eq!(member_list(&mock).len(), 1);
            fs::write(key_file(&state, provider), "").unwrap();
            reg.remove_keychain(&id, Duration::ZERO).unwrap();
            assert!(!key_file(&state, provider).exists());
            drop(p);
            fs::remove_dir_all(&root).unwrap();
        }

        // Path C: sibling subfolder dir/archive/ holds another network's valid key.
        for (provider, network) in PROVIDERS {
            let root = fixture();
            let mock = Arc::new(Mock::default());
            let store = leaked_store(&mock);
            let (reg, p) = enroll_tvos(&root, store, provider, network);
            let id = p.id.clone();
            let dir = root.join(&id);
            let state = dir.join("node");
            let identity = test_identity(provider, 4);
            let other = test_identity(provider, 5);
            save_key(store, &p, provider, &identity);
            fs::create_dir_all(dir.join("archive")).unwrap();
            fs::write(dir.join("archive/other"), &other).unwrap();
            fs::write(dir.join("archive/tailscaled.state"), &other).unwrap();
            fs::remove_file(dir.join(".rubylight-node")).unwrap();
            fs::remove_file(state.join(".rubylight-node")).unwrap();

            reg.remove_keychain(&id, Duration::ZERO).unwrap();
            assert!(!has_key_under(&root, provider, &identity));
            assert!(fs::read(dir.join("archive/other")).unwrap() == other.as_bytes());
            drop(p);

            let (reg, p) = enroll_tvos(&root, store, provider, network);
            assert_eq!(member_list(&mock).len(), 1);
            assert!(fs::read(dir.join("archive/other")).unwrap() == other.as_bytes());
            assert!(fs::read(dir.join("archive/tailscaled.state")).unwrap() == other.as_bytes());
            reg.remove_keychain(&id, Duration::ZERO).unwrap();
            drop(p);
            fs::remove_dir_all(&root).unwrap();
        }
    }

    #[test]
    fn zerotier_truncated_public_and_early_secret_are_deleted() {
        let root = fixture();
        let mock = Arc::new(Mock::default());
        let store = leaked_store(&mock);
        let (reg, p) = enroll_tvos(&root, store, "zerotier", "1122334455667788");
        let id = p.id.clone();
        let dir = root.join(&id);
        let state = dir.join("node");
        let identity = test_identity("zerotier", 6);
        let other = test_identity("zerotier", 7);
        save_key(store, &p, "zerotier", &identity);

        // Format: <10-hex id>:0:<128-hex public>:<128-hex secret>
        // Bytes 0..13 = id:0:, 13..141 = public, 141 = :, 142..270 = secret.
        let pub_40 = state.join("restoring-pub");
        let early_secret = state.join("restoring-early-secret");
        let short_pub = state.join("short-pub");
        let other_pub = state.join("other-pub");
        fs::write(&pub_40, &identity[..13 + 40]).unwrap();
        fs::write(&early_secret, &identity[..142 + 10]).unwrap();
        fs::write(&short_pub, &identity[..13 + 10]).unwrap();
        fs::write(&other_pub, &other[..13 + 40]).unwrap();
        fs::remove_file(dir.join(".rubylight-node")).unwrap();
        fs::remove_file(state.join(".rubylight-node")).unwrap();

        reg.remove_keychain(&id, Duration::ZERO).unwrap();
        assert!(member_list(&mock).is_empty());
        assert!(!pub_40.exists());
        assert!(!early_secret.exists());
        assert!(short_pub.is_file());
        assert!(other_pub.is_file());
        assert!(!has_key_under(&root, "zerotier", &identity));
        drop(p);
        fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn failed_startup_restore_keeps_profile_visible_removable_and_enforces_limits() {
        for mode in ["full_disk", "foreign_key"] {
            let root = fixture();
            let mock = Arc::new(Mock::default());
            let store = leaked_store(&mock);
            let zt_net = "1122334455667788";
            let (reg_zt, p_zt) = enroll_tvos(&root, store, "zerotier", zt_net);
            let (reg_ts, p_ts) = enroll_tvos(&root, store, "tailscale", "");
            let id_zt = p_zt.id.clone();
            let id_ts = p_ts.id.clone();
            let key_zt = test_identity("zerotier", 10);
            let key_ts = test_identity("tailscale", 10);
            let foreign = test_identity("zerotier", 11);
            save_key(store, &p_zt, "zerotier", &key_zt);
            save_key(store, &p_ts, "tailscale", &key_ts);
            close(reg_zt, p_zt);
            close(reg_ts, p_ts);

            let zt_dir = root.join(&id_zt);
            let zt_state = zt_dir.join("node");
            if mode == "full_disk" {
                fs::remove_dir_all(&zt_dir).unwrap();
                fail_disk_writes(true);
            } else {
                fs::remove_dir_all(&zt_state).unwrap();
                fs::create_dir_all(&zt_state).unwrap();
                fs::write(key_file(&zt_state, "zerotier"), &foreign).unwrap();
            }

            let store = leaked_store(&mock);
            let reg = tvos_registry(&root, store, Vec::new());
            restore_keychain(reg, store);
            if mode == "full_disk" {
                fail_disk_writes(false);
            }

            let list = reg.profiles.lock().unwrap().clone();
            assert_eq!(list.len(), 2);
            let zt = list.iter().find(|p| p.id == id_zt).unwrap().clone();
            let ts = list.iter().find(|p| p.id == id_ts).unwrap().clone();
            drop(list);
            assert!(matches!(zt.display_status(), Status::Error(messages::SAVE)));
            assert!(zt.check_lease().is_ok());
            assert!(matches!(ts.display_status(), Status::Error(messages::OFF)));

            // Enabling networking must never start a worker or clear the restore error.
            reg.enabled.store(true, Ordering::Release);
            reg.resume(&zt);
            assert!(zt.worker.lock().unwrap().is_none());
            assert!(matches!(zt.display_status(), Status::Error(messages::SAVE)));
            reg.stop_keychain(&zt);
            assert!(matches!(zt.display_status(), Status::Error(messages::SAVE)));

            // Duplicate detection still sees a failed saved network.
            assert_eq!(
                open_profile(reg, "zerotier", zt_net, false, false).err(),
                Some(messages::DUPLICATE.into())
            );

            // User can still remove the failed network (even on a full disk).
            if mode == "full_disk" {
                fail_disk_writes(true);
            }
            let removed = reg.remove_keychain(&id_zt, Duration::ZERO);
            if mode == "full_disk" {
                fail_disk_writes(false);
            }
            removed.unwrap();
            assert_eq!(reg.profiles.lock().unwrap().len(), 1);
            assert_eq!(member_list(&mock).len(), 1);
            assert_eq!(member_list(&mock)[0].0, "tailscale");
            if mode == "foreign_key" {
                assert!(fs::read(key_file(&zt_state, "zerotier")).unwrap() == foreign.as_bytes());
            }

            reg.remove_keychain(&id_ts, Duration::ZERO).unwrap();
            drop(zt);
            drop(ts);
            fs::remove_dir_all(&root).unwrap();
        }

        // A failed Tailscale startup restore also stays visible, reports DUPLICATE,
        // refuses worker start, and remains removable while preserving the foreign key.
        let root = fixture();
        let mock = Arc::new(Mock::default());
        let store = leaked_store(&mock);
        let (reg_ts, p_ts) = enroll_tvos(&root, store, "tailscale", "");
        let id_ts = p_ts.id.clone();
        let key_ts = test_identity("tailscale", 12);
        let foreign = test_identity("tailscale", 13);
        save_key(store, &p_ts, "tailscale", &key_ts);
        close(reg_ts, p_ts);
        let ts_state = root.join(&id_ts).join("node");
        fs::remove_dir_all(&ts_state).unwrap();
        fs::create_dir_all(&ts_state).unwrap();
        fs::write(key_file(&ts_state, "tailscale"), &foreign).unwrap();

        let store = leaked_store(&mock);
        let reg = tvos_registry(&root, store, Vec::new());
        restore_keychain(reg, store);
        let list = reg.profiles.lock().unwrap().clone();
        assert_eq!(list.len(), 1);
        let ts = list[0].clone();
        drop(list);
        assert!(matches!(ts.display_status(), Status::Error(messages::SAVE)));
        reg.enabled.store(true, Ordering::Release);
        reg.resume(&ts);
        assert!(ts.worker.lock().unwrap().is_none());
        assert!(matches!(ts.display_status(), Status::Error(messages::SAVE)));
        assert_eq!(
            open_profile(reg, "tailscale", "", false, false).err(),
            Some(messages::DUPLICATE.into())
        );
        reg.remove_keychain(&id_ts, Duration::ZERO).unwrap();
        assert!(reg.profiles.lock().unwrap().is_empty());
        assert!(member_list(&mock).is_empty());
        assert!(fs::read(key_file(&ts_state, "tailscale")).unwrap() == foreign.as_bytes());
        drop(ts);
        fs::remove_dir_all(&root).unwrap();
    }
}
