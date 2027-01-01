//! Bridges `nightjar-core::http::HostClient` to the pure UI page traits (`CoopSource`,
//! `FolderSource`, `RemoteProbe`, `session_page::Api`) via a thin local newtype,
//! plus stream overlay `Session and graphics` host helpers.

use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use nightjar_core::hosts::client_pool::PooledHostClient;
use nightjar_core::http::native_api::capabilities::Capabilities;
use nightjar_core::http::native_api::error::ErrorCode;
use nightjar_core::http::native_api::radeon::{Radeon, SettingsWrite};
use nightjar_core::http::native_api::session::{ActionId, GameTarget, Owner, Session, State};
use nightjar_core::http::{
    ClientIdentity, Coop, CoopJoined, Error, Feature, FileError, FileList, FolderEntries,
    HostCapabilities, HostClient, NativeCapabilities, RemoteCheck, SharedFolder, TransferCancel,
    Uploaded,
};
use nightjar_desktop_config::hosts_types::Waker;
use nightjar_desktop_config::strings::tr;
use nightjar_desktop_media::stream;
use nightjar_desktop_ui::coop_page::CoopSource;
use nightjar_desktop_ui::folders_page::FolderSource;
use nightjar_desktop_ui::host_page::{RemoteAccess, RemoteProbe};
use nightjar_desktop_ui::session_page::{self, Hints, HostExit};
use nightjar_desktop_ui::ui;
use nightjar_desktop_ui::ui::files::FileHost;
use nightjar_policy::launch::Leaving;

use crate::hosts::{Host, client_for};

/// Local orphan-rule newtype wrapping [`PooledHostClient`] for UI page worker traits.
pub struct HostClientPage(PooledHostClient, String, Option<SessionQuit>);

struct SessionQuit {
    target: crate::hosts::QuitTarget,
    legacy_game: Option<(i32, String)>,
    base: HostCapabilities,
    native: std::sync::OnceLock<HostCapabilities>,
}

impl SessionQuit {
    // Older hosts cannot bind Close game to a launch. Recheck the live stream
    // before sending a Quit that Home's pre-launch snapshot could not confirm.
    fn check_legacy_game(session: &Session, id: i32, uuid: &str) -> bool {
        id != 0
            && session.state == State::Streaming
            && session.game_running
            && session.owner == Owner::You
            && session.app.as_ref().is_some_and(|app| {
                app.app_id == id as u32
                    && (uuid.is_empty() || uuid.eq_ignore_ascii_case(&app.install_id))
            })
            && session
                .actions
                .iter()
                .any(|a| a.id == ActionId::CloseGame && a.allowed)
    }

    fn check_grants(&self, read: &NativeCapabilities) {
        self.native.get_or_init(|| self.base.with_native(read));
    }

    fn quit_target(&self, native: bool) -> Result<Option<&GameTarget>, Error> {
        let game = self.target.as_ref().map(Option::as_ref).map_err(|_| {
            Error::InvalidArgument(
                tr("The PC runs another app now. Check the screen and try again.").into(),
            )
        })?;
        let caps = self.native.get();
        if game.is_none() && caps.unwrap_or(&self.base).targeted_quit()
            || native
                && game.is_some()
                && !caps.is_some_and(|caps| caps.has(nightjar_core::http::Feature::TargetedQuit))
        {
            return Err(Error::InvalidArgument(
                tr("Not available right now.").into(),
            ));
        }
        Ok(game)
    }
}

impl HostClientPage {
    fn new(
        identity: &Arc<ClientIdentity>,
        record: &crate::config::HostRecord,
        address: &str,
    ) -> Result<Self, String> {
        Ok(Self(
            client_for(identity, record, address)?,
            record.server_id().to_owned(),
            None,
        ))
    }

    fn quit_target(&self, native: bool) -> Result<Option<&GameTarget>, Error> {
        let session = self.2.as_ref().ok_or(Error::Cancelled)?;
        let target = session.quit_target(native)?;
        if native
            && let Some((id, uuid)) = &session.legacy_game
            && !SessionQuit::check_legacy_game(&self.0.session()?, *id, uuid)
        {
            return Err(Error::InvalidArgument(
                tr("The PC runs another app now. Check the screen and try again.").into(),
            ));
        }
        Ok(target)
    }
}

impl CoopSource for HostClientPage {
    fn coop(&self) -> Result<Coop, Error> {
        self.0.coop()
    }
    fn join(&self, session: u32) -> Result<CoopJoined, Error> {
        self.0.join_coop(session)
    }
    fn cancel(&self) {
        self.0.cancel_pending_requests();
    }
}

impl FolderSource for HostClientPage {
    fn folders(&self) -> Result<Vec<SharedFolder>, FileError> {
        self.0.shared_folders()
    }
    fn entries(&self, id: &str, path: &str) -> Result<FolderEntries, FileError> {
        self.0.folder_entries(id, path)
    }
    fn save(
        &self,
        id: &str,
        path: &str,
        listed: u64,
        dir: &Path,
        progress: &mut dyn FnMut(u64, u64),
        stop: &TransferCancel,
    ) -> Result<PathBuf, FileError> {
        self.0
            .save_folder_file(id, path, listed, dir, progress, stop)
    }
    fn upload(
        &self,
        id: &str,
        path: &str,
        file: &mut dyn Read,
        length: u64,
        progress: &mut dyn FnMut(u64, u64),
        stop: &TransferCancel,
    ) -> Result<Uploaded, FileError> {
        self.0
            .upload_folder_file(id, path, file, length, progress, stop)
    }
    fn cancel(&self) {
        self.0.cancel_pending_requests();
    }
}

impl ui::DvrClipSource for HostClientPage {
    fn list(
        &self,
        limit: u32,
        cursor: Option<&str>,
    ) -> Result<nightjar_core::http::native_api::dvr::ClipList, String> {
        self.0.dvr_clips(limit, cursor).map_err(|e| e.to_string())
    }

    fn download(
        &self,
        id: &str,
        dest: &Path,
        progress: &mut dyn FnMut(u64, u64),
    ) -> Result<(std::path::PathBuf, u64), String> {
        self.0
            .download_dvr_clip_unique(id, dest, progress)
            .map_err(|e| e.to_string())
    }

    fn delete(&self, id: &str) -> Result<(), String> {
        self.0.delete_dvr_clip(id).map_err(|e| e.to_string())
    }

    fn cancel(&self) {
        self.0.cancel_pending_requests();
    }
}

impl RemoteProbe for HostClientPage {
    fn check(&self, unique_id: &str) -> Result<RemoteCheck, Error> {
        self.0.remote_check(unique_id)
    }
    fn cancel(&self) {
        self.0.cancel_pending_requests();
    }
}

impl session_page::Api for HostClientPage {
    fn server_id(&self) -> &str {
        &self.1
    }
    fn server_info_id(&self) -> Result<String, Error> {
        Ok(self.0.server_info_https()?.unique_id)
    }
    fn capabilities(&self) -> Result<Capabilities, Error> {
        let read = self.0.native_capabilities_with_files()?;
        if let Some(session) = &self.2 {
            // The page reads this before servicing any queued exit. Use its fresh grants.
            session.check_grants(&read);
        }
        Ok(read.capabilities)
    }
    fn session(&self) -> Result<Session, Error> {
        HostClient::session(&self.0)
    }
    fn game_target(&self) -> Option<&GameTarget> {
        self.2.as_ref()?.target.as_ref().ok()?.as_ref()
    }
    fn session_action(&self, action: ActionId) -> Result<Session, Error> {
        let target = match action {
            ActionId::End => {
                let session = self.2.as_ref().ok_or(Error::Cancelled)?;
                Some(session_page::restore_target(
                    &session.target,
                    session.native.get(),
                )?)
            }
            ActionId::CloseGame => self.quit_target(true)?,
            _ => None,
        };
        HostClient::session_action_for(&self.0, action, target)
    }
    fn quit_app(&self) -> Result<bool, Error> {
        self.0.cancel_game(self.quit_target(false)?)
    }
    fn radeon(&self) -> Result<Radeon, Error> {
        HostClient::radeon(&self.0)
    }
    fn write_radeon(&self, write: &SettingsWrite) -> Result<Radeon, Error> {
        HostClient::write_radeon(&self.0, write)
    }
}

/// Creating a client can read the system hostname from disk. Defer it to the access worker.
struct FilesClient<F>(std::sync::LazyLock<Result<HostClientPage, String>, F>);

impl<F: FnOnce() -> Result<HostClientPage, String>> FilesClient<F> {
    fn client(&self) -> Result<&HostClientPage, Error> {
        self.0
            .as_ref()
            .map_err(|why| Error::InvalidArgument(why.clone()))
    }
}

impl<F> FileHost for FilesClient<F>
where
    F: FnOnce() -> Result<HostClientPage, String> + Send + Sync + 'static,
{
    fn capabilities(&self) -> Result<NativeCapabilities, Error> {
        let client = self.client()?;
        let caps = client.0.native_capabilities_with_files()?;
        crate::config::verify_server_id(&client.1, &caps.capabilities.host.unique_id)?;
        Ok(caps)
    }

    fn list(&self) -> Result<FileList, FileError> {
        self.client()?.0.list_files()
    }

    fn upload(
        &self,
        name: &str,
        file: &mut dyn Read,
        length: u64,
        progress: &mut dyn FnMut(u64, u64),
        stop: &TransferCancel,
    ) -> Result<Uploaded, FileError> {
        self.client()?
            .0
            .upload_file(name, file, length, progress, stop)
    }

    fn download(
        &self,
        name: &str,
        listed: u64,
        dest: &Path,
        progress: &mut dyn FnMut(u64, u64),
        stop: &TransferCancel,
    ) -> Result<u64, FileError> {
        self.client()?
            .0
            .download_to_path(name, listed, dest, progress, stop)
    }
}

fn page_client(
    identity: Option<&Arc<ClientIdentity>>,
    host: &Host,
) -> Result<HostClientPage, String> {
    match identity {
        Some(identity) => HostClientPage::new(identity, &host.record, host.connect_address()),
        None => Err(
            tr("Nightjar has no client identity yet. Restart Nightjar and try again.").to_owned(),
        ),
    }
}

/// Command::RemoteCheck: checks `host` unless a check is running. One that cannot start says
/// why on the page.
pub fn start_check(
    remote: &mut RemoteAccess,
    identity: Option<&Arc<ClientIdentity>>,
    host: &Host,
    waker: Waker,
) {
    if remote.running() {
        return;
    }
    match page_client(identity, host) {
        Ok(client) => remote.start(
            host.id,
            Arc::new(client),
            host.record.server_id().to_owned(),
            waker,
        ),
        Err(error) => remote.fail(host.id, error),
    }
}

/// Command::SharedFolders: opens the shared-folders page for `host`, reporting why if it cannot.
pub fn start_folders(
    folders: &mut nightjar_desktop_ui::folders_page::SharedFolders,
    identity: Option<&Arc<ClientIdentity>>,
    host: &Host,
    waker: Waker,
) {
    match page_client(identity, host) {
        Ok(client) => folders.open(host.id, Arc::new(client), waker),
        Err(error) => folders.fail(host.id, error),
    }
}

/// Destination folder for saved DVR clips: OS Videos/`Nightjar Clips` (falling back to Downloads
/// when a headless environment exposes no Videos directory), or on iPhone and iPad `Clips` in
/// Nightjar's folder of the Files app.
pub fn clips_output_dir() -> Result<PathBuf, String> {
    let user = directories::UserDirs::new();
    clips_folder(
        cfg!(target_os = "ios"),
        user.as_ref().and_then(|dirs| {
            dirs.video_dir()
                .or_else(|| dirs.download_dir())
                .map(Path::to_path_buf)
        }),
        nightjar_desktop_config::downloads_dir(),
    )
    .ok_or_else(|| {
        tr(nightjar_desktop_config::strings::en(
            "This system names no Videos folder, so clips cannot be saved.",
        ))
        .to_owned()
    })
}

/// `user`: the user's Videos or Downloads. An iOS app has neither, though `directories` names
/// folders beside the app's own, where iOS lets nothing be made.
fn clips_folder(ios: bool, user: Option<PathBuf>, downloads: Option<PathBuf>) -> Option<PathBuf> {
    if ios {
        return downloads.map(|folder| folder.join("Clips"));
    }
    user.or(downloads).map(|base| base.join("Nightjar Clips"))
}

/// Command::DvrClips: opens the Host Details Clips browser for `host`, reporting why if it cannot.
pub fn start_dvr_clips(
    clips: &mut ui::DvrClips,
    identity: Option<&Arc<ClientIdentity>>,
    host: &Host,
    waker: Waker,
) {
    match page_client(identity, host) {
        Ok(client) => clips.open(host.id, Arc::new(client), clips_output_dir(), waker),
        Err(error) => clips.fail(host.id, error),
    }
}

/// Command::Coop: opens the co-op sessions page for `host`, reporting why if it cannot.
pub fn start_coop(
    coop: &mut nightjar_desktop_ui::coop_page::CoopSessions,
    identity: Option<&Arc<ClientIdentity>>,
    host: &Host,
    waker: Waker,
) {
    match page_client(identity, host) {
        Ok(client) => coop.open(host.id, Arc::new(client), waker),
        Err(error) => coop.fail(host.id, error),
    }
}

/// The Files page of `host`, made unless it is there already. Err, in the words to show, while
/// files of another PC are on their way, or when the PC cannot be asked.
fn files_page<'a>(
    launcher: &'a mut ui::Launcher,
    identity: Option<&Arc<ClientIdentity>>,
    host: &Host,
    waker: Waker,
) -> Result<&'a mut ui::files::Page, String> {
    let files = &mut launcher.files;
    if files.page.as_ref().is_none_or(|p| p.host != host.id) {
        if files.transferring() {
            return Err(tr("Files are still transferring with another PC. Wait for them, or cancel them on that PC’s Files page, then try again.").to_owned());
        }
        let identity = identity.cloned().ok_or_else(|| {
            tr("Nightjar has no client identity yet. Restart Nightjar and try again.").to_owned()
        })?;
        let record = host.record.clone();
        let address = host.connect_address().to_owned();
        let client = FilesClient(std::sync::LazyLock::new(move || {
            HostClientPage::new(&identity, &record, &address)
        }));
        files.page = Some(ui::files::Page::new(
            host.id,
            Arc::new(client),
            host.info.as_ref(),
            ui::files::downloads_folder,
            waker,
        ));
    }
    files.page.as_mut().ok_or_else(String::new)
}

/// Command::OpenFiles: opens the Files page for `host` unless another host is still transferring.
pub fn open_files(
    launcher: &mut ui::Launcher,
    identity: Option<&Arc<ClientIdentity>>,
    host: &Host,
    waker: Waker,
) {
    match files_page(launcher, identity, host, waker).map(drop) {
        Ok(()) => launcher.open(ui::Screen::Files(host.id)),
        Err(why) => launcher.message(tr("Files could not open"), why),
    }
}

/// Sends files dropped onto the stream of `host`, which the notices call `pc`.
pub fn send_dropped(
    launcher: &mut ui::Launcher,
    identity: Option<&Arc<ClientIdentity>>,
    host: &Host,
    waker: Waker,
    paths: Vec<PathBuf>,
    pc: &str,
) -> Result<(), String> {
    if host
        .info
        .as_ref()
        .is_some_and(|i| !i.capabilities.has(Feature::NativeApi))
    {
        return Err(tr("This PC’s streaming app has no file transfer.").to_owned());
    }
    files_page(launcher, identity, host, waker)?.send_dropped(paths, pc);
    Ok(())
}

/// The Control Center hands a confirmed exit to the Session page on the next frame.
/// A side change cannot carry that approval to the other PC, even on legacy hosts.
pub(crate) struct PendingExit {
    source: std::sync::Weak<stream::pipeline::Shared>,
    exit: HostExit,
    target: crate::hosts::QuitTarget,
}

impl PendingExit {
    pub(crate) fn new(shared: &Arc<stream::pipeline::Shared>, exit: HostExit) -> Self {
        Self {
            source: Arc::downgrade(shared),
            exit,
            target: shared.quit_target(),
        }
    }

    fn for_stream(
        self,
        shared: &Arc<stream::pipeline::Shared>,
    ) -> Option<(HostExit, crate::hosts::QuitTarget)> {
        self.source
            .ptr_eq(&Arc::downgrade(shared))
            .then_some((self.exit, self.target))
    }
}

/// Opens the in-stream `Session and graphics` page for a running [`stream::Streaming`].
pub fn open_session_page(
    streaming: &stream::Streaming,
    waker: Waker,
    pending_exit: Option<PendingExit>,
    snapshot: &SessionSnapshot,
) -> session_page::Page {
    let identity = streaming.plan.identity.clone();
    let record = streaming.plan.record.clone();
    let address = record.address.clone();
    let (exit, target) = match pending_exit
        .and_then(|pending| pending.for_stream(&streaming.shared))
        .filter(|(exit, target)| snapshot.exits(streaming.host_id, target).contains(exit))
    {
        Some((exit, target)) => (Some(exit), target),
        None => (None, streaming.quit_target()),
    };
    let base = streaming.plan.info.capabilities.clone();
    let legacy_game = (exit == Some(HostExit::CloseGame)
        && matches!(target, Ok(None))
        && snapshot.before_launch())
    .then(|| {
        let info = &streaming.plan.info;
        let (id, uuid) = streaming
            .app()
            .played(info.current_game, info.current_game_uuid.as_deref());
        (id, uuid.to_owned())
    });
    let page = session_page::Page::open(
        move || {
            let mut page = HostClientPage::new(&identity, &record, &address)?;
            page.2 = Some(SessionQuit {
                target,
                legacy_game,
                base,
                native: Default::default(),
            });
            Ok(page)
        },
        waker,
    );
    if let Some(exit) = exit {
        page.exit(exit);
    }
    page
}

/// Split-screen input can change sides before the next host update.
#[derive(Default)]
pub(crate) struct SessionSnapshot {
    host_id: u64,
    hints: Hints,
    session: Option<Session>,
}

impl SessionSnapshot {
    pub(crate) fn update(&mut self, host: &Host) {
        self.host_id = host.id;
        self.hints = host.native.session_hints(host.info.as_ref());
        if self.session != host.native.session {
            self.session.clone_from(&host.native.session);
        }
    }

    pub(crate) fn hints(&self, host_id: u64) -> Hints {
        if self.host_id == host_id {
            self.hints
        } else {
            Hints::default()
        }
    }

    // The launcher stops polling while streaming. Its last answer can predate
    // the successful launch. Only that specific Close game refusal is obsolete.
    fn before_launch(&self) -> bool {
        self.session.as_ref().is_some_and(|session| {
            let close = session.actions.iter().find(|a| a.id == ActionId::CloseGame);
            match close.and_then(|a| a.reason) {
                Some(ErrorCode::NoSession) => session.state == State::Idle,
                Some(ErrorCode::SessionBusy) => {
                    matches!(session.state, State::Preparing | State::Launching)
                }
                _ => false,
            }
        })
    }

    fn exits(&self, host_id: u64, target: &crate::hosts::QuitTarget) -> Vec<HostExit> {
        session_page::stream_actions(self.hints(host_id), self.session.as_ref(), target)
            .into_iter()
            .filter(|entry| {
                entry.blocked.is_none() || entry.exit == HostExit::CloseGame && self.before_launch()
            })
            .map(|entry| entry.exit)
            .collect()
    }
}

/// The ways out beside Disconnect that end the PC's session or game.
pub fn game_exits(streaming: &stream::Streaming, snapshot: &SessionSnapshot) -> Vec<HostExit> {
    if streaming.facts.role != nightjar_core::http::AppRole::Stream {
        return Vec::new();
    }
    let target = streaming.quit_target();
    let mut exits = if streaming.session_page_available() {
        snapshot.exits(streaming.host_id, &target)
    } else if HostExit::QuitApp.applies_to(&target) {
        vec![HostExit::QuitApp]
    } else {
        Vec::new()
    };
    let leaving = Leaving::of(streaming.shows_desktop(), false);
    exits.retain(|exit| exit.offered(leaving));
    exits
}

/// The connection facts shown under the Session page's actions.
pub fn connection_lines(
    streaming: &stream::Streaming,
    session_link: &str,
) -> Vec<(&'static str, String)> {
    // Once Debug has its Network line, the same figures in the chosen language.
    let network = streaming
        .overlay
        .lines
        .iter()
        .any(|row| row.report().0 == "Network")
        .then(|| stream::overlay::connection_line(&streaming.last_measures));
    session_page::connection_lines(
        &streaming.facts.host_name,
        stream::codec_name(streaming.facts.format),
        (
            streaming.facts.width,
            streaming.facts.height,
            streaming.facts.fps,
        ),
        streaming.facts.bitrate_kbps,
        session_link,
        network.as_deref(),
    )
}

/// Closes Nightjar's menu first, then asks the host to open its own menu on a worker thread.
pub fn open_host_menu(
    streaming: &mut stream::Streaming,
    window: *mut sdl3_sys::everything::SDL_Window,
    pads: &mut nightjar_desktop_media::gamepad::Gamepads,
) {
    if streaming.menu_visible {
        streaming.toggle_menu(window, pads);
    }
    if streaming.menu_visible {
        return;
    }
    let Some(client) = streaming.host_client() else {
        streaming.show_toast(tr("Cannot reach the PC."));
        return;
    };
    let shared = streaming.shared.clone();
    std::thread::spawn(move || {
        shared.notify(stream::pipeline::Notice::HostMenu(
            session_page::host_menu_result(client.couch_menu(true)),
        ));
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use nightjar_core::http::NetworkPath;
    use nightjar_desktop_config::config::HostRecord;
    use nightjar_desktop_ui::host_page::CheckState;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::{Condvar, Mutex};
    use std::time::{Duration, Instant};

    #[test]
    fn native_quit_needs_the_pages_grants_and_keeps_the_streams_target() {
        let target = GameTarget::parse("7.321cc676-7410-4bdf-bd40-ad077d399d19.1").unwrap();
        let info = crate::hosts::tests::native_info();
        let mut fields = info.capabilities.evidence().unwrap().clone();
        fields.game_quit_target = Some("none".into());
        for allowed in [false, true] {
            let session = SessionQuit {
                base: HostCapabilities::from_evidence(fields.clone()),
                target: Ok(Some(target.clone())),
                legacy_game: None,
                native: Default::default(),
            };
            let mut read = crate::hosts::tests::native_caps(&["session.targeted_quit"], false);
            read.capabilities.permissions.launch = true;
            read.capabilities.permissions.host_control = allowed;
            assert!(session.quit_target(true).is_err());
            session.check_grants(&read);
            assert_eq!(session.quit_target(true).is_ok(), allowed);
            assert_eq!(session.quit_target(false).unwrap(), Some(&target));
        }
    }

    #[test]
    fn restore_pc_requires_a_fresh_grant_and_the_original_foreground_launch() {
        let target = GameTarget::parse("7.321cc676-7410-4bdf-bd40-ad077d399d19.1").unwrap();
        let info = crate::hosts::tests::native_info();
        let mut fields = info.capabilities.evidence().unwrap().clone();
        fields.game_quit_target = Some("7.321cc676-7410-4bdf-bd40-ad077d399d19.2".into());
        let bound = Ok(Some(target.clone()));
        for (offered, launch) in [(false, true), (true, false), (true, true)] {
            let session = SessionQuit {
                base: HostCapabilities::from_evidence(fields.clone()),
                target: Ok(Some(target.clone())),
                legacy_game: None,
                native: Default::default(),
            };
            let features = if offered {
                &["session.targeted_end"][..]
            } else {
                &[]
            };
            let mut read = crate::hosts::tests::native_caps(features, false);
            read.capabilities.permissions.launch = launch;
            read.capabilities.permissions.host_control = false;
            let restore = |game| session_page::restore_target(game, session.native.get()).cloned();
            assert!(restore(&bound).is_err());
            session.check_grants(&read);
            assert_eq!(
                restore(&bound).ok(),
                (launch && offered).then(|| target.clone())
            );
            assert!(restore(&Ok(None)).is_err());
            assert!(restore(&Err(Error::NotPaired)).is_err());
            assert!(restore(&Ok(Some(GameTarget::for_stream(7, &target.generation)))).is_err());
        }
    }

    #[test]
    fn a_fresh_targeted_quit_grant_cannot_enable_an_unscoped_request() {
        let session = SessionQuit {
            base: crate::hosts::tests::native_info().capabilities,
            target: Ok(None),
            legacy_game: None,
            native: Default::default(),
        };
        let mut read = crate::hosts::tests::native_caps(&["session.targeted_quit"], false);
        read.capabilities.permissions.launch = true;
        read.capabilities.permissions.host_control = true;
        session.check_grants(&read);
        assert!(session.quit_target(true).is_err());
        assert!(session.quit_target(false).is_err());
    }

    #[test]
    fn legacy_quit_requires_a_fresh_match_for_the_playing_game() {
        let mut live: Session = serde_json::from_str(
            r#"{
            "revision":2,"state":"streaming","owner":"you","game_running":true,
            "app":{"app_id":7,"install_id":"game","title":"Game"},
            "actions":[{"id":"close_game","allowed":true}]
        }"#,
        )
        .unwrap();
        let allows = SessionQuit::check_legacy_game;
        assert!(allows(&live, 7, "GAME"));
        assert!(!allows(&live, 8, "game"));
        assert!(!allows(&live, 7, "replacement"));
        live.owner = Owner::OtherDevice;
        assert!(!allows(&live, 7, "game"));
        live.owner = Owner::You;
        live.actions[0].allowed = false;
        assert!(!allows(&live, 7, "game"));
    }

    #[test]
    fn menu_exits_require_the_presenting_pc_and_its_latest_permissions() {
        let target = Ok(GameTarget::parse(
            "7.321cc676-7410-4bdf-bd40-ad077d399d19.1",
        ));
        let mut snapshot = SessionSnapshot {
            host_id: 3,
            hints: Hints {
                launch: true,
                host_control: true,
                targeted_end: true,
            },
            session: None,
        };
        assert_eq!(
            snapshot.exits(3, &target),
            [HostExit::End, HostExit::CloseGame]
        );
        assert!(snapshot.exits(4, &target).is_empty());
        for (state, reason) in [
            ("idle", "no_session"),
            ("preparing", "session_busy"),
            ("launching", "session_busy"),
        ] {
            snapshot.session = Some(
                serde_json::from_value(serde_json::json!({
                    "revision": 1, "state": state, "owner": "you", "app": null, "game_running": false,
                    "actions": [{"id": "close_game", "allowed": false, "reason": reason}]
                }))
                .unwrap(),
            );
            assert_eq!(
                snapshot.exits(3, &Ok(None)),
                [HostExit::CloseGame],
                "{state}"
            );
            assert!(snapshot.exits(3, &target).contains(&HostExit::CloseGame));
            assert!(snapshot.exits(3, &Err(Error::NotPaired)).is_empty());
            snapshot.session.as_mut().unwrap().actions[0].reason =
                Some(ErrorCode::PermissionRequired);
            assert!(snapshot.exits(3, &Ok(None)).is_empty());
        }

        snapshot.session = Some(
            serde_json::from_str(
                r#"{
            "revision":1,"state":"streaming","owner":"you","app":null,"game_running":true,
            "actions":[{"id":"close_game","allowed":false,"reason":"permission_required"}]
        }"#,
            )
            .unwrap(),
        );
        assert_eq!(snapshot.exits(3, &target), [HostExit::End]);
        snapshot.hints.host_control = false;
        assert_eq!(snapshot.exits(3, &target), [HostExit::End]);
    }

    #[test]
    fn a_queued_quit_belongs_to_the_stream_that_confirmed_it() {
        let side = || stream::pipeline::Shared::new(Arc::new(|| {}), 8);
        let (a, b) = (side(), side());
        let target = GameTarget::for_stream(7, "321cc676-7410-4bdf-bd40-ad077d399d19");
        *a.game_target.lock().unwrap() = (true, Some(target.clone()));
        let queued = PendingExit::new(&a, HostExit::CloseGame);
        *a.game_target.lock().unwrap() = (true, None);
        let (exit, game) = queued.for_stream(&a).unwrap();
        assert_eq!(exit, HostExit::CloseGame);
        assert_eq!(game.unwrap(), Some(target));
        *a.game_target.lock().unwrap() = (false, None);
        let legacy = PendingExit::new(&a, HostExit::QuitApp);
        assert!(legacy.for_stream(&b).is_none());
    }

    use crate::hosts::{Hosts, Reach};

    #[test]
    fn an_ios_clip_goes_where_the_files_app_shows_it() {
        let folder = |name: &str| Some(PathBuf::from(name));
        assert_eq!(
            clips_folder(true, folder("Movies"), folder("Documents")),
            Some(PathBuf::from("Documents").join("Clips")),
            "the app may not make a Movies folder beside its own"
        );
        assert_eq!(
            clips_folder(false, folder("Videos"), folder("Downloads")),
            Some(PathBuf::from("Videos").join("Nightjar Clips"))
        );
        assert_eq!(
            clips_folder(false, None, folder("Downloads")),
            Some(PathBuf::from("Downloads").join("Nightjar Clips"))
        );
        assert_eq!(clips_folder(false, None, None), None);
    }

    struct FakeProbe {
        answer: Mutex<Option<Result<RemoteCheck, Error>>>,
        gate: (Mutex<bool>, Condvar),
        cancels: AtomicUsize,
    }

    impl FakeProbe {
        fn answering(answer: Result<RemoteCheck, Error>) -> Arc<Self> {
            Arc::new(Self {
                answer: Mutex::new(Some(answer)),
                gate: (Mutex::new(false), Condvar::new()),
                cancels: AtomicUsize::new(0),
            })
        }
        fn release(&self) {
            *self.gate.0.lock().unwrap() = true;
            self.gate.1.notify_all();
        }
    }

    impl RemoteProbe for FakeProbe {
        fn check(&self, _: &str) -> Result<RemoteCheck, Error> {
            let mut go = self.gate.0.lock().unwrap();
            while !*go {
                go = self.gate.1.wait(go).unwrap();
            }
            self.answer.lock().unwrap().take().unwrap()
        }
        fn cancel(&self) {
            self.cancels.fetch_add(1, Ordering::SeqCst);
            self.release();
        }
    }

    fn host(address: &str) -> Host {
        let record = HostRecord {
            unique_id: "uid".into(),
            name: "PC".into(),
            address: address.into(),
            ..Default::default()
        };
        let mut hosts = Hosts::without_discovery(vec![record], Arc::new(|| {}));
        let mut host = hosts.list.remove(0);
        host.reach = Reach::Online;
        host
    }

    fn until(label: &str, mut done: impl FnMut() -> bool) {
        let deadline = Instant::now() + Duration::from_secs(5);
        while !done() {
            assert!(Instant::now() < deadline, "timed out waiting for {label}");
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    #[test]
    fn drop_client_is_created_on_the_access_worker() {
        let (tx, rx) = std::sync::mpsc::channel();
        let client = FilesClient(std::sync::LazyLock::new(move || {
            tx.send(std::thread::current().id()).unwrap();
            Err("test".into())
        }));
        let _page = ui::files::Page::new(
            1,
            Arc::new(client),
            None,
            || panic!("Downloads"),
            Arc::new(|| {}),
        );
        let worker = rx.recv_timeout(Duration::from_secs(5)).unwrap();
        assert_ne!(worker, std::thread::current().id());
    }

    #[test]
    fn the_check_command_runs_one_check_and_says_why_one_cannot_start() {
        let pc = host("192.0.2.7");
        let mut remote = RemoteAccess::default();
        let info = nightjar_core::http::ServerInfo::parse(
            "<root status_code=\"200\"><uniqueid>uid</uniqueid><PairStatus>1</PairStatus><state>SUNSHINE_SERVER_FREE</state></root>",
            47989,
        )
        .unwrap();
        let probe = FakeProbe::answering(Ok(RemoteCheck {
            outcome: nightjar_core::http::RemoteOutcome::Verified {
                server_info: Box::new(info),
                path: Ok(NetworkPath::Direct),
            },
            stats: Default::default(),
        }));
        remote.start(pc.id, probe.clone(), "uid".into(), Arc::new(|| {}));
        start_check(&mut remote, None, &pc, Arc::new(|| {}));
        assert!(remote.running() && remote.state_for(pc.id) == Some(&CheckState::Running));
        assert_eq!(probe.cancels.load(Ordering::SeqCst), 0);
        probe.release();
        until("remote check", || {
            remote.poll(Some(pc.id));
            matches!(remote.state_for(pc.id), Some(CheckState::Done(_)))
        });

        start_check(&mut remote, None, &pc, Arc::new(|| {}));
        let Some(CheckState::Done(r)) = remote.state_for(pc.id) else {
            panic!("{:?}", remote.state);
        };
        assert_eq!(
            r.error.as_deref(),
            Some("Nightjar has no client identity yet. Restart Nightjar and try again.")
        );

        let identity = Arc::new(ClientIdentity::generate().expect("an identity"));
        let mut broken = host("192.0.2.7");
        broken.record.server_certificate = Some("not a certificate".into());
        let Err(why) = client_for(&identity, &broken.record, &broken.record.address) else {
            panic!("the client was made");
        };
        start_check(&mut remote, Some(&identity), &broken, Arc::new(|| {}));
        let Some(CheckState::Done(r)) = remote.state_for(broken.id) else {
            panic!("{:?}", remote.state);
        };
        assert_eq!(r.error.as_deref(), Some(why.as_str()));
    }

    #[test]
    #[ignore = "needs a paired Rubylight host; see the doc comment"]
    fn live_host_answers_the_page() {
        let Some(dir) = nightjar_desktop_media::sdl::test_input(
            "NIGHTJAR_LIVE_CONFIG",
            "the paired host's config directory",
        ) else {
            return;
        };
        let Some(address) =
            nightjar_desktop_media::sdl::test_input("NIGHTJAR_LIVE_ADDRESS", "the host's address")
        else {
            return;
        };
        let (dir, address) = (
            dir.to_string_lossy().into_owned(),
            address.to_string_lossy().into_owned(),
        );
        let saved = nightjar_core::hosts::IdentityStore::open(&dir)
            .identity()
            .expect("a readable store")
            .expect("a saved identity");
        let identity = Arc::new(
            ClientIdentity::from_pem(
                saved.unique_id,
                &saved.certificate_pem,
                &saved.private_key_pem,
            )
            .unwrap(),
        );
        let record: nightjar_desktop_config::config::HostRecord =
            nightjar_core::hosts::HostStore::open(&dir)
                .load_records(nightjar_desktop_config::config::keep_readable_settings_value)
                .into_iter()
                .find(|h: &nightjar_desktop_config::config::HostRecord| {
                    h.address == address && h.server_certificate.is_some()
                })
                .expect("a paired host at that address");
        let page = session_page::Page::open(
            move || HostClientPage::new(&identity, &record, &address),
            Arc::new(|| {}),
        );
        until("the first answers", || {
            let s = page.state();
            s.session.is_some()
                && (s.radeon.panel.is_some() || s.radeon.hidden || s.radeon.load_failure.is_some())
        });
        let state = page.state();
        println!("{state:#?}");
        println!(
            "actions: {:?}",
            state.actions(
                Hints {
                    launch: true,
                    ..Hints::default()
                },
                &Ok(None),
            )
        );
    }
}
