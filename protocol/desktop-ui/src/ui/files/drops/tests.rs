use super::super::tests::{BOTH, Folder, fake, native, page, until};
use super::*;
use nightjar_policy::http::FileRefusal;

fn file(name: &str) -> StatedUpload {
    StatedUpload {
        path: PathBuf::from("/here").join(name),
        kind: UploadStat::Ready {
            name: name.into(),
            size: 1,
        },
    }
}

fn no_file(name: &str, kind: UploadStat) -> StatedUpload {
    StatedUpload {
        path: PathBuf::from("/here").join(name),
        kind,
    }
}

fn known(upload: Availability, download: Availability) -> Access {
    Access::Known { upload, download }
}

fn may() -> Access {
    known(Availability::Supported, Availability::Supported)
}

/// Whether the drop is sent, and the notice.
fn decided(access: &Access, entries: &[StatedUpload]) -> (bool, String) {
    let verdict = verdict("Den", access, entries).expect("the PC answered");
    (verdict.send, verdict.notice)
}

#[test]
fn a_drop_waits_for_the_pc_and_a_refusal_says_what_to_switch_on() {
    let files = [file("a.txt")];
    assert_eq!(verdict("Den", &Access::Checking, &files), None);
    let off = || Availability::Unsupported(None);
    let no_permission = Availability::Unsupported(Some(Reason::FilePermission));
    for (access, says) in [
        (
            known(off(), off()),
            "File transfer is off on this PC. Turn it on in the PC’s web UI, under File transfer.",
        ),
        (
            known(no_permission, Availability::Supported),
            "This device may not send files to this PC. On the PC, open the web UI’s Devices page and allow Upload files for it.",
        ),
        (
            Access::Failed("timed out".into()),
            "Could not ask the PC: timed out",
        ),
    ] {
        assert_eq!(decided(&access, &files), (false, says.to_owned()));
    }
}

#[test]
fn the_first_notice_counts_what_goes_and_names_what_does_not() {
    let gone = || UploadStat::Failed("gone".into());
    let folder = || no_file("Pictures", UploadStat::NotFile);
    for (entries, send, says) in [
        (vec![file("a.txt")], true, "Sending a.txt to Den"),
        (
            vec![file("a.txt"), file("b.txt"), file("c.txt")],
            true,
            "Sending 3 files to Den",
        ),
        (
            vec![folder()],
            false,
            "Only files can be sent, not folders.",
        ),
        (
            vec![folder(), file("a.txt"), folder()],
            true,
            "Sending a.txt to Den\nOnly files can be sent, not folders.",
        ),
        (
            vec![no_file("x.bin", gone())],
            false,
            "x.bin was not sent: gone",
        ),
        (
            vec![no_file("x.bin", gone()), no_file("y.bin", gone())],
            false,
            "Files not sent: 2. gone",
        ),
    ] {
        assert_eq!(decided(&may(), &entries), (send, says.to_owned()));
    }
}

#[test]
fn the_last_notice_names_the_folder_or_what_went_wrong() {
    let done = State::Done {
        name: "a (1).txt".into(),
        size: 1,
    };
    let failed = |problem| State::Failed {
        problem,
        message: "the host's words".into(),
    };
    let folder = Some("C:\\Downloads\\Rubylight");
    let (full, large) = (failed(Problem::NoSpace), failed(Problem::TooLarge));
    for (files, folder, says) in [
        (
            vec![("a.txt", &done)],
            folder,
            Some("Sent, in C:\\Downloads\\Rubylight"),
        ),
        (vec![("a.txt", &done)], None, Some("Sent to Den")),
        (
            vec![("a.txt", &done), ("b.txt", &large)],
            folder,
            Some(
                "Sent, in C:\\Downloads\\Rubylight\nb.txt was not sent: The file is larger than the PC allows.",
            ),
        ),
        (
            vec![("a.txt", &full), ("b.txt", &full)],
            folder,
            Some("Files not sent: 2. The PC does not have enough free space."),
        ),
        (vec![("a.txt", &State::Cancelled)], folder, None),
    ] {
        assert_eq!(outcome("Den", &files, folder).as_deref(), says);
    }
}

#[test]
fn dropped_files_reach_the_pc_whole_and_each_drop_says_so_twice() {
    let (downloads, here) = (Folder::new("drop"), Folder::new("drop-here"));
    let api = fake(true, true);
    let mut p = page(api.clone(), &downloads);
    let bytes: Vec<u8> = (0..300_000u32).map(|i| (i % 251) as u8).collect();
    p.send_dropped(
        vec![here.file("a.bin", &bytes), here.file("empty", b"")],
        "Den",
    );
    until(&mut p, "the first notice", |p| !p.said.is_empty());
    assert_eq!(p.said, ["Sending 2 files to Den"]);
    until(&mut p, "the last notice", |p| p.drops.is_empty());
    assert_eq!(p.said[1], "Sent, in C:\\Users\\Me\\Downloads\\Rubylight");
    assert_eq!(
        *api.received.lock().unwrap(),
        [("a.bin".to_owned(), bytes), ("empty".to_owned(), vec![])]
    );
    let mut files = Files {
        page: Some(p),
        ..Default::default()
    };
    files.poll(None);
    assert!(files.page.is_some(), "kept until it is said");
    assert!(files.take_said().is_some());
    assert_eq!(files.take_said(), None, "once");
    files.poll(None);
    assert!(files.page.is_none());
}

#[test]
fn nothing_is_sent_without_the_permission_and_a_later_one_counts() {
    let (downloads, here) = (Folder::new("drop-no"), Folder::new("drop-no-here"));
    let api = fake(false, true);
    let mut p = page(api.clone(), &downloads);
    until(&mut p, "the list", |p| p.list.is_some());
    p.send_dropped(vec![here.file("a.txt", b"a")], "Den");
    until(&mut p, "the refusal", |p| p.drops.is_empty());
    assert!(p.said[0].contains("allow Upload files"), "{:?}", p.said);
    assert!(p.transfers.items().is_empty() && api.received.lock().unwrap().is_empty());
    // Allowed in the console meanwhile, with the page still there.
    *api.native.lock().unwrap() = Some(native(BOTH, true, true));
    p.said.clear();
    p.send_dropped(vec![here.file("b.txt", b"b")], "Den");
    until(&mut p, "sent", |p| p.drops.is_empty());
    assert_eq!(p.said[0], "Sending b.txt to Den");
    assert_eq!(api.received.lock().unwrap().len(), 1);
}

#[test]
fn a_refused_file_keeps_its_place_on_the_files_page() {
    let (downloads, here) = (Folder::new("drop-full"), Folder::new("drop-full-here"));
    let api = fake(true, true);
    *api.refuse.lock().unwrap() = Some(FileRefusal::InsufficientStorage);
    let mut p = page(api, &downloads);
    p.send_dropped(vec![here.file("a.txt", b"a")], "Den");
    until(&mut p, "the answer", |p| p.drops.is_empty());
    assert_eq!(
        p.said[1],
        "a.txt was not sent: The PC does not have enough free space."
    );
    assert_eq!(p.unseen_failures(), 1);
    assert!(p.transfers.items()[0].can_retry());
}
