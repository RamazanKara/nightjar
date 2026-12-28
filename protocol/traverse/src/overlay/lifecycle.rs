//! Keep profile edits responsive while an SDK drains or flushes its identity.

use super::*;

pub(super) fn lease(root: &Path, id: &str) -> Result<fs::File, String> {
    // Keep the lock outside the directory being deleted. Never unlink the lock
    // while a second instance might already have opened the same file.
    let file = fs::File::options()
        .create(true)
        .read(true) // Windows cannot lock an append-only handle.
        .append(true)
        .open(root.join(format!("{id}.lock")))
        .map_err(|_| "Cannot open network lock")?;
    file.try_lock()
        .map_err(|_| "Network is in use by another instance")?;
    Ok(file)
}

impl Profile {
    pub(super) fn display_status(&self) -> Status {
        if self.config.stop.load(Ordering::Acquire) {
            return Status::Error("Waiting for the network to stop. Local identity retained.");
        }
        self.status.lock().unwrap().clone()
    }
}

impl Registry {
    pub(super) fn set_enabled(&'static self, enabled: bool) {
        let _edit = self.edits.lock().unwrap();
        if self.enabled.swap(enabled, Ordering::AcqRel) == enabled {
            return;
        }
        let list = self.profiles.lock().unwrap().clone();
        for p in list {
            if enabled {
                self.resume(&p);
            } else {
                self.stop(&p);
            }
        }
    }

    // All transitions are serialized by edits. A retiring worker owns the
    // profile until its final callback, even across a quick off/on toggle.
    pub(super) fn resume(&self, p: &Arc<Profile>) {
        if p.config.stop.load(Ordering::Acquire) || p.removing.load(Ordering::Acquire) {
            return;
        }
        if !self.enabled.load(Ordering::Acquire) {
            *p.status.lock().unwrap() = Status::Error("Play over the internet is off");
            return;
        }
        if !installed(&p.provider, &p.config.library) {
            *p.status.lock().unwrap() = Status::Error("Network component is unavailable");
            return;
        }
        let worker = p.clone();
        *p.status.lock().unwrap() = Status::Connecting;
        match thread::Builder::new()
            .name(format!("{} membership", p.provider))
            .spawn(move || worker.run())
        {
            Ok(handle) => *p.worker.lock().unwrap() = Some(handle),
            Err(_) => *p.status.lock().unwrap() = Status::Error("Could not start network"),
        }
    }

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
                if profile.provider == "zerotier" {
                    zerotier::wait_idle();
                }
                let _edit = self.edits.lock().unwrap();
                self.finish(&profile);
            });
        if result.is_err() {
            // Keep the stop request and identity in place until process exit.
            *p.status.lock().unwrap() = Status::Error("Restart to finish stopping the network");
        }
    }

    pub(super) fn finish(&self, p: &Arc<Profile>) {
        p.config.stop.store(false, Ordering::Release);
        if p.removing.load(Ordering::Acquire) {
            // Keep the marker until the identity is gone. An open Windows file
            // can prevent deletion, and must not interrupt unrelated restores.
            let state = fs::remove_dir_all(&p.config.state);
            if (state.is_ok() || state.is_err_and(|e| e.kind() == io::ErrorKind::NotFound))
                && fs::remove_dir_all(self.root.join(&p.id)).is_ok()
            {
                self.profiles
                    .lock()
                    .unwrap()
                    .retain(|other| !Arc::ptr_eq(other, p));
            } else {
                *p.status.lock().unwrap() = Status::Error("Cannot remove network identity");
            }
        } else {
            self.resume(p);
        }
    }

    pub(super) fn remove(&'static self, id: &str, timeout: Duration) -> Result<(), String> {
        let profile = {
            let _edit = self.edits.lock().unwrap();
            let p = self
                .profiles
                .lock()
                .unwrap()
                .iter()
                .find(|p| p.id == id)
                .cloned()
                .ok_or("Unknown network")?;
            if !p.removing.load(Ordering::Acquire) {
                let dir = self.root.join(id);
                fs::rename(dir.join("profile.json"), dir.join("removing.json"))
                    .map_err(|_| "Cannot remove saved network")?;
                p.removing.store(true, Ordering::Release);
            }
            self.stop(&p);
            p
        };
        let deadline = Instant::now() + timeout;
        while self
            .profiles
            .lock()
            .unwrap()
            .iter()
            .any(|p| Arc::ptr_eq(p, &profile))
        {
            if Instant::now() >= deadline {
                return Err(
                    "Removal pending. Local identity retained until shutdown completes.".into(),
                );
            }
            thread::sleep(Duration::from_millis(10));
        }
        Ok(())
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
        fs::write(dir.join("profile.json"), "{}").unwrap();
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
                accept_routes: false,
                stop: Arc::new(AtomicBool::new(false)),
            },
            socket: RwLock::new(None),
            routes: routing::Routes::new(),
            status: Mutex::new(Status::Connecting),
            removing: AtomicBool::new(false),
            _lease: Some(lease(&root, &id).unwrap()),
            worker: Mutex::new(None),
        });
        let reg = Box::leak(Box::new(Registry {
            host: true,
            enabled: AtomicBool::new(false),
            root,
            edits: Mutex::new(()),
            profiles: Mutex::new(vec![p.clone()]),
        }));
        (reg, p)
    }

    #[test]
    fn disabled_and_unavailable_memberships_stay_removable_without_loading() {
        let (reg, p) = fixture();
        reg.resume(&p);
        assert!(p.worker.lock().unwrap().is_none());
        assert!(matches!(
            p.display_status(),
            Status::Error("Play over the internet is off")
        ));
        assert!(lease(&reg.root, &p.id).is_err());
        reg.set_enabled(true);
        assert!(p.worker.lock().unwrap().is_none());
        assert!(matches!(
            p.display_status(),
            Status::Error("Network component is unavailable")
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
