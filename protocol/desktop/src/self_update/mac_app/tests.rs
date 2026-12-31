//! Tests for a Mac bundle's update: which copies it takes and the swap with its undoing on every
//! platform, and on a Mac the real disk image, copy and check, without opening anything.

use std::path::{Path, PathBuf};

use super::*;
use crate::self_update::tests::folder;

/// A folder `name` in `dir` with a program where a bundle has it; the folder and the program.
fn bundle_in(dir: &Path, name: &str) -> (PathBuf, PathBuf) {
    let exe = dir
        .join(name)
        .join("Contents")
        .join("MacOS")
        .join("nightjar");
    std::fs::create_dir_all(exe.parent().unwrap()).unwrap();
    std::fs::write(&exe, b"").unwrap();
    (dir.join(name).canonicalize().unwrap(), exe)
}

#[test]
fn only_a_bundle_this_user_can_replace_is_a_mac_app() {
    let dir = folder("mac-copy");
    let (bundle, exe) = bundle_in(&dir, "Nightjar.app");
    assert_eq!(copy(&exe, |_| true), CopyKind::MacApp(bundle.clone()));
    let asked = std::cell::RefCell::new(Vec::new());
    let refused = copy(&exe, |path| {
        asked.borrow_mut().push(path.to_path_buf());
        false
    });
    assert_eq!(
        refused,
        CopyKind::Sideloaded("macos"),
        "on a mounted disk image, or in a folder of someone else's"
    );
    assert_eq!(
        asked.into_inner(),
        [bundle],
        "the question is about the bundle"
    );
    let (renamed, exe) = bundle_in(&dir, "Nightjar 2.app");
    assert_eq!(
        copy(&exe, |_| true),
        CopyKind::MacApp(renamed),
        "under the name its user gave it"
    );

    std::fs::write(dir.join("nightjar"), b"").unwrap();
    assert_eq!(
        copy(&dir.join("nightjar"), |_| true),
        CopyKind::Sideloaded("macos"),
        "a build"
    );
    let (_, exe) = bundle_in(&dir, "Nightjar.folder");
    assert_eq!(copy(&exe, |_| true), CopyKind::Sideloaded("macos"), "no bundle");
    let (bundle, _) = bundle_in(&dir, "Tool.app");
    std::fs::write(bundle.join("Contents").join("nightjar"), b"").unwrap();
    assert_eq!(
        copy(&bundle.join("Contents").join("nightjar"), |_| true),
        CopyKind::Sideloaded("macos"),
        "not the bundle's program"
    );
    let (_, exe) = bundle_in(
        &dir.join("AppTranslocation").join("0A1B").join("d"),
        "Nightjar.app",
    );
    assert_eq!(
        copy(&exe, |_| true),
        CopyKind::Sideloaded("macos"),
        "macOS runs it from somewhere else"
    );
    assert_eq!(
        copy(Path::new("Nightjar.app/Contents/MacOS/nightjar"), |_| true),
        CopyKind::Sideloaded("macos"),
        "a relative bundle path is never replaced"
    );
    assert!(
        CopyKind::Sideloaded("macos").checks(),
        "and each of them still has the link"
    );
}

#[test]
fn hdiutil_paths_and_process_names_are_hardened() {
    assert_eq!(asset_version("nightjar-desktop--macos-universal.dmg"), None);
    assert_eq!(
        hdiutil_path(Path::new("/tmp/-evil.dmg")),
        PathBuf::from("/tmp/-evil.dmg")
    );
    assert_eq!(
        hdiutil_path(Path::new("-evil.dmg")),
        PathBuf::from("./-evil.dmg")
    );
    assert_eq!(
        hdiutil_path(Path::new("./already.dmg")),
        PathBuf::from("./already.dmg")
    );

    assert!(is_nightjar_path(
        b"/Applications/Nightjar.app/Contents/MacOS/nightjar"
    ));
    assert!(!is_nightjar_path(
        b"/Applications/Nightjar.app/Contents/MacOS/nightjar-helper"
    ));
    assert!(!is_nightjar_path(b"/bin/sleep"));
    assert!(!is_nightjar_path(b"nightjar"));
}

#[test]
fn the_update_is_the_disk_image_the_release_publishes() {
    assert_eq!(asset("7.4.2"), "nightjar-desktop-7.4.2-macos-universal.dmg");
    assert_eq!(
        CopyKind::MacApp("x".into()).asset_name("7.4.2").unwrap(),
        asset("7.4.2")
    );
    assert_eq!(asset_version(&asset("7.4.2")), Some("7.4.2"));
    assert_eq!(
        asset_version("nightjar-desktop-7.4.2-windows-x86_64-setup.exe"),
        None
    );
    let release = include_str!("../../../../../.github/workflows/release-apple.yml");
    assert!(
        release.contains(&format!("\"../dist/{}\"", asset("$VERSION"))),
        "the name the release gives it"
    );
    let package = include_str!("../../../package-macos.py");
    assert!(
        package.contains(&format!("\"CFBundleIdentifier\": \"{BUNDLE_ID}\"")),
        "the bundle the check expects"
    );
    assert!(
        package.contains("\"CFBundleShortVersionString\": version"),
        "and its version is the release's"
    );
    let image = include_str!("../../../package-macos-universal.py");
    assert!(
        image.contains(&format!("/ \"{IMAGE_APP}\"")),
        "the bundle in the disk image"
    );
    // A Homebrew install updates itself too, so its cask has to say so.
    let cask = include_str!("../../../../../packaging/homebrew/Casks/nightjar.rb.in");
    assert!(
        cask.lines().any(|line| line == "  auto_updates true")
            && cask.contains(&asset("#{version}"))
    );
}

/// A stand-in for a bundle: a folder that says which one it is.
fn marked(folder: &Path, mark: &str) {
    std::fs::create_dir_all(folder.join("Contents")).unwrap();
    std::fs::write(folder.join("Contents").join("mark"), mark).unwrap();
}

fn mark_of(folder: &Path) -> String {
    std::fs::read_to_string(folder.join("Contents").join("mark")).unwrap()
}

#[test]
fn the_swap_puts_the_new_bundle_in_place_and_keeps_the_old_one() {
    let dir = folder("mac-swap");
    let (bundle, new, old) = (
        dir.join("Nightjar.app"),
        dir.join("work").join("new"),
        dir.join("work").join("old"),
    );
    marked(&bundle, "old");
    marked(&new, "new");
    swap(&new, &bundle, &old).unwrap();
    assert_eq!(
        (mark_of(&bundle), mark_of(&old)),
        ("new".to_owned(), "old".to_owned())
    );
    assert!(!new.exists());
}

#[test]
fn a_swap_that_fails_leaves_the_bundle_as_it_was() {
    let dir = folder("mac-swap-undone");
    let (bundle, new, old) = (
        dir.join("Nightjar.app"),
        dir.join("work").join("new"),
        dir.join("work").join("old"),
    );
    marked(&bundle, "old");
    std::fs::create_dir_all(dir.join("work")).unwrap();
    let failure = swap(&new, &bundle, &old).unwrap_err();
    assert!(failure.contains("Nightjar.app"), "{failure}");
    assert_eq!(mark_of(&bundle), "old", "moved aside and back");
    assert!(!old.exists() && !new.exists());
    // A non-directory `new` (regular file) is rejected before touching `bundle`.
    let file_new = dir.join("work").join("new-file");
    std::fs::write(&file_new, b"not a dir").unwrap();
    assert!(swap(&file_new, &bundle, &old).is_err());
    assert_eq!(mark_of(&bundle), "old");
    assert!(!old.exists());
    // Without a bundle to move aside the new one stays where it is, too.
    marked(&new, "new");
    assert!(swap(&new, &dir.join("Gone.app"), &old).is_err());
    assert!(new.exists() && !old.exists() && !dir.join("Gone.app").exists());
}

/// The system's own tools on real bundles and a real disk image. Nothing is opened: `install`'s
/// last step is tried by hand.
#[cfg(target_os = "macos")]
mod on_a_mac {
    use super::*;

    fn run(command: &mut Command) {
        let output = command.output().unwrap();
        assert!(
            output.status.success(),
            "{command:?}: {}",
            String::from_utf8_lossy(&output.stderr)
        );
    }

    /// An ad-hoc signed bundle `name` in `dir`, as package-macos.py seals Nightjar's.
    fn signed_bundle(dir: &Path, name: &str, id: &str, version: &str) -> PathBuf {
        let bundle = dir.join(name);
        std::fs::create_dir_all(bundle.join("Contents/MacOS")).unwrap();
        std::fs::copy("/usr/bin/true", bundle.join("Contents/MacOS/nightjar")).unwrap();
        let info = format!(
            r#"<?xml version="1.0" encoding="UTF-8"?>
<plist version="1.0"><dict>
<key>CFBundleExecutable</key><string>nightjar</string>
<key>CFBundleIdentifier</key><string>{id}</string>
<key>CFBundlePackageType</key><string>APPL</string>
<key>CFBundleShortVersionString</key><string>{version}</string>
</dict></plist>
"#
        );
        std::fs::write(bundle.join("Contents/Info.plist"), info).unwrap();
        run(Command::new("/usr/bin/codesign")
            .args(["--force", "--sign", "-"])
            .arg(&bundle));
        bundle
    }

    /// A compressed disk image of `source`, as package-macos-universal.py makes the release's.
    /// hdiutil mounts a scratch image to fill it, which takes five seconds here and once never
    /// ended: it gets three tries of thirty seconds.
    fn image_of(source: &Path, image: &Path) {
        let made = (0..3).any(|_| {
            let made = finish(
                Command::new("/usr/bin/hdiutil")
                    .args([
                        "create",
                        "-ov",
                        "-volname",
                        "Nightjar",
                        "-format",
                        "UDZO",
                        "-srcfolder",
                    ])
                    .arg(source)
                    .arg(image)
                    .stdout(Stdio::null()),
                Duration::from_secs(30),
                None,
            );
            made.map_err(|e| eprintln!("{e}")).is_ok()
        });
        assert!(made, "no disk image of {}", source.display());
    }

    fn version_of(bundle: &Path) -> String {
        finish(
            Command::new("/usr/bin/plutil")
                .args([
                    "-extract",
                    "CFBundleShortVersionString",
                    "raw",
                    "-o",
                    "-",
                    "--",
                ])
                .arg(bundle.join("Contents/Info.plist"))
                .stdout(Stdio::piped()),
            TOOL_PATIENCE,
            None,
        )
        .unwrap()
    }

    fn asset_of(version: &str) -> Asset {
        Asset {
            name: asset(version),
            url: String::new(),
            digest: String::new(),
            size: 0,
        }
    }

    static GOING_ON: AtomicBool = AtomicBool::new(false);

    #[test]
    fn this_users_own_bundle_in_a_folder_that_takes_entries_can_be_replaced() {
        use std::os::unix::fs::PermissionsExt;
        let dir = folder("mac-replaceable");
        let (bundle, exe) = bundle_in(&dir, "Nightjar.app");
        assert!(replaceable(&bundle));
        assert_eq!(
            crate::self_update::detect_for_os("macos", &exe, None, None, None),
            CopyKind::MacApp(bundle.clone())
        );
        assert!(!replaceable(&dir.join("Gone.app")));
        assert!(!replaceable(&exe), "a bundle is a folder");
        assert!(
            !replaceable(Path::new("Nightjar.app")),
            "a relative bundle path is refused"
        );
        // As on a mounted disk image, or in /Applications for a user who is no administrator.
        let folder = bundle.parent().unwrap();
        std::fs::set_permissions(folder, std::fs::Permissions::from_mode(0o555)).unwrap();
        let (refused, copy) = (
            !replaceable(&bundle),
            crate::self_update::detect_for_os("macos", &exe, None, None, None),
        );
        std::fs::set_permissions(folder, std::fs::Permissions::from_mode(0o755)).unwrap();
        assert!(refused);
        assert_eq!(copy, CopyKind::Sideloaded("macos"), "the link");
    }

    #[test]
    fn the_check_takes_only_nightjar_of_the_release_and_whole() {
        let dir = folder("mac-check");
        let good = signed_bundle(&dir, "good", BUNDLE_ID, "7.4.2");
        assert_eq!(
            check(&good, "7.4.2", None),
            Ok(()),
            "a folder without .app is checked as the bundle it is"
        );
        let other = check(&good, "7.4.3", None).unwrap_err();
        assert!(
            other.contains("7.4.2") && other.contains("not Nightjar 7.4.3"),
            "{other}"
        );
        assert!(
            check(
                &signed_bundle(&dir, "other", "com.example.other", "7.4.2"),
                "7.4.2",
                None
            )
            .is_err(),
            "another app"
        );
        std::fs::write(good.join("Contents/MacOS/nightjar"), b"changed").unwrap();
        let broken = check(&good, "7.4.2", None).unwrap_err();
        assert!(broken.starts_with("codesign: "), "{broken}");
        assert!(
            check(&dir.join("gone"), "7.4.2", None)
                .unwrap_err()
                .starts_with("plutil: ")
        );
    }

    #[test]
    fn an_update_swaps_in_the_bundle_of_the_disk_image_and_a_later_launch_clears_up() {
        use crate::self_update::tests::left_in;
        let dir = folder("mac-update");
        let (apps, update, source) = (
            dir.join("Applications"),
            dir.join("update"),
            dir.join("source"),
        );
        for folder in [&apps, &update, &source] {
            std::fs::create_dir_all(folder).unwrap();
        }
        // Under the name its user gave it, which it keeps.
        let installed = signed_bundle(&apps, "Nightjar 7.app", BUNDLE_ID, "7.0.0");
        signed_bundle(&source, IMAGE_APP, BUNDLE_ID, "7.4.2");
        std::os::unix::fs::symlink("/Applications", source.join("Applications")).unwrap();
        let image = dir.join("image.dmg");
        image_of(&source, &image);
        let part = update.join(".nightjar-update-1-0.part");
        let work = apps.join(".nightjar-update-1-0");

        // The release's version is not the bundle's: nothing changes, and nothing is left.
        std::fs::copy(&image, &part).unwrap();
        let Err(Failure::Apply(refused)) =
            prepare(&part, &asset_of("7.4.3"), &installed, &GOING_ON)
        else {
            panic!("another version")
        };
        assert!(refused.contains("not Nightjar 7.4.3"), "{refused}");
        assert_eq!(version_of(&installed), "7.0.0");
        assert_eq!(left_in(&apps), ["Nightjar 7.app"]);
        assert!(
            left_in(&update).is_empty(),
            "the image is unmounted and gone"
        );

        // Cancelled while the copy was made: the same.
        std::fs::copy(&image, &part).unwrap();
        assert_eq!(
            prepare(
                &part,
                &asset_of("7.4.2"),
                &installed,
                &AtomicBool::new(true)
            ),
            Err(Failure::Cancelled)
        );
        assert_eq!(
            (left_in(&apps), left_in(&update)),
            (vec!["Nightjar 7.app".to_owned()], vec![])
        );

        std::fs::copy(&image, &part).unwrap();
        assert_eq!(
            prepare(&part, &asset_of("7.4.2"), &installed, &GOING_ON),
            Ok(())
        );
        assert_eq!(version_of(&installed), "7.0.0", "the copy waits beside it");
        assert_eq!(
            check(&work.join("new"), "7.4.2", None),
            Ok(()),
            "whole, with its seal"
        );
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(
                std::fs::symlink_metadata(&work)
                    .unwrap()
                    .permissions()
                    .mode()
                    & 0o777,
                0o700
            );
        }
        assert_eq!(
            left_in(&update),
            [".nightjar-update-1-0.part"],
            "the image is unmounted"
        );

        // What `install` does before it opens the new one.
        swap(&work.join("new"), &installed, &work.join("old")).unwrap();
        discard(&part, &installed);
        assert_eq!(version_of(&installed), "7.4.2");
        assert_eq!(check(&installed, "7.4.2", None), Ok(()));
        assert_eq!(
            version_of(&work.join("old")),
            "7.0.0",
            "the one Nightjar is still running from stays"
        );
        assert!(left_in(&update).is_empty());

        // The launch that follows at once leaves that folder alone; one an hour later removes it.
        crate::self_update::remove_stale(&apps, false);
        assert!(work.join("old").exists());
        std::fs::File::open(&work)
            .unwrap()
            .set_modified(std::time::SystemTime::now() - Duration::from_secs(7200))
            .unwrap();
        crate::self_update::remove_stale(&apps, false);
        assert_eq!(left_in(&apps), ["Nightjar 7.app"]);
    }

    /// Nightjar was quit, or crashed, in the seconds its update had the image mounted.
    #[test]
    fn an_image_that_a_nightjar_that_is_gone_left_mounted_is_unmounted() {
        use crate::self_update::tests::left_in;
        use std::os::unix::fs::MetadataExt;
        let dir = folder("mac-orphan");
        let (image, update) = (dir.join("image.dmg"), dir.join("update"));
        image_of(
            &signed_bundle(&dir.join("made"), IMAGE_APP, BUNDLE_ID, "9.9.9"),
            &image,
        );
        std::fs::create_dir(&update).unwrap();
        let mounted = |at: &Path| {
            std::fs::metadata(at).unwrap().dev() != std::fs::metadata(&update).unwrap().dev()
        };
        let mount = |at: &Path| {
            std::fs::create_dir(at).unwrap();
            run(Command::new("/usr/bin/hdiutil")
                .args([
                    "attach",
                    "-nobrowse",
                    "-readonly",
                    "-noautoopen",
                    "-mountpoint",
                ])
                .arg(at)
                .arg(&image));
            assert!(mounted(at) && at.join(IMAGE_APP).is_dir());
        };

        // This process is one that is still running: its image is in use.
        let mine = update.join(format!(".nightjar-update-{}-0.mount", std::process::id()));
        mount(&mine);
        assert!(!unmounted(&mine));
        crate::self_update::remove_stale(&update, true);
        assert!(
            mounted(&mine) && mine.join(IMAGE_APP).is_dir(),
            "the image of a Nightjar that is running stays"
        );
        run(Command::new("/usr/bin/hdiutil").arg("detach").arg(&mine));
        assert!(unmounted(&mine), "nothing is mounted there any more");

        // No process has this number, as none had after the Nightjar that made the folder ended.
        let gone = update.join(format!(".nightjar-update-{}-0.mount", i32::MAX));
        mount(&gone);
        crate::self_update::remove_stale(&update, true);
        assert!(
            gone.is_dir() && !mounted(&gone) && std::fs::read_dir(&gone).unwrap().next().is_none(),
            "unmounted at once; the folder itself is young"
        );
        assert_eq!(
            (maker(&gone), maker(&update.join(".nightjar-update-12-3"))),
            (Some(i32::MAX), Some(12))
        );
        assert_eq!(
            (
                maker(&update.join(".nightjar-update-none.mount")),
                maker(&update.join(".nightjar-update-0-1.mount")),
                maker(&dir)
            ),
            (None, None, None),
            "a name no download gave"
        );
        // Missing path fails closed (`unmounted` returns false); non-`.mount` mountpoint is not detached.
        assert!(!unmounted(&update.join("does-not-exist.mount")));
        let non_mount = update.join(format!(".nightjar-update-{}-0", i32::MAX));
        mount(&non_mount);
        assert!(!unmounted(&non_mount), "only .mount folders are detached");
        assert!(mounted(&non_mount));
        run(Command::new("/usr/bin/hdiutil")
            .arg("detach")
            .arg(&non_mount));
        let _ = std::fs::remove_dir(&non_mount);

        // PID reuse: a live non-Nightjar process owned by this user is not treated as Nightjar.
        let mut sleeper = Command::new("/bin/sleep").arg("60").spawn().unwrap();
        assert!(!running(sleeper.id() as libc::pid_t));
        let _ = sleeper.kill();
        let _ = sleeper.wait();

        for folder in [&mine, &gone] {
            std::fs::File::open(folder)
                .unwrap()
                .set_modified(std::time::SystemTime::now() - Duration::from_secs(7200))
                .unwrap();
        }
        crate::self_update::remove_stale(&update, true);
        assert_eq!(
            left_in(&update),
            Vec::<String>::new(),
            "and both folders go once they are old"
        );
    }

    #[test]
    fn existing_work_dir_is_preserved_when_stage_cannot_create_it_and_symlink_discard_is_ignored() {
        let dir = folder("mac-work-guard");
        let (apps, update) = (dir.join("Applications"), dir.join("update"));
        std::fs::create_dir_all(&update).unwrap();
        let (installed, _) = bundle_in(&apps, "Nightjar.app");
        let part = update.join(".nightjar-update-1-0.part");
        let work = apps.join(".nightjar-update-1-0");
        // Pre-existing work directory: prepare fails create_dir and must NOT delete it.
        std::fs::create_dir(&work).unwrap();
        std::fs::write(work.join("keep"), b"precious").unwrap();
        std::fs::write(&part, b"not an image").unwrap();
        assert!(matches!(
            prepare(&part, &asset_of("7.4.2"), &installed, &GOING_ON),
            Err(Failure::Apply(_))
        ));
        assert_eq!(std::fs::read(work.join("keep")).unwrap(), b"precious");
        assert!(!part.exists());

        // Symlink in `work`'s place: `discard` uses `symlink_metadata` and must NOT traverse or remove it.
        let victim = dir.join("victim");
        std::fs::create_dir(&victim).unwrap();
        std::fs::write(victim.join("data"), b"intact").unwrap();
        std::fs::remove_dir_all(&work).unwrap();
        std::os::unix::fs::symlink(&victim, &work).unwrap();
        std::fs::write(&part, b"x").unwrap();
        discard(&part, &installed);
        assert!(
            victim.join("data").exists(),
            "symlink target stays untouched"
        );
    }

    #[test]
    fn a_download_that_is_no_disk_image_changes_nothing() {
        use crate::self_update::tests::left_in;
        let dir = folder("mac-no-image");
        let (apps, update) = (dir.join("Applications"), dir.join("update"));
        std::fs::create_dir_all(&update).unwrap();
        let (installed, _) = bundle_in(&apps, "Nightjar.app");
        let part = update.join(".nightjar-update-1-0.part");
        std::fs::write(&part, b"not an image").unwrap();
        let Err(Failure::Apply(failure)) =
            prepare(&part, &asset_of("7.4.2"), &installed, &GOING_ON)
        else {
            panic!("no image")
        };
        assert!(failure.starts_with("hdiutil: "), "{failure}");
        std::fs::write(&part, b"not an image").unwrap();
        let other = Asset {
            name: "nightjar-desktop-7.4.2-x86_64.AppImage".into(),
            ..asset_of("7.4.2")
        };
        assert!(
            matches!(
                prepare(&part, &other, &installed, &GOING_ON),
                Err(Failure::Apply(_))
            ),
            "nor is another asset"
        );
        assert_eq!(left_in(&apps), ["Nightjar.app"]);
        assert!(left_in(&update).is_empty());
        // Without a copy beside it there is nothing to swap in, and Nightjar stays as it is.
        assert!(matches!(install(&part, &installed), Err(Failure::Apply(_))));
        assert_eq!(left_in(&apps), ["Nightjar.app"]);
    }

    /// The real release up to the swap, with nothing opened: its disk image from GitHub is copied
    /// out, checked and put in a stand-in's place.
    /// `cargo test -p nightjar-desktop the_release_on_github -- --ignored --nocapture`.
    #[test]
    #[ignore = "downloads the release's disk image from GitHub over the network"]
    fn the_release_on_github_replaces_a_bundle() {
        use crate::self_update::{Progress, api_host, download, download_host, open};
        use std::io::Read;
        let dir = folder("mac-release");
        let (apps, update) = (dir.join("Applications"), dir.join("update"));
        std::fs::create_dir_all(&update).unwrap();
        let installed = signed_bundle(&apps, "Nightjar.app", BUNDLE_ID, "0.0.1");
        let net = crate::update_net::Native::new("Nightjar/test".into());
        let mut json = String::new();
        open(
            &net,
            "https://api.github.com/repos/RamazanKara/nightjar/releases/latest",
            api_host,
            true,
        )
        .unwrap()
        .body
        .read_to_string(&mut json)
        .unwrap();
        let release =
            crate::update_check::offer(&json, "0.0.1", &CopyKind::MacApp(installed.clone()))
                .unwrap()
                .expect("a release");
        let image = release.asset.expect("its disk image, with a digest");
        assert_eq!(image.name, asset(&release.version));
        let part = update.join(".nightjar-update-1-0.part");
        let progress = Progress {
            cancel: AtomicBool::new(false),
            received: Default::default(),
            wake: std::sync::Arc::new(|| {}),
        };
        download(&net, download_host, &image, &part, &progress).unwrap();
        let started = Instant::now();
        assert_eq!(
            prepare(&part, &image, &installed, &progress.cancel),
            Ok(()),
            "Nightjar.app of that version, whole"
        );
        eprintln!(
            "copied out of {} and checked in {:.1?}",
            image.name,
            started.elapsed()
        );
        let work = apps.join(".nightjar-update-1-0");
        swap(&work.join("new"), &installed, &work.join("old")).unwrap();
        discard(&part, &installed);
        assert_eq!(version_of(&installed), release.version);
        assert_eq!(check(&installed, &release.version, None), Ok(()));
        for path in [installed.clone(), installed.join("Contents/MacOS/nightjar")] {
            let flags = finish(
                Command::new("/usr/bin/xattr")
                    .arg(&path)
                    .stdout(Stdio::piped()),
                TOOL_PATIENCE,
                None,
            )
            .unwrap();
            assert!(
                !flags.contains("com.apple.quarantine"),
                "macOS would ask before the first start: {flags}"
            );
        }
        eprintln!(
            "{} is Nightjar {} now",
            installed.display(),
            release.version
        );
        // Two whole bundles: more than the other tests leave in the temporary folder.
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_tool_that_never_ends_is_stopped_and_one_that_fails_says_why() {
        let started = Instant::now();
        let failure = finish(
            Command::new("/bin/sleep").arg("600"),
            Duration::from_secs(1),
            None,
        )
        .unwrap_err();
        assert_eq!(failure, "sleep: no answer in 1 s");
        assert!(started.elapsed() < Duration::from_secs(10));

        // Cancel stops a long-running tool promptly.
        let cancel = AtomicBool::new(false);
        let cancel_bg = std::sync::Arc::new(AtomicBool::new(false));
        let flag = cancel_bg.clone();
        let trigger = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(80));
            flag.store(true, Ordering::SeqCst);
        });
        let started = Instant::now();
        let aborted = finish(
            Command::new("/bin/sleep").arg("600"),
            Duration::from_secs(30),
            Some(&cancel_bg),
        )
        .unwrap_err();
        trigger.join().unwrap();
        assert_eq!(aborted, "sleep: cancelled");
        assert!(started.elapsed() < Duration::from_secs(5));
        cancel.store(true, Ordering::SeqCst);
        assert_eq!(
            finish(
                Command::new("/bin/sleep").arg("600"),
                Duration::from_secs(30),
                Some(&cancel)
            )
            .unwrap_err(),
            "sleep: cancelled"
        );

        let sh = |script: &str| {
            finish(
                Command::new("/bin/sh")
                    .args(["-c", script])
                    .stdout(Stdio::piped()),
                TOOL_PATIENCE,
                None,
            )
        };
        assert_eq!(
            sh("echo warning >&2; echo ' the reason ' >&2; exit 3").unwrap_err(),
            "sh: the reason",
            "the last line of its errors"
        );
        assert_eq!(
            sh("echo 'sh: its own name' >&2; exit 3").unwrap_err(),
            "sh: its own name"
        );
        assert_eq!(sh("exit 3").unwrap_err(), "sh: exit status: 3");
        assert_eq!(sh("echo ' said '; echo warning >&2"), Ok("said".to_owned()));

        // >128 KiB on stdout and stderr simultaneously must not pipe-deadlock and preserves tail error line.
        let noisy_err = sh("dd if=/dev/zero bs=1024 count=160 2>/dev/null | tr '\\0' 'a'; dd if=/dev/zero bs=1024 count=160 2>/dev/null | tr '\\0' 'b' >&2; echo '' >&2; echo 'final error' >&2; exit 2").unwrap_err();
        assert_eq!(noisy_err, "sh: final error");
    }
}

// POSIX/Unix unit tests verifying `finish` non-blocking pipe draining and process-group reaping
// on Linux as well as macOS without leaking detached reader threads or grandchildren.
#[cfg(unix)]
mod unix_tool_runner {
    use super::*;

    fn pid_alive(pid: libc::pid_t) -> bool {
        // SAFETY: signal 0 only checks whether `pid` exists without sending a signal.
        unsafe { libc::kill(pid, 0) == 0 }
    }

    #[test]
    fn finish_drains_noisy_stdout_and_stderr_without_deadlocking() {
        let err = finish(
            Command::new("/bin/sh")
                .args([
                    "-c",
                    "dd if=/dev/zero bs=1024 count=160 2>/dev/null | tr '\\0' 'a'; \
                     dd if=/dev/zero bs=1024 count=160 2>/dev/null | tr '\\0' 'b' >&2; \
                     echo '' >&2; echo 'tail error line' >&2; exit 2",
                ])
                .stdout(Stdio::piped()),
            Duration::from_secs(15),
            None,
        )
        .unwrap_err();
        assert_eq!(err, "sh: tail error line");

        let ok = finish(
            Command::new("/bin/sh")
                .args(["-c", "echo '  7.4.2  '; echo 'noise' >&2"])
                .stdout(Stdio::piped()),
            Duration::from_secs(5),
            None,
        )
        .unwrap();
        assert_eq!(ok, "7.4.2");
    }

    #[test]
    fn finish_cancel_and_timeout_kill_grandchild_holding_pipes_open() {
        let dir = folder("mac-finish-pgroup");
        let pid_file_cancel = dir.join("grandchild-cancel.pid");
        let cancel_bg = std::sync::Arc::new(AtomicBool::new(false));
        let flag = cancel_bg.clone();
        let pid_watch = pid_file_cancel.clone();
        let trigger = std::thread::spawn(move || {
            let wait_limit = Instant::now() + Duration::from_secs(3);
            while !pid_watch.exists() && Instant::now() < wait_limit {
                std::thread::sleep(Duration::from_millis(10));
            }
            std::thread::sleep(Duration::from_millis(30));
            flag.store(true, Ordering::SeqCst);
        });
        let started = Instant::now();
        let script = format!("sleep 60 & echo $! > '{}'; wait", pid_file_cancel.display());
        let aborted = finish(
            Command::new("/bin/sh")
                .args(["-c", &script])
                .stdout(Stdio::piped()),
            Duration::from_secs(10),
            Some(&cancel_bg),
        )
        .unwrap_err();
        trigger.join().unwrap();
        assert_eq!(aborted, "sh: cancelled");
        assert!(started.elapsed() < Duration::from_secs(3));
        if let Ok(raw) = std::fs::read_to_string(&pid_file_cancel)
            && let Ok(grandchild_pid) = raw.trim().parse::<libc::pid_t>()
        {
            let reap_deadline = Instant::now() + Duration::from_secs(1);
            while pid_alive(grandchild_pid) && Instant::now() < reap_deadline {
                std::thread::sleep(Duration::from_millis(10));
            }
            assert!(
                !pid_alive(grandchild_pid),
                "cancel must kill grandchild {grandchild_pid} in child process group"
            );
        }

        let pid_file_timeout = dir.join("grandchild-timeout.pid");
        let script_timeout = format!(
            "sleep 60 & echo $! > '{}'; wait",
            pid_file_timeout.display()
        );
        let started = Instant::now();
        let timed_out = finish(
            Command::new("/bin/sh")
                .args(["-c", &script_timeout])
                .stdout(Stdio::piped()),
            Duration::from_millis(200),
            None,
        )
        .unwrap_err();
        assert!(timed_out.starts_with("sh: no answer in "), "{timed_out}");
        assert!(started.elapsed() < Duration::from_secs(3));
        if let Ok(raw) = std::fs::read_to_string(&pid_file_timeout)
            && let Ok(grandchild_pid) = raw.trim().parse::<libc::pid_t>()
        {
            let reap_deadline = Instant::now() + Duration::from_secs(1);
            while pid_alive(grandchild_pid) && Instant::now() < reap_deadline {
                std::thread::sleep(Duration::from_millis(10));
            }
            assert!(
                !pid_alive(grandchild_pid),
                "timeout must kill grandchild {grandchild_pid} in child process group"
            );
        }
    }
}
