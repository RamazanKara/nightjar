//! Which package manager installed this copy, for About's line with the command that updates it.
//!
//! winget and Chocolatey run the Windows setup with /INSTALLEDBY, which it keeps (nightjar.iss), and
//! Homebrew's cask leaves Update now to the app, so those copies update either way. Scoop, Flatpak
//! and the AUR package own their files: such a copy never replaces itself. A .deb or .rpm comes from
//! the release page and no repository carries it, so it looks for releases and links to them.

use std::path::Path;

use super::CopyKind;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Package {
    pub name: &'static str,
    pub command: &'static str,
}
const WINGET: Package = Package {
    name: "winget",
    command: "winget upgrade --id RamazanKara.Nightjar --exact",
};
const CHOCOLATEY: Package = Package {
    name: "Chocolatey",
    command: "choco upgrade nightjar",
};
const SCOOP: Package = Package {
    name: "Scoop",
    command: "scoop update nightjar",
};
const HOMEBREW: Package = Package {
    name: "Homebrew",
    command: "brew upgrade --cask nightjar",
};
const FLATPAK: Package = Package {
    name: "Flatpak",
    command: "flatpak update io.github.ramazankara.nightjar",
};
const AUR: Package = Package {
    name: "AUR",
    command: "yay -S nightjar-desktop-bin",
};

/// The package this copy came from; `recorded` is what the Windows setup kept.
pub fn package(
    os: &str,
    copy: &CopyKind,
    exe: &Path,
    recorded: Option<&str>,
    exists: &dyn Fn(&str) -> bool,
) -> Option<Package> {
    match os {
        "windows" if *copy == CopyKind::Installed => [WINGET, CHOCOLATEY]
            .into_iter()
            .find(|package| recorded.is_some_and(|name| name.eq_ignore_ascii_case(package.name))),
        "windows" => scoop(exe).then_some(SCOOP),
        "macos" => (exe.starts_with("/Applications/Nightjar.app")
            && [
                "/opt/homebrew/Caskroom/nightjar",
                "/usr/local/Caskroom/nightjar",
            ]
            .into_iter()
            .any(exists))
        .then_some(HOMEBREW),
        "linux" if exists("/.flatpak-info") => Some(FLATPAK),
        "linux" if exe.starts_with(PACKAGED) && exists(PACMAN_ENTRY) => Some(AUR),
        _ => None,
    }
}

/// Whether Scoop unpacked this copy: it writes both files beside the program.
pub fn scoop(exe: &Path) -> bool {
    exe.parent().is_some_and(|folder| {
        folder.join("install.json").is_file() && folder.join("manifest.json").is_file()
    })
}

/// Where the .deb, the .rpm and the AUR package put the program.
const PACKAGED: &str = "/opt/nightjar";
/// Asks [`exists`] for the AUR package: pacman's folder for it ends in its version.
const PACMAN_ENTRY: &str = "/var/lib/pacman/local/nightjar-desktop-bin-*";

/// Which release-page package format installed `/opt/nightjar` (no repository carries it).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DownloadedPackage {
    Deb,
    Rpm,
    RpmZypper,
    RpmOstree,
}

/// Identifies a release-page `.deb` or `.rpm` install in `/opt/nightjar`.
pub fn downloaded_package_kind(
    exe: &Path,
    exists: &dyn Fn(&str) -> bool,
) -> Option<DownloadedPackage> {
    if !exe.starts_with(PACKAGED) || exists(PACMAN_ENTRY) {
        return None;
    }
    if exists("/var/lib/dpkg/info/nightjar.list") {
        return Some(DownloadedPackage::Deb);
    }
    if ["/usr/lib/sysimage/rpm", "/var/lib/rpm"]
        .into_iter()
        .any(exists)
    {
        if exists("/run/ostree-booted") {
            return Some(DownloadedPackage::RpmOstree);
        }
        if exists("/usr/bin/zypper") && !exists("/usr/bin/dnf") {
            return Some(DownloadedPackage::RpmZypper);
        }
        return Some(DownloadedPackage::Rpm);
    }
    None
}

/// Whether this is the release page's own .deb or .rpm, which no repository updates.
pub fn downloaded_package(exe: &Path, exists: &dyn Fn(&str) -> bool) -> bool {
    downloaded_package_kind(exe, exists).is_some()
}

/// The one-line command to install a downloaded release `.deb` or `.rpm` for `version` and `arch`.
pub fn downloaded_package_command(kind: DownloadedPackage, version: &str, arch: &str) -> String {
    match kind {
        DownloadedPackage::Deb => {
            format!("sudo apt install ./nightjar-desktop-{version}-linux-{arch}.deb")
        }
        DownloadedPackage::Rpm => {
            format!("sudo dnf install ./nightjar-desktop-{version}-linux-{arch}.rpm")
        }
        DownloadedPackage::RpmZypper => {
            format!("sudo zypper install ./nightjar-desktop-{version}-linux-{arch}.rpm")
        }
        DownloadedPackage::RpmOstree => {
            format!("rpm-ostree install ./nightjar-desktop-{version}-linux-{arch}.rpm")
        }
    }
}

/// Whether a path is there. One that ends in `*` asks for any name that starts so.
pub fn exists(path: &str) -> bool {
    let Some(start) = path.strip_suffix('*') else {
        return Path::new(path).exists();
    };
    let Some((folder, start)) = start.rsplit_once('/') else {
        return false;
    };
    std::fs::read_dir(folder).is_ok_and(|entries| {
        entries
            .flatten()
            .any(|entry| entry.file_name().to_string_lossy().starts_with(start))
    })
}

#[cfg(test)]
mod tests {
    use super::super::tests::folder;
    use super::*;

    fn on(paths: &'static [&'static str]) -> impl Fn(&str) -> bool {
        move |path| paths.contains(&path)
    }

    #[test]
    fn windows_names_the_manager_the_setup_kept() {
        let exe = Path::new("/apps/Nightjar/nightjar.exe");
        let name = |copy: &CopyKind, recorded| {
            package("windows", copy, exe, recorded, &on(&[])).map(|package| package.name)
        };
        assert_eq!(name(&CopyKind::Installed, Some("winget")), Some("winget"));
        assert_eq!(
            name(&CopyKind::Installed, Some("chocolatey")),
            Some("Chocolatey")
        );
        assert_eq!(name(&CopyKind::Installed, None), None);
        assert_eq!(name(&CopyKind::Installed, Some("other")), None);
        assert_eq!(
            name(&CopyKind::Portable, Some("winget")),
            None,
            "a zip on a PC that also has winget's Nightjar"
        );
    }

    #[test]
    fn a_scoop_copy_is_left_to_scoop() {
        let dir = folder("scoop");
        let exe = dir.join("nightjar.exe");
        std::fs::write(&exe, b"").unwrap();
        assert_eq!(super::super::windows_copy(&exe, None), CopyKind::Portable);
        for file in ["install.json", "manifest.json"] {
            std::fs::write(dir.join(file), b"{}").unwrap();
        }
        assert_eq!(super::super::windows_copy(&exe, None), CopyKind::Managed);
        assert_eq!(
            package("windows", &CopyKind::Managed, &exe, None, &on(&[])),
            Some(SCOOP)
        );
    }

    #[test]
    fn linux_tells_a_repository_from_a_downloaded_package() {
        let exe = Path::new("/opt/nightjar/nightjar");
        let of = |exists: &dyn Fn(&str) -> bool| {
            package("linux", &CopyKind::Managed, exe, None, exists).map(|package| package.name)
        };
        let flatpak = on(&["/.flatpak-info"]);
        assert_eq!(of(&flatpak), Some("Flatpak"));
        // Arch has no dpkg entry, but some install rpm there as a tool.
        let arch = on(&[PACMAN_ENTRY, "/var/lib/rpm"]);
        assert_eq!(of(&arch), Some("AUR"));
        assert!(!downloaded_package(exe, &arch));
        for database in ["/var/lib/dpkg/info/nightjar.list", "/usr/lib/sysimage/rpm"] {
            let here = move |path: &str| path == database;
            assert_eq!(of(&here), None);
            assert!(downloaded_package(exe, &here), "{database}");
            let home = Path::new("/home/me/nightjar/nightjar");
            assert!(!downloaded_package(home, &here), "an unpacked archive");
        }
        assert_eq!(
            downloaded_package_kind(exe, &on(&["/var/lib/dpkg/info/nightjar.list"])),
            Some(DownloadedPackage::Deb)
        );
        assert_eq!(
            downloaded_package_kind(exe, &on(&["/usr/lib/sysimage/rpm"])),
            Some(DownloadedPackage::Rpm)
        );
        assert_eq!(
            downloaded_package_kind(exe, &on(&["/usr/lib/sysimage/rpm", "/usr/bin/zypper"])),
            Some(DownloadedPackage::RpmZypper)
        );
        assert_eq!(
            downloaded_package_kind(exe, &on(&["/usr/lib/sysimage/rpm", "/run/ostree-booted"])),
            Some(DownloadedPackage::RpmOstree)
        );
        assert_eq!(
            downloaded_package_command(DownloadedPackage::Deb, "8.3.2", "x86_64"),
            "sudo apt install ./nightjar-desktop-8.3.2-linux-x86_64.deb"
        );
        assert_eq!(
            downloaded_package_command(DownloadedPackage::Rpm, "8.3.2", "aarch64"),
            "sudo dnf install ./nightjar-desktop-8.3.2-linux-aarch64.rpm"
        );
        assert_eq!(
            downloaded_package_command(DownloadedPackage::RpmZypper, "8.3.2", "x86_64"),
            "sudo zypper install ./nightjar-desktop-8.3.2-linux-x86_64.rpm"
        );
        assert_eq!(
            downloaded_package_command(DownloadedPackage::RpmOstree, "8.3.2", "x86_64"),
            "rpm-ostree install ./nightjar-desktop-8.3.2-linux-x86_64.rpm"
        );
    }

    #[test]
    fn a_mac_copy_is_homebrews_only_where_the_cask_put_it() {
        let brew = on(&["/opt/homebrew/Caskroom/nightjar"]);
        let of = |exe: &str| {
            let copy = CopyKind::MacApp("/Applications/Nightjar.app".into());
            package("macos", &copy, Path::new(exe), None, &brew)
        };
        let program = "Nightjar.app/Contents/MacOS/nightjar";
        assert_eq!(of(&format!("/Applications/{program}")), Some(HOMEBREW));
        assert_eq!(of(&format!("/Users/me/Downloads/{program}")), None);
    }

    #[test]
    fn a_star_finds_a_name_by_its_start() {
        let folder = folder("pacman");
        std::fs::create_dir(folder.join("nightjar-desktop-bin-8.0.1-1")).unwrap();
        let dir = folder.display();
        assert!(exists(&format!("{dir}/nightjar-desktop-bin-*")));
        assert!(!exists(&format!("{dir}/nightjar-git-*")));
        assert!(!exists("/no/such/folder/*"));
    }
}
