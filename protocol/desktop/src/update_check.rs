//! The update check and its notice, ported from Moonlight V+ PC's AutoUpdateChecker
//! (qiin2333/moonlight-qt, `app/backend/autoupdatechecker.cpp`) and pointed at
//! RamazanKara/nightjar: at most once every 12 hours (`nightjar-policy`'s `is_check_due`, the
//! last check kept beside the skipped version), when the setting is on and the PC is online, it asks
//! GitHub for the latest release and, when that is a stable version newer than this one, the
//! launcher says so. With Beta releases on (Settings → App, off by default) it asks for the list of
//! releases instead and takes the newest version, pre-releases included.
//!
//! A copy the setup installed, an AppImage and a Mac's app bundle that its user can replace also
//! get Update now, which starts the download only when clicked (self_update.rs does the work);
//! a portable Windows copy, any other Mac copy, an iPhone and an iPad keep the link
//! to the release page, and an Apple TV, which has no browser, only says so. A deb, rpm, Flatpak or
//! archive gets updates from elsewhere, so it doesn't check.
//!
//! The launcher holds the update back for a stream: a stream starting cancels a running download
//! and nothing is handed over until the launcher is back.
//!
//! Failures of the background check stay out of the UI (anonymous GitHub requests are rate limited,
//! as Android's UpdateChecker notes) and go to the log. Failures after Update now show in the notice.
//!
//! Settings → Check for updates now asks once more whenever it is chosen, setting on or off, as
//! Android's `UpdateFlow.checkNow`: its answer is a toast, or the notice when there is an update.
//! Nothing is asked without the setting or that choice.

use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc::{Receiver, TryRecvError, channel};
use std::time::{SystemTime, UNIX_EPOCH};

use crate::self_update::{self, Asset, Attempt, CopyKind, Failure, Progress, Steps};
use crate::strings::{tr, trf};
use crate::update_net::{Native, Transport};

const LATEST: &str = "https://api.github.com/repos/RamazanKara/nightjar/releases/latest";
/// Beta releases: the newest 30, pre-releases among them.
const RELEASES: &str = "https://api.github.com/repos/RamazanKara/nightjar/releases?per_page=30";

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Release {
    pub version: String,
    pub url: String,
    /// What Update now downloads, or why it refuses to.
    pub asset: Result<Asset, Failure>,
}

/// Whether `tag` is a stable release newer than `current`. Delegated to `nightjar_policy::update`.
pub fn newer_stable(tag: &str, current: &str) -> bool {
    nightjar_policy::update::newer_stable_tag(tag, current)
}

/// The release GitHub answered, if it is an update for `current`. Drafts and pre-releases never
/// are (GitHub's latest release excludes them; the flags are checked as V+ PC does). A Mac,
/// an iPhone, an iPad and an Apple TV are offered a release only once their package is there, which
/// follows the others by some hours.
pub fn offer(json: &str, current: &str, copy: &CopyKind) -> Result<Option<Release>, String> {
    let parsed = nightjar_policy::update::Release::parse(json)?;
    if parsed.draft || parsed.prerelease || !newer_stable(&parsed.tag, current) {
        return Ok(None);
    }
    if !has_page(&parsed) {
        return Err("the release has no page".into());
    }
    let asset = asset_for(&parsed, copy);
    if copy.waits_for_package() && asset == Err(Failure::NoInstaller) {
        return Ok(None);
    }
    Ok(Some(Release {
        version: version(&parsed),
        url: parsed.html_url,
        asset,
    }))
}

/// Beta releases: the newest version in GitHub's list, a pre-release or a final one, that this copy
/// can take. A pre-release without this copy's package makes room for the next release
/// (`nightjar_policy::update::Release::newest`).
fn newest_listed(
    json: &str,
    copy: &CopyKind,
) -> Result<Option<nightjar_policy::update::Release>, String> {
    let mut releases = nightjar_policy::update::Release::parse_list(json)?;
    releases.retain(has_page);
    Ok(nightjar_policy::update::Release::newest(
        releases,
        copy.waits_for_package(),
        |release| {
            // A copy that only links to the release page needs no package.
            copy.asset_names(&version(release)).is_empty()
                || asset_for(release, copy) != Err(Failure::NoInstaller)
        },
    ))
}

/// The `newest` of the list, if it is an update for `current`.
fn offer_beta(
    newest: nightjar_policy::update::Release,
    current: &str,
    copy: &CopyKind,
) -> Option<Release> {
    newest.is_offered_to(current, true).then(|| Release {
        version: version(&newest),
        asset: asset_for(&newest, copy),
        url: newest.html_url,
    })
}

fn has_page(release: &nightjar_policy::update::Release) -> bool {
    release.html_url.starts_with("https://github.com/")
}

fn version(release: &nightjar_policy::update::Release) -> String {
    release.tag.trim_start_matches('v').to_owned()
}

fn asset_for(
    release: &nightjar_policy::update::Release,
    copy: &CopyKind,
) -> Result<Asset, Failure> {
    release
        .select_desktop_asset(&copy.asset_names(&version(release)))
        .map_err(self_update::map_asset_error)
}

/// A download on its way.
struct Job {
    progress: Arc<Progress>,
    size: u64,
    done: Receiver<Result<std::path::PathBuf, Failure>>,
}

/// What Check for updates now found.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Answer {
    /// A newer release: the notice shows it.
    Found,
    UpToDate,
    Failed,
}

impl Answer {
    /// Its toast, Android's `update_up_to_date` and `update_check_failed`; none for an update.
    pub fn toast(self) -> Option<&'static str> {
        match self {
            Self::Found => None,
            Self::UpToDate => Some(tr("You have the latest version")),
            Self::Failed => Some(tr(
                "Couldn’t check for updates. Check your internet connection, or try again later.",
            )),
        }
    }
}

/// What a check needs, kept for Check for updates now.
struct Asker {
    net: Arc<dyn Transport>,
    copy: CopyKind,
    current: &'static str,
    online: fn() -> bool,
    /// Where the last check's time is kept (`update-last-check.txt`), for the 12-hour gate.
    last_check_file: Option<PathBuf>,
}

/// The launch's one check, what it found and where the update stands.
#[derive(Default)]
pub struct Updates {
    pending: Option<Receiver<Release>>,
    /// None for a copy that doesn't check (a package manager updates it).
    asker: Option<Asker>,
    /// The Beta releases switch, for the next check.
    beta: bool,
    /// Check for updates now, waiting for GitHub.
    asked: Option<Receiver<Result<Option<Release>, String>>>,
    answer: Option<Answer>,
    /// Last manual-check status shown live in Settings -> App and About.
    last_check_status: crate::ui::UpdateCheckStatus,
    found: Option<Release>,
    /// None for a copy that keeps the link.
    steps: Option<Steps>,
    wake: Option<crate::hosts::Waker>,
    job: Option<Job>,
    failure: Option<Failure>,
    held: bool,
    /// Held while `held`: tells another Nightjar's update, and the setup, about this stream.
    stream_mark: Option<self_update::Mark>,
    /// The version the user skipped: the launch's check does not offer it again, Check for
    /// updates now still does. Kept in `skip_file`.
    skipped: Option<String>,
    skip_file: Option<PathBuf>,
}

impl Updates {
    /// Starts the check on its own thread; `wake` redraws the launcher when it has an answer. With
    /// the setting off the thread only clears what an earlier update left.
    /// `launcher` is false for a launch that goes straight into a stream: an update that didn't
    /// install is reported by the next one that shows the launcher.
    /// `skip_file` keeps the version the user skipped.
    pub fn start(
        enabled: bool,
        beta: bool,
        launcher: bool,
        wake: crate::hosts::Waker,
        skip_file: PathBuf,
    ) -> Self {
        let copy = self_update::current();
        if !copy.checks() {
            return Self::default();
        }
        let agent = user_agent(crate::VERSION, std::env::consts::OS);
        let net: Arc<dyn Transport> = Arc::new(Native::new(agent));
        let steps = Steps::for_copy(copy, net.clone());
        // The 12-hour gate's last-check time lives beside the skipped version's file.
        let last_check_file = skip_file.with_file_name("update-last-check.txt");
        Self::begin_inner(
            enabled,
            beta,
            launcher,
            copy.clone(),
            net,
            steps,
            crate::VERSION,
            online,
            wake,
            Some(last_check_file),
        )
        .with_skip_file(skip_file)
    }

    /// Reads the version skipped earlier from `file`, where Skip this version keeps it.
    fn with_skip_file(mut self, file: PathBuf) -> Self {
        self.skipped = std::fs::read_to_string(&file)
            .ok()
            .map(|text| text.trim().to_owned())
            .filter(|v| !v.is_empty());
        self.skip_file = Some(file);
        self
    }

    /// Skip this version: the notice goes, and the launch's check does not offer it again.
    fn skip(&mut self) {
        let Some(release) = self.found.take() else {
            return;
        };
        self.failure = None;
        if matches!(
            self.last_check_status,
            crate::ui::UpdateCheckStatus::Available(_)
        ) {
            self.last_check_status = crate::ui::UpdateCheckStatus::Idle;
        }
        if let Some(file) = &self.skip_file
            && let Err(e) = std::fs::write(file, &release.version)
        {
            eprintln!("nightjar: update: {}: {e}", file.display());
        }
        eprintln!("nightjar: update: Nightjar {} skipped", release.version);
        self.skipped = Some(release.version);
    }

    #[cfg(test)]
    fn begin(
        enabled: bool,
        copy: CopyKind,
        net: Arc<dyn Transport>,
        steps: Option<Steps>,
        current: &'static str,
        online: fn() -> bool,
        wake: crate::hosts::Waker,
    ) -> Self {
        Self::begin_inner(
            enabled, false, true, copy, net, steps, current, online, wake, None,
        )
    }

    // Ten arguments mirror the Asker fields plus enabled/beta/launcher/steps/wake; bundling them
    // would churn the test call sites for no gain at this single production caller.
    #[allow(clippy::too_many_arguments)]
    fn begin_inner(
        enabled: bool,
        beta: bool,
        launcher: bool,
        copy: CopyKind,
        net: Arc<dyn Transport>,
        steps: Option<Steps>,
        current: &'static str,
        online: fn() -> bool,
        wake: crate::hosts::Waker,
        last_check_file: Option<PathBuf>,
    ) -> Self {
        let (mut found, mut failure) = (None, None);
        // Also with the check off: the user chose that update, from Check for updates now.
        if let Some(attempt) = steps
            .as_ref()
            .filter(|_| launcher)
            .and_then(|s| s.marker.as_deref())
            .and_then(|marker| failed_attempt(marker, current))
        {
            eprintln!(
                "nightjar: update: Nightjar {} did not install",
                attempt.version
            );
            found = Some(Release {
                version: attempt.version,
                url: attempt.url,
                asset: Err(Failure::NotInstalled),
            });
            failure = Some(Failure::NotInstalled);
        }
        let leftovers: Vec<(PathBuf, bool)> = steps
            .iter()
            .flat_map(|s| {
                [
                    Some((s.dir.clone(), s.own_dir)),
                    s.beside.clone().map(|dir| (dir, false)),
                ]
            })
            .flatten()
            .collect();
        let asker = Asker {
            net: net.clone(),
            copy: copy.clone(),
            current,
            online,
            last_check_file: last_check_file.clone(),
        };
        let (send, receive) = channel();
        let waker = wake.clone();
        let spawned = std::thread::Builder::new().name("update-check".into()).spawn(move || {
            for (dir, own_dir) in leftovers { self_update::remove_stale(&dir, own_dir); }
            if !enabled { return; }
            // At most one automatic check every 12 hours, as on Android: a launch inside the
            // interval asks nothing (Check for updates now still does, and records its check).
            if let Some(file) = &last_check_file {
                let now = now_ms();
                if !nightjar_policy::update::UpdatePolicy::is_check_due(true, read_last_check(file, beta), now) {
                    eprintln!("nightjar: update check: checked recently, the next due launch checks again");
                    return;
                }
            }
            // One attempt: offline fails fast in `check`, and the next launch tries again
            // (no waiting here for a network that is not up yet).
            match check(&*net, &copy, beta, current, online, last_check_file.as_deref()) {
                Ok(Some(release)) => {
                    eprintln!("nightjar: update check: Nightjar {} is available", release.version);
                    if let Err(refused) = &release.asset { eprintln!("nightjar: update check: no Update now: {refused:?}"); }
                    let _ = send.send(release);
                    waker();
                }
                Ok(None) => eprintln!("nightjar: update check: up to date"),
                Err(e) => eprintln!("nightjar: update check: {e}"),
            }
        });
        if let Err(e) = spawned {
            eprintln!("nightjar: update check: no thread: {e}");
        }
        // Off, the copy still answers Check for updates now, and an update it finds installs.
        if !enabled {
            return Self {
                asker: Some(asker),
                beta,
                found,
                steps,
                wake: Some(wake),
                failure,
                ..Self::default()
            };
        }
        Self {
            pending: Some(receive),
            asker: Some(asker),
            beta,
            found,
            steps,
            wake: Some(wake),
            failure,
            ..Self::default()
        }
    }

    /// Follows the Beta releases switch, on every pass of the main loop. True when it was just
    /// turned on: the last check did not ask for betas, so the next one is due.
    pub fn set_beta(&mut self, beta: bool) -> bool {
        if beta == self.beta {
            return false;
        }
        self.beta = beta;
        // A Check for updates now still waiting asked for the other kind of release.
        if self.asked.take().is_some() {
            self.last_check_status = crate::ui::UpdateCheckStatus::Idle;
        }
        self.withdraw_beta();
        beta
    }

    /// With Beta releases off, a beta found earlier is not offered any more. One already on its way
    /// finishes; if it stops or fails, its notice goes too.
    fn withdraw_beta(&mut self) {
        if !self.beta
            && self.job.is_none()
            && (self.found.as_ref()).is_some_and(|found| !is_final(&found.version))
        {
            self.found = None;
            self.failure = None;
            self.last_check_status = crate::ui::UpdateCheckStatus::Idle;
        }
    }

    /// Check for updates now: one check, asked for by the user. False when this copy doesn't check
    /// or a check or download is already running; its answer comes from [`Self::answer`].
    pub fn check_now(&mut self) -> bool {
        if self.asked.is_some() || self.job.is_some() {
            return false;
        }
        let Some(asker) = &self.asker else {
            return false;
        };
        let (net, copy, current, online) = (
            asker.net.clone(),
            asker.copy.clone(),
            asker.current,
            asker.online,
        );
        let last_check_file = asker.last_check_file.clone();
        let beta = self.beta;
        let wake = self.wake.clone();
        let (send, receive) = channel();
        let spawned = std::thread::Builder::new()
            .name("update-check-now".into())
            .spawn(move || {
                let _ = send.send(check(
                    &*net,
                    &copy,
                    beta,
                    current,
                    online,
                    last_check_file.as_deref(),
                ));
                if let Some(wake) = wake {
                    wake();
                }
            });
        match spawned {
            Ok(_) => {
                self.asked = Some(receive);
                self.last_check_status = crate::ui::UpdateCheckStatus::Checking;
            }
            Err(e) => {
                eprintln!("nightjar: update check: no thread: {e}");
                self.answer = Some(Answer::Failed);
                self.last_check_status = crate::ui::UpdateCheckStatus::Failed;
            }
        }
        true
    }

    /// Whether Check for updates now is waiting for GitHub.
    #[cfg(test)]
    pub fn checking(&self) -> bool {
        self.asked.is_some()
    }

    /// Live status for the Settings -> App and About "Check for updates now" controls.
    pub fn ui_status(&self) -> crate::ui::UpdateCheckStatus {
        if self.asked.is_some() {
            return crate::ui::UpdateCheckStatus::Checking;
        }
        if !matches!(self.last_check_status, crate::ui::UpdateCheckStatus::Idle) {
            return self.last_check_status.clone();
        }
        if let Some(release) = &self.found {
            return crate::ui::UpdateCheckStatus::Available(release.version.clone());
        }
        crate::ui::UpdateCheckStatus::Idle
    }

    /// Check for updates now's answer, once.
    pub fn answer(&mut self) -> Option<Answer> {
        self.answer.take()
    }

    /// Whether a stream is running or starting. Called on every pass of the main loop, so a stream
    /// never shares the network with a download or loses Nightjar to an installer.
    pub fn hold(&mut self, busy: bool) {
        if busy != self.held {
            self.stream_mark = busy
                .then(|| self_update::Mark::new(self_update::STREAM_MUTEX))
                .and_then(|mark| mark.map_err(|e| eprintln!("nightjar: update: {e}")).ok());
        }
        self.held = busy;
        if busy && self.job.is_some() {
            eprintln!("nightjar: update: a stream is starting, the download stops");
            self.cancel();
        }
    }

    /// Update now was clicked.
    fn update_now(&mut self) {
        if self.held || self.job.is_some() {
            return;
        }
        // The last setup failed, and this launch hasn't asked GitHub what to download: ask now. The
        // answer replaces this notice with the release.
        if matches!(
            &self.found,
            Some(Release {
                asset: Err(Failure::NotInstalled),
                ..
            })
        ) {
            self.check_now();
            return;
        }
        let (Some(steps), Some(release)) = (&self.steps, &self.found) else {
            return;
        };
        if (steps.stream_elsewhere)() {
            eprintln!("nightjar: update: refused: another Nightjar is streaming");
            self.failure = Some(Failure::StreamElsewhere);
            return;
        }
        let asset = match &release.asset {
            Ok(asset) => asset.clone(),
            Err(refused) => {
                eprintln!("nightjar: update: refused: {refused:?}");
                self.failure = Some(refused.clone());
                return;
            }
        };
        let wake = self.wake.clone().unwrap_or_else(|| Arc::new(|| {}));
        let progress = Arc::new(Progress {
            cancel: AtomicBool::new(false),
            received: AtomicU64::new(0),
            wake: wake.clone(),
        });
        let (send, done) = channel();
        let (net, allow, part, shared, size) = (
            steps.net.clone(),
            steps.allow,
            steps.part(),
            progress.clone(),
            asset.size,
        );
        let prepare = steps.prepare.clone();
        let spawned = std::thread::Builder::new()
            .name("update-download".into())
            .spawn(move || {
                let downloaded = self_update::download(&*net, allow, &asset, &part, &shared);
                let prepared = downloaded.and_then(|()| {
                    prepare.map_or(Ok(()), |prepare| prepare(&part, &asset, &shared.cancel))
                });
                let result = prepared.map(|()| part);
                // Nobody waits any more: Cancel arrived after the last check. cancel() sets the flag
                // before it looks in the channel, so one of the two always sees the file.
                let part = result.as_ref().ok().cloned();
                let unwanted = send.send(result).is_err() || shared.cancel.load(Ordering::SeqCst);
                if let (true, Some(part)) = (unwanted, part) {
                    let _ = std::fs::remove_file(part);
                }
                wake();
            });
        match spawned {
            Ok(_) => {
                self.failure = None;
                self.job = Some(Job {
                    progress,
                    size,
                    done,
                });
            }
            Err(e) => self.failure = Some(Failure::Network(e.to_string())),
        }
    }

    /// Cancel was clicked, or a stream is starting: the thread drops its file at its next chunk.
    fn cancel(&mut self) {
        let Some(job) = self.job.take() else { return };
        job.progress.cancel.store(true, Ordering::SeqCst);
        // The download may have finished just before: its file has no other owner now.
        if let Ok(Ok(part)) = job.done.try_recv()
            && let Err(e) = std::fs::remove_file(&part)
        {
            eprintln!("nightjar: update: leftover {}: {e}", part.display());
        }
        self.withdraw_beta();
    }

    /// Takes in what the threads finished, once per pass of the main loop. A verified download that
    /// nothing stands in the way of comes back: the caller saves what the next Nightjar reads, then
    /// gives it to [`Self::hand_over`].
    pub fn step(&mut self) -> Option<PathBuf> {
        if let Some(release) = self.pending.as_ref().and_then(|r| r.try_recv().ok()) {
            self.pending = None;
            if !self.beta && !is_final(&release.version) {
                eprintln!("nightjar: update check: Beta releases was turned off");
            } else if self.skipped.as_deref() == Some(release.version.as_str()) {
                eprintln!(
                    "nightjar: update check: Nightjar {} was skipped",
                    release.version
                );
            } else {
                self.found = Some(release);
            }
        }
        if let Some(answer) = self.asked.as_ref().and_then(|r| match r.try_recv() {
            Ok(answer) => Some(answer),
            Err(TryRecvError::Empty) => None,
            Err(TryRecvError::Disconnected) => Some(Err("the check stopped".into())),
        }) {
            self.asked = None;
            self.answer = Some(match answer {
                Ok(Some(release)) => {
                    eprintln!(
                        "nightjar: update check now: Nightjar {} is available",
                        release.version
                    );
                    self.last_check_status =
                        crate::ui::UpdateCheckStatus::Available(release.version.clone());
                    // A notice dismissed earlier shows again; a download in progress keeps its own.
                    if self.job.is_none() {
                        self.failure = None;
                        self.found = Some(release);
                    }
                    Answer::Found
                }
                Ok(None) => {
                    eprintln!("nightjar: update check now: up to date");
                    self.last_check_status = crate::ui::UpdateCheckStatus::UpToDate;
                    Answer::UpToDate
                }
                Err(e) => {
                    eprintln!("nightjar: update check now: {e}");
                    self.last_check_status = crate::ui::UpdateCheckStatus::Failed;
                    Answer::Failed
                }
            });
        }
        let job = self.job.as_ref()?;
        let result = match job.done.try_recv() {
            Ok(result) => result,
            Err(TryRecvError::Empty) => return None,
            Err(TryRecvError::Disconnected) => Err(Failure::Network("the download stopped".into())),
        };
        self.job = None;
        let ready = result.and_then(|part| self.refusal(&part).map(|()| part));
        self.settle(ready)
    }

    /// True when Nightjar should exit now for the update: the installer is running, or the new
    /// AppImage or Mac app has started.
    pub fn hand_over(&mut self, part: &Path) -> bool {
        let result = self.apply(part);
        self.settle(result).is_some()
    }

    fn settle<T>(&mut self, result: Result<T, Failure>) -> Option<T> {
        match result {
            Ok(value) => Some(value),
            Err(Failure::Cancelled) => None,
            Err(failure) => {
                eprintln!("nightjar: update: {failure:?}");
                self.failure = Some(failure);
                self.withdraw_beta();
                None
            }
        }
    }

    /// What stops the update now that the download is here. The file goes with it.
    fn refusal(&self, part: &Path) -> Result<(), Failure> {
        let Some(steps) = &self.steps else {
            return Err(Failure::Cancelled);
        };
        let refused = if (steps.stream_elsewhere)() {
            Failure::StreamElsewhere
        } else if (steps.setup_running)() {
            // A second setup would stop at once and start Nightjar, on files the first is replacing.
            Failure::Apply("another Nightjar is installing an update".into())
        } else {
            return Ok(());
        };
        if let Err(e) = std::fs::remove_file(part) {
            eprintln!("nightjar: update: leftover {}: {e}", part.display());
        }
        Err(refused)
    }

    fn apply(&self, part: &Path) -> Result<(), Failure> {
        let (Some(steps), Some(release)) = (&self.steps, &self.found) else {
            return Err(Failure::Cancelled);
        };
        let Ok(asset) = &release.asset else {
            return Err(Failure::NoInstaller);
        };
        let marker = steps.marker.as_deref();
        if let Some(marker) = marker {
            let attempt = Attempt {
                version: release.version.clone(),
                url: release.url.clone(),
            };
            if let Err(e) = self_update::write_attempt(marker, &attempt) {
                eprintln!("nightjar: update: {}: {e}", marker.display());
            }
        }
        let result = (steps.apply)(part, asset);
        if result.is_err()
            && let Some(marker) = marker
        {
            let _ = std::fs::remove_file(marker);
        }
        result
    }

    /// The notice over the launcher until it is opened or dismissed.
    pub fn show(&mut self, ctx: &egui::Context) {
        let Some(release) = &self.found else { return };
        let refused = self.failure.as_ref().is_some_and(Failure::is_final);
        let state = crate::update_banner::UpdateBannerState {
            version: release.version.clone(),
            url: release.url.clone(),
            progress: self
                .job
                .as_ref()
                .map(|job| (job.progress.received.load(Ordering::Relaxed), job.size)),
            failure_text: self
                .failure
                .as_ref()
                .map(|f| failure_text(f, &release.version)),
            can_install: self.steps.is_some() && !refused,
            opens_page: !cfg!(target_os = "tvos"),
            held: self.held,
            install_command: self_update::downloaded_package_command(&release.version),
        };
        match crate::update_banner::show(ctx, &state) {
            Some(crate::update_banner::UpdateBannerAction::UpdateNow) => self.update_now(),
            Some(crate::update_banner::UpdateBannerAction::Cancel) => self.cancel(),
            Some(crate::update_banner::UpdateBannerAction::OpenDownloadPage(url)) => {
                if let Err(e) = crate::sdl::open_url(&url) {
                    eprintln!("nightjar: update page: {e}");
                }
                self.found = None;
                self.failure = None;
            }
            Some(crate::update_banner::UpdateBannerAction::CopyCommand(command)) => {
                crate::sdl::copy_text(&command);
                ctx.copy_text(command);
            }
            Some(crate::update_banner::UpdateBannerAction::SkipVersion) => self.skip(),
            Some(crate::update_banner::UpdateBannerAction::Close) => {
                self.found = None;
                self.failure = None;
            }
            None => {}
        }
    }
}

fn failure_text(failure: &Failure, version: &str) -> String {
    match failure {
        Failure::NoInstaller => {
            tr("This release has no installer for this copy of Nightjar.").to_owned()
        }
        Failure::NoDigest => {
            tr("This release has no checksum, so it was not installed.").to_owned()
        }
        Failure::Digest => {
            tr("The download failed its checksum, so it was not installed.").to_owned()
        }
        Failure::Size => tr("The download has the wrong size, so it was not installed.").to_owned(),
        Failure::Address(_) => {
            tr("The download came from an unexpected address, so it was not installed.").to_owned()
        }
        Failure::Network(why) => trf("The download failed: {}", &[why]),
        Failure::Apply(why) => trf("The update could not start: {}", &[why]),
        Failure::Restart(why) => trf(
            "The new version is installed, but could not start: {}",
            &[why],
        ),
        Failure::NotInstalled => trf("Nightjar {} did not install.", &[&version]),
        Failure::StreamElsewhere => {
            tr("Another Nightjar window is streaming, so nothing was installed.").to_owned()
        }
        Failure::Cancelled => String::new(),
    }
}

fn is_final(version: &str) -> bool {
    nightjar_policy::update::is_strict_stable_tag(version)
}

/// What the last run's update left, when this run isn't that version or newer. It may have been a
/// beta, whatever the switch says now.
fn failed_attempt(marker: &Path, current: &str) -> Option<Attempt> {
    self_update::take_attempt(marker)
        .filter(|attempt| nightjar_policy::update::newer_release_tag(&attempt.version, current))
}

/// Asks GitHub, with `beta` for its list of releases, and for the latest full one only when nothing
/// in the list is for this copy. Its answer counts as a check in `last_check_file`, also a refusal
/// for asking too often. Offline, or with GitHub out of reach, nothing was checked: the next launch
/// asks again, as on Android.
fn check(
    net: &dyn Transport,
    copy: &CopyKind,
    beta: bool,
    current: &str,
    online: fn() -> bool,
    last_check_file: Option<&Path>,
) -> Result<Option<Release>, String> {
    if !online() {
        return Err("skipped, offline".into());
    }
    let ask = |address| ask(net, address, beta, last_check_file);
    if beta && let Some(newest) = newest_listed(&ask(RELEASES)?, copy)? {
        return Ok(offer_beta(newest, current, copy));
    }
    offer(&ask(LATEST)?, current, copy)
}

fn ask(
    net: &dyn Transport,
    address: &str,
    beta: bool,
    last_check_file: Option<&Path>,
) -> Result<String, String> {
    let response = self_update::open(net, address, self_update::api_host, true)
        .map_err(|e| format!("{e:?}"))?;
    let status = response.status;
    let mut body = Vec::new();
    response
        .body
        .take(4 << 20)
        .read_to_end(&mut body)
        .map_err(|e| format!("read: {e}"))?;
    if let (Some(file), 200 | 403 | 429) = (last_check_file, status) {
        write_last_check(file, now_ms(), beta);
    }
    match status {
        200 => String::from_utf8(body).map_err(|_| "the answer is not UTF-8".into()),
        403 | 429 => Err(format!("GitHub rate limit (HTTP {status})")),
        _ => Err(format!("GitHub answered HTTP {status}")),
    }
}

/// The HTTP User-Agent for update checks: plain `Nightjar`, with no version or OS, so GitHub
/// learns nothing about which Nightjar version or platform asked. Both arguments are accepted
/// (and ignored) so existing callers keep their shape.
pub fn user_agent(_version: &str, _target_os: &str) -> String {
    "Nightjar".into()
}

/// Windows says the internet is reachable (not only a local network).
#[cfg(windows)]
fn online() -> bool {
    use windows::Networking::Connectivity::{NetworkConnectivityLevel, NetworkInformation};
    NetworkInformation::GetInternetConnectionProfile()
        .and_then(|profile| profile.GetNetworkConnectivityLevel())
        .is_ok_and(|level| level == NetworkConnectivityLevel::InternetAccess)
}

/// Interleaves IPv6 and IPv4 socket addresses (preserving order within each family, starting
/// with whichever family appeared first) so one unreachable address family does not starve the other.
#[cfg(any(not(windows), test))]
fn order_probe_addresses(
    addresses: impl IntoIterator<Item = std::net::SocketAddr>,
) -> Vec<std::net::SocketAddr> {
    let mut v4 = std::collections::VecDeque::new();
    let mut v6 = std::collections::VecDeque::new();
    let mut first_v6 = None;
    for addr in addresses {
        if first_v6.is_none() {
            first_v6 = Some(addr.is_ipv6());
        }
        if addr.is_ipv6() {
            v6.push_back(addr);
        } else {
            v4.push_back(addr);
        }
    }
    let mut ordered = Vec::with_capacity(v4.len() + v6.len());
    let mut take_v6 = first_v6.unwrap_or(false);
    while !v4.is_empty() || !v6.is_empty() {
        let next = if take_v6 {
            v6.pop_front().or_else(|| v4.pop_front())
        } else {
            v4.pop_front().or_else(|| v6.pop_front())
        };
        if let Some(addr) = next {
            ordered.push(addr);
        }
        take_v6 = !take_v6;
    }
    ordered
}

#[cfg(any(not(windows), test))]
fn any_address_reachable(
    addresses: impl IntoIterator<Item = std::net::SocketAddr>,
    timeout: std::time::Duration,
) -> bool {
    order_probe_addresses(addresses)
        .into_iter()
        .take(6)
        .any(|addr| std::net::TcpStream::connect_timeout(&addr, timeout).is_ok())
}

/// Off Windows there is no connectivity API to ask: a short TCP probe of the host the check
/// itself would ask (GitHub's API, port 443) says whether a request could go out at all.
#[cfg(not(windows))]
fn online() -> bool {
    use std::net::ToSocketAddrs;
    let Ok(addresses) = ("api.github.com", 443).to_socket_addrs() else {
        return false;
    };
    any_address_reachable(addresses, std::time::Duration::from_secs(2))
}

/// The time now in milliseconds since the Unix epoch (0 when the clock is before it).
fn now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |span| span.as_millis() as i64)
}

/// The last automatic or manual check's time, or 0 (never checked) when the file is missing
/// or unreadable, or when `beta` is wanted and that check did not ask for betas.
fn read_last_check(file: &Path, beta: bool) -> i64 {
    let text = std::fs::read_to_string(file).unwrap_or_default();
    let (time, asked_beta) = match text.trim().split_once(' ') {
        Some((time, _)) => (time, true),
        None => (text.trim(), false),
    };
    if beta && !asked_beta {
        return 0;
    }
    time.parse().unwrap_or(0)
}

/// Keeps `ms` as the last check's time, and whether it asked for betas, beside the skipped version.
/// Best effort: a failed write only means the next launch checks again.
fn write_last_check(file: &Path, ms: i64, beta: bool) {
    let text = format!("{ms}{}", if beta { " beta" } else { "" });
    if let Err(e) = std::fs::write(file, text) {
        eprintln!("nightjar: update check: {}: {e}", file.display());
    }
}

#[cfg(test)]
mod tests;
