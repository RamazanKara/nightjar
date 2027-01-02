//! The steps behind the launcher's Update now: what kind of copy this is, which release asset
//! updates it, the checked download and the hand-over.
//!
//! A copy the Windows setup installed runs the new setup silently and exits; the setup replaces
//! the files in the same folder and starts Nightjar again (/RELAUNCH in nightjar.iss). A copy run
//! as an AppImage has its file replaced atomically and starts the new one. A Mac's app bundle that
//! this user can replace is swapped for the one in the release's disk image, and the new one is
//! opened (mac_app.rs). Every other copy has no Update now: a Windows copy the setup didn't install
//! and a Mac copy that cannot be replaced keep the link to the release page, and so do a deb and an
//! rpm, which no repository updates. A Scoop, Flatpak or AUR copy, or an archive on Linux, doesn't
//! check at all, as its package manager or its user updates it (package.rs).
//! A Linux copy whose program path cannot be read keeps the link too, unless it is a Flatpak
//! (`unknown_copy`).
//! Either way the next Nightjar can start while this one is still leaving, so what it reads is saved
//! before the hand-over (save_for_next_run in app.rs).
//!
//! The asset's size and SHA-256 come from GitHub's release answer. Nothing runs without both
//! matching, and only https addresses at GitHub's own hosts are ever connected to, redirects included.

use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
use std::sync::{Arc, OnceLock};
use std::time::{Duration, Instant};

use nightjar_core::update::net::OpenError;
use nightjar_core::update::{UpdateError, download_verified_file};
use nightjar_policy::update::DesktopAssetError;

use crate::update_net::{Response, Transport, Url};
pub use nightjar_core::update::net::{api_host, download_host};
pub use nightjar_policy::update::DesktopAsset as Asset;

pub(crate) mod mac_app;
pub(crate) mod package;

const PART_PREFIX: &str = ".nightjar-update-";
/// A leftover younger than this may belong to another running Nightjar.
const STALE_AFTER: Duration = Duration::from_secs(3600);
/// Exists while any Nightjar streams. The setup's AppMutex names it too (nightjar.iss): Setup stops
/// before it deletes anything, instead of closing that stream with Restart Manager.
pub const STREAM_MUTEX: &str = "Local\\NightjarStream";
/// Exists while the setup runs (SetupMutex in nightjar.iss).
const SETUP_MUTEX: &str = "Local\\NightjarSetup";
/// What the setup starts Nightjar with when it ends, so that isn't taken for a launch during the install.
const AFTER_SETUP: &str = "--after-setup";
/// How long a restarted AppImage gets to fail at once. After this it runs, and Nightjar can go.
const START_WATCH: Duration = Duration::from_secs(1);
/// How long a started setup can take to hold SETUP_MUTEX. Until it does it may yet fail: a freshly
/// copied program is scanned first, which took 0.7 s here on an idle machine and over a second
/// under load.
const SETUP_STARTING: Duration = Duration::from_secs(10);
/// The entry the setup writes for its AppId (nightjar.iss): per user, so under HKCU.
#[cfg(windows)]
const UNINSTALL_KEY: &str = "Software\\Microsoft\\Windows\\CurrentVersion\\Uninstall\\{6A3C8F12-5E7B-4D2A-9C41-7B0E8D3F2A65}_is1";

/// Why an update didn't happen. update_check.rs says each of these in the UI.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Failure {
    NoInstaller,
    NoDigest,
    /// The address, or the one a redirect pointed to, isn't one of GitHub's.
    Address(String),
    Digest,
    Size,
    Network(String),
    /// The setup didn't start or ended at once, or the replacement didn't happen.
    Apply(String),
    /// The AppImage or the Mac's bundle is replaced, but the new one didn't start.
    Restart(String),
    /// Nightjar came back on its old version: the last run's setup failed.
    NotInstalled,
    /// Another Nightjar process is streaming; the setup would close it.
    StreamElsewhere,
    Cancelled,
}

impl Failure {
    /// Trying the same release again can't help.
    pub fn is_final(&self) -> bool {
        matches!(
            self,
            Self::NoInstaller | Self::NoDigest | Self::Address(_) | Self::Restart(_)
        )
    }
}

/// The kind of copy that is running.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum CopyKind {
    /// The setup installed this folder.
    Installed,
    /// Windows, anywhere else: an unpacked zip or a build. A deb or rpm, and a copy whose program
    /// path cannot be read (`unknown_copy`): the release page's link, nothing replaced in place.
    Portable,
    /// An iPhone or iPad ("ios") or an Apple TV ("tvos"): it says that a release has a package for
    /// it, which only a sideloading tool can install. A Mac copy that cannot be replaced ("macos"):
    /// the same, for the disk image.
    Sideloaded(&'static str),
    AppImage(PathBuf),
    /// A Mac's app bundle that this user can replace (mac_app.rs).
    MacApp(PathBuf),
    /// Scoop, Flatpak, the AUR, an unpacked archive on Linux or a build.
    Managed,
}

impl CopyKind {
    /// Whether this copy looks for updates at all.
    pub fn checks(&self) -> bool {
        !matches!(self, Self::Managed)
    }

    /// Whether a release counts only once this copy's package is in it: Apple's follow the others by
    /// some hours.
    pub fn waits_for_package(&self) -> bool {
        matches!(self, Self::MacApp(_) | Self::Sideloaded(_))
    }

    /// The release asset that updates this copy, for a version.
    #[cfg(test)]
    pub fn asset_name(&self, version: &str) -> Option<String> {
        self.asset_names(version).into_iter().next()
    }

    /// The release assets that update this copy, best first: an install takes the setup of the
    /// PC's own architecture, and this build's when a release has none for the PC.
    pub fn asset_names(&self, version: &str) -> Vec<String> {
        match self {
            Self::Installed => windows_setup_assets(version, windows_machine(), BUILD_ARCH),
            Self::AppImage(_) => vec![appimage_asset(version, std::env::consts::ARCH)],
            Self::MacApp(_) | Self::Sideloaded("macos") => vec![mac_app::asset(version)],
            Self::Sideloaded(os) => vec![format!("nightjar-{os}-{version}-arm64.ipa")],
            Self::Portable | Self::Managed => Vec::new(),
        }
    }
}

/// This build's architecture in the Windows package names.
const BUILD_ARCH: &str = if cfg!(target_arch = "aarch64") {
    "arm64"
} else {
    "x86_64"
};

/// The setups an install on a `machine` PC running a `build` build takes, best first.
fn windows_setup_assets(version: &str, machine: &str, build: &str) -> Vec<String> {
    let mut names = vec![windows_setup_asset(version, machine)];
    if build != machine {
        names.push(windows_setup_asset(version, build));
    }
    names
}

/// The AppImage of one architecture (the names of `std::env::consts::ARCH`): an update stays on it.
fn appimage_asset(version: &str, arch: &str) -> String {
    format!("nightjar-desktop-{version}-{arch}.AppImage")
}

/// The Windows setup of one architecture, `x86_64` or `arm64`.
fn windows_setup_asset(version: &str, arch: &str) -> String {
    format!("nightjar-desktop-{version}-windows-{arch}-setup.exe")
}

/// The architecture of the PC's own Windows rather than of this program: the x86_64 build that
/// an ARM64 PC runs under emulation updates to the ARM64 setup, which installs into the same
/// folder (same AppId; the setup removes the DLLs it does not ship) and runs natively from then on.
fn windows_machine() -> &'static str {
    #[cfg(windows)]
    if native_machine()
        == Some(windows::Win32::System::SystemInformation::IMAGE_FILE_MACHINE_ARM64.0)
    {
        return "arm64";
    }
    BUILD_ARCH
}

/// IsWow64Process2's native machine (IMAGE_FILE_MACHINE_*). It is looked up at run time: Windows 10
/// before 1709 lacks it, and a static import would stop the exe from starting there. An x86_64
/// process under emulation is not WOW64, and only this call names the ARM64 machine underneath;
/// GetNativeSystemInfo says AMD64 to it.
#[cfg(windows)]
fn native_machine() -> Option<u16> {
    use windows::Win32::Foundation::HANDLE;
    use windows::Win32::System::LibraryLoader::{GetModuleHandleW, GetProcAddress};
    use windows::Win32::System::Threading::GetCurrentProcess;
    use windows::core::{BOOL, s, w};

    type IsWow64Process2 = unsafe extern "system" fn(HANDLE, *mut u16, *mut u16) -> BOOL;
    // SAFETY: kernel32 is loaded in every process; the pointer is IsWow64Process2, whose signature
    // the type above spells out (USHORT for IMAGE_FILE_MACHINE), and both out-pointers are valid.
    unsafe {
        let kernel = GetModuleHandleW(w!("kernel32.dll")).ok()?;
        let function = std::mem::transmute::<unsafe extern "system" fn() -> isize, IsWow64Process2>(
            GetProcAddress(kernel, s!("IsWow64Process2"))?,
        );
        let (mut process, mut native) = (0u16, 0u16);
        function(GetCurrentProcess(), &mut process, &mut native)
            .as_bool()
            .then_some(native)
    }
}

/// This process's kind of copy, decided once.
pub fn current() -> &'static CopyKind {
    static COPY: OnceLock<CopyKind> = OnceLock::new();
    COPY.get_or_init(|| {
        let copy = match std::env::current_exe() {
            Ok(exe) => detect(&exe),
            Err(e) => {
                let flatpak = cfg!(target_os = "linux") && (std::env::var_os("FLATPAK_ID").is_some() || Path::new("/.flatpak-info").exists());
                let copy = unknown_copy(flatpak);
                eprintln!("nightjar: update: no path to this program ({e}), so nothing is replaced in place: {copy:?}");
                copy
            }
        };
        eprintln!("nightjar: update: this copy is {copy:?}");
        copy
    })
}

/// The kind of a copy whose program path cannot be read. Nothing then ties a runtime's `$APPIMAGE`
/// to this program, so no copy is replaced in place; but hiding Check for updates (`Managed`)
/// would leave an AppImage, an archive or a build without any word of a new release. Such a copy
/// keeps the check and the release page's link (`Portable`), as a portable Windows copy does. A
/// Flatpak (`flatpak`: `FLATPAK_ID` or `/.flatpak-info`) stays out of it: Flathub updates it.
pub fn unknown_copy(flatpak: bool) -> CopyKind {
    if flatpak {
        CopyKind::Managed
    } else {
        CopyKind::Portable
    }
}

fn detect(exe: &Path) -> CopyKind {
    let env = |name| std::env::var_os(name).map(PathBuf::from);
    let copy = detect_for_os(
        std::env::consts::OS,
        exe,
        install_location().as_deref(),
        env("APPIMAGE").as_deref(),
        env("APPDIR").as_deref(),
    );
    if cfg!(target_os = "linux")
        && copy == CopyKind::Managed
        && package::downloaded_package(exe, &package::exists)
    {
        return CopyKind::Portable;
    }
    copy
}

/// The package manager this copy came from, for About.
pub fn installed_by() -> Option<package::Package> {
    let exe = std::env::current_exe().ok()?;
    let recorded = user_registry_string("Software\\Nightjar", "InstalledBy");
    package::package(
        std::env::consts::OS,
        current(),
        &exe,
        recorded.as_deref(),
        &package::exists,
    )
}

/// For a Linux `.deb` or `.rpm` install from the release page, the command that installs `version`.
pub fn downloaded_package_command(version: &str) -> Option<String> {
    if !cfg!(target_os = "linux") {
        return None;
    }
    static KIND: std::sync::OnceLock<Option<package::DownloadedPackage>> =
        std::sync::OnceLock::new();
    let kind = (*KIND.get_or_init(|| {
        let exe = std::env::current_exe().ok()?;
        package::downloaded_package_kind(&exe, &package::exists)
    }))?;
    Some(package::downloaded_package_command(
        kind,
        version,
        std::env::consts::ARCH,
    ))
}

/// Resolves the update copy kind for an explicit target OS string (`"windows"`, `"macos"`,
/// `"linux"`). A Mac copy is a [`CopyKind::MacApp`] where this user can replace its bundle and
/// [`CopyKind::Sideloaded`] everywhere else, so it always checks and at least links to the release
/// page rather than falling into Linux's `CopyKind::Managed`.
pub fn detect_for_os(
    os: &str,
    exe: &Path,
    install_location: Option<&Path>,
    appimage: Option<&Path>,
    appdir: Option<&Path>,
) -> CopyKind {
    match os {
        "windows" => windows_copy(exe, install_location),
        "macos" => mac_app::copy(exe, mac_app::replaceable),
        // Sideloaded: the system replaces no app that a store did not install, and only AltStore
        // looks for updates itself.
        "ios" => CopyKind::Sideloaded("ios"),
        "tvos" => CopyKind::Sideloaded("tvos"),
        _ => appimage_copy(appimage, appdir, exe),
    }
}

/// Installed only when the folder of this program is the one the setup's uninstall entry names,
/// the test the setup makes itself for an upgrade (IsUpgradeOfThisFolder). A zip unpacked or a
/// build run on a PC that also has Nightjar installed stays portable.
pub fn windows_copy(exe: &Path, install_location: Option<&Path>) -> CopyKind {
    let folder = |path: &Path| {
        path.canonicalize()
            .ok()
            .map(|p| p.to_string_lossy().to_lowercase())
    };
    let here = exe.parent().and_then(folder);
    match (here, install_location.and_then(folder)) {
        (Some(here), Some(installed)) if here == installed => CopyKind::Installed,
        _ if package::scoop(exe) => CopyKind::Managed,
        _ => CopyKind::Portable,
    }
}

/// An AppImage only when its runtime's $APPIMAGE names a file and this program runs from inside
/// its $APPDIR: the variable alone can leak into a child process that is something else.
pub fn appimage_copy(appimage: Option<&Path>, appdir: Option<&Path>, exe: &Path) -> CopyKind {
    let (Some(appimage), Some(appdir)) = (appimage, appdir) else {
        return CopyKind::Managed;
    };
    let inside = appdir
        .canonicalize()
        .ok()
        .zip(exe.canonicalize().ok())
        .is_some_and(|(dir, exe)| exe.starts_with(dir));
    match appimage.canonicalize() {
        Ok(path) if inside && path.is_file() => CopyKind::AppImage(path),
        _ => CopyKind::Managed,
    }
}

#[cfg(windows)]
fn install_location() -> Option<PathBuf> {
    user_registry_string(UNINSTALL_KEY, "InstallLocation").map(PathBuf::from)
}

#[cfg(windows)]
fn user_registry_string(key: &str, value: &str) -> Option<String> {
    use windows::Win32::System::Registry::{HKEY_CURRENT_USER, RRF_RT_REG_SZ, RegGetValueW};
    use windows::core::HSTRING;

    let mut text = vec![0u16; 4 * 1024];
    let mut size = (text.len() * 2) as u32;
    // SAFETY: the buffer holds `size` bytes and the strings outlive the call.
    let status = unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            &HSTRING::from(key),
            &HSTRING::from(value),
            RRF_RT_REG_SZ,
            None,
            Some(text.as_mut_ptr().cast()),
            Some(&mut size),
        )
    };
    if status.is_err() {
        return None;
    }
    let end = (size as usize / 2).saturating_sub(1);
    Some(String::from_utf16_lossy(&text[..end]))
}

#[cfg(not(windows))]
fn install_location() -> Option<PathBuf> {
    None
}

#[cfg(not(windows))]
fn user_registry_string(_key: &str, _value: &str) -> Option<String> {
    None
}

pub(crate) fn map_asset_error(err: DesktopAssetError) -> Failure {
    match err {
        DesktopAssetError::NoInstaller => Failure::NoInstaller,
        DesktopAssetError::NoDigest => Failure::NoDigest,
        DesktopAssetError::Address(url) => Failure::Address(url),
        DesktopAssetError::Size => Failure::Size,
    }
}

/// A GET that follows redirects itself, judging each address before connecting to it.
pub fn open(
    net: &dyn Transport,
    address: &str,
    allow: fn(&Url) -> bool,
    api: bool,
) -> Result<Response, Failure> {
    nightjar_core::update::net::open(net, address, allow, api).map_err(|e| match e {
        OpenError::Address(host) => Failure::Address(host),
        OpenError::Network(msg) => Failure::Network(msg),
    })
}

/// What the launcher and the download thread share.
pub struct Progress {
    pub cancel: AtomicBool,
    pub received: AtomicU64,
    pub wake: crate::hosts::Waker,
}

/// Downloads to `part` and checks it. Afterwards `part` is the complete, verified file, or gone.
pub fn download(
    net: &dyn Transport,
    allow: fn(&Url) -> bool,
    asset: &Asset,
    part: &Path,
    progress: &Progress,
) -> Result<(), Failure> {
    let mut woke = Instant::now();
    download_verified_file(
        net,
        allow,
        &asset.url,
        Some(asset.size),
        &asset.digest,
        part,
        None,
        &|| progress.cancel.load(Ordering::Relaxed),
        &mut |done, _| {
            progress.received.store(done, Ordering::Relaxed);
            if woke.elapsed() > Duration::from_millis(100) {
                woke = Instant::now();
                (progress.wake)();
            }
        },
    )
    .map_err(|err| match err {
        UpdateError::Cancelled => Failure::Cancelled,
        UpdateError::SizeMismatch => Failure::Size,
        UpdateError::ChecksumMismatch => Failure::Digest,
        UpdateError::Address(host) => Failure::Address(host),
        UpdateError::Io(msg) => Failure::Apply(msg),
        UpdateError::Network(msg) | UpdateError::Malformed(msg) => Failure::Network(msg),
        UpdateError::RateLimited => Failure::Network("HTTP 429".into()),
        UpdateError::NoApk | UpdateError::NoChecksums | UpdateError::ChecksumEntryMissing => {
            Failure::NoDigest
        }
    })
}

/// How one copy gets updated; what a test replaces.
pub struct Steps {
    pub net: Arc<dyn Transport>,
    pub allow: fn(&Url) -> bool,
    /// Where the download goes while it runs.
    pub dir: PathBuf,
    /// Only Nightjar's updates live in `dir`, not, say, the user's folder beside an AppImage.
    pub own_dir: bool,
    /// A second folder that leftovers of ours can be in, which is never Nightjar's own: the one a
    /// Mac's bundle is in, where the swap leaves the old bundle.
    pub beside: Option<PathBuf>,
    /// Says on the next launch that this attempt didn't work.
    pub marker: Option<PathBuf>,
    /// Whether another Nightjar process is streaming.
    pub stream_elsewhere: fn() -> bool,
    /// Whether a setup is running already, another Nightjar's Update now.
    pub setup_running: fn() -> bool,
    /// What the verified download needs before the launcher takes it, when that would hold the
    /// launcher up: a Mac's copy out of the disk image. It runs on the download's thread.
    pub prepare: Option<Prepare>,
    /// Takes the verified download. Ok means Nightjar should exit now.
    pub apply: Apply,
}

/// Gets the download's cancel flag, which may be set while it runs. After a failure, a cancelled
/// one included, the file is gone, as after [`download`].
pub type Prepare = Arc<dyn Fn(&Path, &Asset, &AtomicBool) -> Result<(), Failure> + Send + Sync>;
pub type Apply = Box<dyn Fn(&Path, &Asset) -> Result<(), Failure> + Send>;

impl Steps {
    /// The real steps for a copy that can update itself.
    pub fn for_copy(copy: &CopyKind, net: Arc<dyn Transport>) -> Option<Self> {
        let marker = marker_path();
        let stream_elsewhere = || mutex_exists(STREAM_MUTEX);
        let setup_running = || mutex_exists(SETUP_MUTEX);
        match copy {
            CopyKind::Installed => Some(Self {
                net,
                allow: download_host,
                dir: own_update_dir()?,
                own_dir: true,
                beside: None,
                marker,
                stream_elsewhere,
                setup_running,
                prepare: None,
                apply: Box::new(run_setup),
            }),
            #[cfg(target_os = "macos")]
            CopyKind::MacApp(bundle) => {
                let (copied, swapped, beside) = (
                    bundle.clone(),
                    bundle.clone(),
                    bundle.parent()?.to_path_buf(),
                );
                let prepare: Prepare = Arc::new(move |part, asset, cancel| {
                    mac_app::prepare(part, asset, &copied, cancel)
                });
                let apply = move |part: &Path, _: &Asset| mac_app::install(part, &swapped);
                Some(Self {
                    net,
                    allow: download_host,
                    dir: own_update_dir()?,
                    own_dir: true,
                    beside: Some(beside),
                    marker,
                    stream_elsewhere,
                    setup_running,
                    prepare: Some(prepare),
                    apply: Box::new(apply),
                })
            }
            // Only a Mac finds one, and only a Mac can mount the disk image.
            #[cfg(not(target_os = "macos"))]
            CopyKind::MacApp(_) => None,
            CopyKind::AppImage(path) => {
                let target = path.clone();
                let apply = move |part: &Path, _: &Asset| {
                    replace_file(part, &target).map_err(Failure::Apply)?;
                    start_watched(&target, &restart_arguments(), START_WATCH, || false)
                        .map_err(Failure::Restart)
                };
                // The same folder as the AppImage: a rename across file systems isn't atomic.
                Some(Self {
                    net,
                    allow: download_host,
                    dir: path.parent()?.to_path_buf(),
                    own_dir: false,
                    beside: None,
                    marker,
                    stream_elsewhere,
                    setup_running,
                    prepare: None,
                    apply: Box::new(apply),
                })
            }
            CopyKind::Portable | CopyKind::Sideloaded(_) | CopyKind::Managed => None,
        }
    }

    /// A name for this download's unfinished file.
    pub fn part(&self) -> PathBuf {
        static NEXT: AtomicU32 = AtomicU32::new(0);
        self.dir.join(format!(
            "{PART_PREFIX}{}-{}.part",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ))
    }
}

/// The folder for this user's downloads, or none, which is said in the log.
fn own_update_dir() -> Option<PathBuf> {
    let local = directories::BaseDirs::new().map(|dirs| dirs.data_local_dir().to_path_buf());
    let dir = update_dir(
        std::env::var_os("NIGHTJAR_CONFIG_DIR").map(PathBuf::from),
        local,
    );
    if dir.is_none() {
        eprintln!("nightjar: update: no folder for the download");
    }
    dir
}

/// Where a setup waits to run and a Mac's disk image is opened: the user's own folder, as TEMP can
/// be a shared one where someone else could put a file in its place. Under NIGHTJAR_CONFIG_DIR
/// when that is set (tests, the harness).
fn update_dir(config_override: Option<PathBuf>, local_data: Option<PathBuf>) -> Option<PathBuf> {
    match config_override {
        Some(config) => Some(config.join("update")),
        None => local_data.map(|local| local.join("Nightjar").join("update")),
    }
}

/// A named mutex that exists as long as this does. Nobody owns it: what counts is that it exists, as
/// for Inno's AppMutex, and several Nightjars can stream at once.
pub struct Mark {
    #[cfg(windows)]
    handle: windows::Win32::Foundation::HANDLE,
}

impl Mark {
    #[cfg(windows)]
    pub fn new(name: &str) -> Result<Self, String> {
        // SAFETY: the name outlives the call; the handle is closed once, in Drop.
        unsafe {
            windows::Win32::System::Threading::CreateMutexW(
                None,
                false,
                &windows::core::HSTRING::from(name),
            )
        }
        .map(|handle| Self { handle })
        .map_err(|e| format!("{name}: {e}"))
    }

    /// Only Windows setups close running programs.
    #[cfg(not(windows))]
    pub fn new(_: &str) -> Result<Self, String> {
        Ok(Self {})
    }
}

#[cfg(windows)]
impl Drop for Mark {
    fn drop(&mut self) {
        // SAFETY: the handle CreateMutexW returned, closed once.
        unsafe {
            let _ = windows::Win32::Foundation::CloseHandle(self.handle);
        }
    }
}

/// Whether some process holds a [`Mark`] of this name.
#[cfg(windows)]
pub fn mutex_exists(name: &str) -> bool {
    use windows::Win32::Foundation::{CloseHandle, ERROR_FILE_NOT_FOUND};
    use windows::Win32::System::Threading::{OpenMutexW, SYNCHRONIZATION_SYNCHRONIZE};
    // SAFETY: the name outlives the call; the handle is closed at once.
    match unsafe {
        OpenMutexW(
            SYNCHRONIZATION_SYNCHRONIZE,
            false,
            &windows::core::HSTRING::from(name),
        )
    } {
        Ok(handle) => {
            unsafe {
                let _ = CloseHandle(handle);
            }
            true
        }
        // Any other answer (denied, for an elevated Nightjar) still means it exists.
        Err(e) => e.code() != ERROR_FILE_NOT_FOUND.to_hresult(),
    }
}

#[cfg(not(windows))]
pub fn mutex_exists(_: &str) -> bool {
    false
}

/// The setup's command line. /SILENT shows its progress and asks nothing; /NOCANCEL because stopping
/// half way would leave new and old files mixed. /RELAUNCH is ours: nightjar.iss starts Nightjar
/// again when it ends. No /DIR: an upgrade stays in the folder of the install it upgrades, and keeps
/// its tasks.
pub fn setup_arguments(log: &Path) -> Vec<String> {
    let mut arguments: Vec<String> = [
        "/SILENT",
        "/SUPPRESSMSGBOXES",
        "/NOCANCEL",
        "/NORESTART",
        "/SP-",
        "/RELAUNCH",
    ]
    .map(str::to_owned)
    .to_vec();
    arguments.push(format!("/LOG={}", log.display()));
    arguments
}

fn run_setup(part: &Path, asset: &Asset) -> Result<(), Failure> {
    if !nightjar_policy::update::is_safe_asset_name(&asset.name) {
        let _ = std::fs::remove_file(part);
        return Err(Failure::Apply("unsafe setup asset name".into()));
    }
    // Its asset name: Windows runs only what is called .exe.
    let setup = part.with_file_name(&asset.name);
    std::fs::rename(part, &setup).map_err(|e| {
        let _ = std::fs::remove_file(part);
        Failure::Apply(format!("{}: {e}", setup.display()))
    })?;
    start_watched(
        &setup,
        &setup_arguments(&setup.with_extension("log")),
        SETUP_STARTING,
        || mutex_exists(SETUP_MUTEX),
    )
    .map_err(|e| {
        let _ = std::fs::remove_file(&setup);
        Failure::Apply(e)
    })
}

/// Starts a program that outlives Nightjar, and stays for `watch`, or until it has `settled`, to see
/// it isn't gone at once with a failure: Nightjar must not exit for something that already ended.
fn start_watched(
    program: &Path,
    arguments: &[String],
    watch: Duration,
    settled: impl Fn() -> bool,
) -> Result<(), String> {
    let mut child = crate::amd_decode::for_child(&mut Command::new(program))
        .args(arguments)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|e| format!("{}: {e}", program.display()))?;
    let started = Instant::now();
    while started.elapsed() < watch {
        match child.try_wait() {
            Ok(Some(status)) if status.success() => return Ok(()),
            Ok(Some(status)) => return Err(format!("{}: {status}", program.display())),
            Ok(None) if settled() => return Ok(()),
            Ok(None) => std::thread::sleep(Duration::from_millis(50)),
            Err(e) => {
                // It did start; only the watching failed.
                eprintln!("nightjar: update: {}: {e}", program.display());
                return Ok(());
            }
        }
    }
    Ok(())
}

/// An update's restart says so, as the setup's does: it is no launch that starts a game.
fn restart_arguments() -> Vec<String> {
    vec![AFTER_SETUP.to_owned()]
}

/// Takes the setup's word out of the command line, and says whether it was there.
pub fn split_after_setup(mut args: Vec<std::ffi::OsString>) -> (Vec<std::ffi::OsString>, bool) {
    let before = args.len();
    args.retain(|arg| arg != AFTER_SETUP);
    let found = args.len() != before;
    (args, found)
}

/// A launch while this user's Update now is installing: it has to end before it reads the marker,
/// which is the setup's result, or holds on to the files the setup is replacing. The setup's own
/// start at its end isn't one.
pub fn install_running(after_setup: bool) -> bool {
    !after_setup
        && installing(
            marker_path().as_deref().and_then(marker_age),
            mutex_exists(SETUP_MUTEX),
        )
}

/// Windows' setup takes its mutex a moment after it starts: until then a young marker says the same.
fn installing(marker_age: Option<Duration>, setup_mutex: bool) -> bool {
    marker_age.is_some_and(|age| setup_mutex || (cfg!(windows) && age < SETUP_STARTING))
}

/// A marker with a clock that can't tell counts as an old one.
fn marker_age(marker: &Path) -> Option<Duration> {
    let written = std::fs::metadata(marker).ok()?.modified().ok();
    Some(
        written
            .and_then(|at| at.elapsed().ok())
            .unwrap_or(Duration::MAX),
    )
}

fn marker_path() -> Option<PathBuf> {
    crate::config::config_dir()
        .ok()
        .map(|dir| dir.join("update-pending.json"))
}

/// Puts the verified `part` in `target`'s place in one step, runnable as `target` was. A failure
/// leaves `target` as it was and removes `part`.
pub fn replace_file(part: &Path, target: &Path) -> Result<(), String> {
    let replaced = make_runnable_like(part, target).and_then(|()| std::fs::rename(part, target));
    if let Err(e) = replaced {
        let _ = std::fs::remove_file(part);
        return Err(format!("{}: {e}", target.display()));
    }
    // POSIX (Linux and macOS): fsync parent directory so the atomic rename is durable on disk.
    #[cfg(unix)]
    if let Some(dir) = target.parent() {
        // The rename reaches the disk; the new file itself already has (download).
        if let Err(e) = std::fs::File::open(dir).and_then(|dir| dir.sync_all()) {
            eprintln!("nightjar: update: {}: {e}", dir.display());
        }
    }
    Ok(())
}

// POSIX (Linux and macOS): preserve target executable mode bits on the replacement binary.
#[cfg(unix)]
fn make_runnable_like(part: &Path, target: &Path) -> std::io::Result<()> {
    use std::os::unix::fs::PermissionsExt;
    let mode = std::fs::metadata(target)?.permissions().mode() | 0o700;
    std::fs::set_permissions(part, std::fs::Permissions::from_mode(mode))
}

// Non-Unix platforms (Windows) have no POSIX mode bits; just verify the target exists.
#[cfg(not(unix))]
fn make_runnable_like(_: &Path, target: &Path) -> std::io::Result<()> {
    std::fs::metadata(target).map(drop)
}

/// Removes what an earlier attempt left in `dir`: an unfinished download, a setup and its log,
/// which are still in use while Nightjar comes back, or the folder with the bundle a Mac's update
/// replaced, which Nightjar was still running from. In a folder that isn't Nightjar's own
/// (`own_dir`) a setup with that name is the user's, and only what carries the downloads' name counts.
/// On a Mac the disk image of a Nightjar that ended while it was mounted is unmounted first,
/// however young: nothing else would before the Mac restarts.
pub fn remove_stale(dir: &Path, own_dir: bool) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let name = entry.file_name();
        let name = name.to_string_lossy();
        let ours = name.starts_with(PART_PREFIX)
            || (own_dir
                && name.starts_with("nightjar-desktop-")
                && (name.ends_with("-setup.exe") || name.ends_with("-setup.log")));
        if !ours {
            continue;
        }
        let folder = entry.file_type().is_ok_and(|kind| kind.is_dir());
        // Before its age is read: a mounted image answers with its own. Only our own update
        // folder ever holds `.mount` directories.
        #[cfg(target_os = "macos")]
        if own_dir && folder && !mac_app::unmounted(&entry.path()) {
            continue;
        }
        let old = entry
            .metadata()
            .and_then(|m| m.modified())
            .is_ok_and(|at| at.elapsed().is_ok_and(|age| age > STALE_AFTER));
        if !old {
            continue;
        }
        let removed = if folder {
            std::fs::remove_dir_all(entry.path())
        } else {
            std::fs::remove_file(entry.path())
        };
        if let Err(e) = removed {
            eprintln!("nightjar: update: leftover {name}: {e}");
        }
    }
}

#[derive(serde::Serialize, serde::Deserialize, Clone, Debug, PartialEq, Eq)]
pub struct Attempt {
    pub version: String,
    pub url: String,
}

/// Written before Nightjar exits for an update: the setup has no way to say that it failed.
pub fn write_attempt(path: &Path, attempt: &Attempt) -> std::io::Result<()> {
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    std::fs::write(
        path,
        serde_json::to_vec(attempt).map_err(std::io::Error::other)?,
    )
}

/// The attempt the last run left, once. A release page only from GitHub, as for the notice.
pub fn take_attempt(path: &Path) -> Option<Attempt> {
    let bytes = std::fs::read(path).ok()?;
    if let Err(e) = std::fs::remove_file(path) {
        eprintln!("nightjar: update: {}: {e}", path.display());
    }
    serde_json::from_slice::<Attempt>(&bytes)
        .ok()
        .filter(|a| a.url.starts_with("https://github.com/"))
}

#[cfg(test)]
mod tests;
