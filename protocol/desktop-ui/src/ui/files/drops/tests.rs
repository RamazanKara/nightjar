use super::super::tests::{BOTH, Folder, fake, native, page, until};
use super::*;
use nightjar_policy::http::FileRefusal;

fn file(name: &str) -> StatedUpload {
    StatedUpload {
        path: PathBuf::from("/here").join(name),
        kind: ready(name.into(), 1, HostPlatform::Linux),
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
    (verdict.counts.open > 0, verdict.notice)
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
fn the_first_notice_counts_only_what_can_go() {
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
            "Sending a.txt to Den",
        ),
        (
            vec![no_file("x.bin", gone())],
            false,
            "x.bin was not sent: gone",
        ),
        (
            vec![no_file("x.bin", gone()), no_file("y.bin", gone())],
            false,
            "0 files arrived, 2 did not — gone",
        ),
    ] {
        assert_eq!(decided(&may(), &entries), (send, says.to_owned()));
    }
}

#[test]
fn the_last_notice_names_the_folder_or_what_went_wrong() {
    let mut counts = Counts {
        arrived: 1,
        ..Default::default()
    };
    let folder = Some(r"C:\Downloads\Rubylight");
    assert_eq!(
        counts.outcome("Den", folder),
        r"Sent, in C:\Downloads\Rubylight"
    );
    assert_eq!(counts.outcome("Den", None), "Sent to Den");
    let deep = format!("C:/{}Reports", "folder/".repeat(40));
    let line = counts.outcome("Den", Some(&deep));
    assert!(line.starts_with("Sent, in C:/") && line.contains('…') && line.ends_with("/Reports"));
    for n in 1..=2 {
        counts.failed(problem_text(Problem::TooLarge));
        assert_eq!(
            counts.outcome("Den", folder),
            format!("1 file arrived, {n} did not — The file is larger than the PC allows.")
        );
    }
    counts.failed(problem_text(Problem::NoSpace));
    assert_eq!(counts.outcome("Den", folder), "1 file arrived, 3 did not");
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
    assert_eq!(p.said[&1], "Sending 2 files to Den");
    until(&mut p, "the last notice", |p| p.drops.is_empty());
    assert_eq!(p.said[&1], "Sent, in C:\\Users\\Me\\Downloads\\Rubylight");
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
    assert!(p.said[&1].contains("allow Upload files"), "{:?}", p.said);
    assert!(p.transfers.items().is_empty() && api.received.lock().unwrap().is_empty());
    // Allowed in the console meanwhile, with the page still there.
    *api.native.lock().unwrap() = Some(native(BOTH, true, true));
    p.said.clear();
    p.send_dropped(vec![here.file("b.txt", b"b")], "Den");
    until(&mut p, "sent", |p| p.drops.is_empty());
    assert_eq!(p.said[&2], "Sent, in C:\\Users\\Me\\Downloads\\Rubylight");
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
        p.said[&1],
        "0 files arrived, 1 did not — The PC does not have enough free space."
    );
    assert_eq!(p.unseen_failures(), 1);
    assert!(p.transfers.items()[0].can_retry());
}

#[test]
fn cleared_cancellation_still_counts_and_replaces_sending() {
    let here = Folder::new("drop-clear");
    let api = fake(true, true);
    *api.hold.lock().unwrap() = true;
    let mut p = page(api.clone(), &here);
    p.send_dropped(vec![here.file("one", b"a"), here.file("two", b"b")], "Den");
    until(&mut p, "both queued", |p| p.transfers.items().len() == 2);
    p.cancel(p.transfers.items()[1].id);
    p.clear_finished();
    assert_eq!(p.transfers.items().len(), 1);
    *api.hold.lock().unwrap() = false;
    until(&mut p, "the answer", |p| p.drops.is_empty());
    let mut files = Files {
        page: Some(p),
        ..Default::default()
    };
    assert_eq!(
        files.take_said().as_deref(),
        Some("1 file arrived, 1 did not — Cancelled")
    );
}

#[test]
fn a_drop_with_a_folder_never_reports_complete_success() {
    let here = Folder::new("drop-folder");
    let mut p = page(fake(true, true), &here);
    p.send_dropped(vec![here.file("one", b"a"), here.0.clone()], "Den");
    until(&mut p, "the answer", |p| p.drops.is_empty());
    assert!(p.said[&1].starts_with("1 file arrived, 1 did not"));
}

#[test]
fn drop_notice_keeps_both_ends_of_a_long_name() {
    let name = format!("notes-{}.txt", "W".repeat(180));
    let (_, notice) = decided(&may(), &[file(&name)]);
    assert!(notice.contains("notes-") && notice.contains('…') && notice.ends_with(".txt to Den"));
}

#[test]
fn progress_only_changes_the_running_transfer() {
    let here = Folder::new("drop-progress");
    let mut p = page(fake(true, true), &here);
    until(&mut p, "the list", |p| p.list.is_some());
    let id = p.transfers.queue_upload("one", 10);
    p.transfers.start_next();
    p.drops.insert(
        1,
        Dropped {
            pc: "Den".into(),
            stage: Stage::Looked(vec![file("two")]),
        },
    );
    p.handle(Event::Progress {
        id,
        done: 5,
        total: 10,
    });
    assert!(p.said.is_empty());
    assert_eq!(p.transfers.items().len(), 1);
}

#[test]
fn progress_for_a_thousand_dropped_files_among_a_thousand_others() {
    let here = Folder::new("drop-many");
    let api = fake(true, true);
    *api.hold.lock().unwrap() = true;
    let mut p = page(api, &here);
    until(&mut p, "the list", |p| p.list.is_some());
    for _ in 0..1000 {
        let id = p.transfers.queue_upload("older", 1);
        p.transfers.cancel(id);
    }
    let path = here.file("one", b"x");
    p.send_dropped(vec![path; 1000], "Den");
    until(&mut p, "all queued", |p| p.transfers.items().len() == 2000);
    let id = p.transfers.items()[1000].id;
    let start = std::time::Instant::now();
    for done in 1..=100 {
        p.handle(Event::Progress {
            id,
            done,
            total: 100,
        });
    }
    eprintln!(
        "100 progress events with 2000 transfers: {:?}",
        start.elapsed()
    );
    assert!(matches!(
        p.transfers.get(id).unwrap().state,
        State::Running { done: 100, .. }
    ));
    p.transfers.cancel_all();
}

#[test]
fn overlong_wire_name_is_refused_before_queueing() {
    let name = "文".repeat(86);
    assert!(matches!(
        ready(name.clone(), 1, HostPlatform::Windows),
        UploadStat::Ready { .. }
    ));
    for platform in [HostPlatform::Linux, HostPlatform::MacOs] {
        assert!(matches!(
            ready("文".repeat(85), 1, platform),
            UploadStat::Ready { .. }
        ));
        assert!(matches!(
            ready(name.clone(), 1, platform),
            UploadStat::TooLong
        ));
    }
    let (send, why) = decided(&may(), &[file(&name)]);
    assert!(!send && why.contains("too long"), "{why}");
}

#[test]
fn cleared_failure_before_a_success_keeps_its_reason() {
    let here = Folder::new("drop-failed");
    let api = fake(true, true);
    *api.refuse.lock().unwrap() = Some(FileRefusal::InsufficientStorage);
    let mut p = page(api, &here);
    p.send_dropped(vec![here.file("one", b"a"), here.file("two", b"b")], "Den");
    until(&mut p, "the refusal", |p| p.unseen_failures() == 1);
    p.clear_finished();
    until(&mut p, "the answer", |p| p.drops.is_empty());
    assert_eq!(
        p.said[&1],
        "1 file arrived, 1 did not — The PC does not have enough free space."
    );
}

#[test]
fn a_drop_does_not_resolve_the_local_downloads_folder() {
    let here = Folder::new("drop-lazy");
    let mut p = Page::new(
        1,
        fake(true, true),
        Some(&super::super::tests::native_answer()),
        || panic!("a drop must not ask the shell for Downloads"),
        Arc::new(|| {}),
    );
    p.send_dropped(vec![here.file("one", b"a")], "Den");
    until(&mut p, "the answer", |p| p.drops.is_empty());
    assert!(p.said[&1].starts_with("Sent, in "));
}

// Linux and macOS expose POSIX named pipes.
#[cfg(unix)]
#[test]
fn a_queued_file_replaced_by_a_pipe_does_not_wait_for_a_writer() {
    let here = Folder::new("drop-pipe");
    let api = fake(true, true);
    let mut p = page(api.clone(), &here);
    until(&mut p, "the list", |p| p.list.is_some());
    let path = here.file("one", b"a");
    let id = p.transfers.queue_upload("one", 1);
    let start = p.transfers.start_next().pop().unwrap();
    std::fs::remove_file(&path).unwrap();
    // The command, because rustix has no mkfifoat on macOS.
    let made = std::process::Command::new("mkfifo").arg(&path).status();
    assert!(made.unwrap().success());
    p.spawn("pipe test", p.uploader(start, Some(path))).unwrap();
    let event = p
        .events
        .recv_timeout(std::time::Duration::from_secs(2))
        .expect("must not wait for a writer");
    p.handle(event);
    assert!(matches!(
        p.transfers.get(id).unwrap().state,
        State::Failed {
            problem: Problem::Local,
            ..
        }
    ));
    assert!(api.received.lock().unwrap().is_empty());
}

#[test]
fn dropped_file_plurals_follow_the_number_in_each_language() {
    use crate::strings::with_lang;
    for lang in Lang::all() {
        with_lang(lang, || {
            for n in [0, 1, 2, 5, 11, 12, 21, 22, 111] {
                let text = Counts {
                    arrived: n,
                    failed: 3,
                    ..Default::default()
                }
                .outcome("Den", None);
                assert!(
                    !text.contains(['|', '{'])
                        && text.contains(&n.to_string())
                        && text.contains('3'),
                    "{text}"
                );
            }
        });
    }
    for (lang, words) in [
        (
            Lang::Pl,
            ["plik", "pliki", "plików", "plików", "plików", "pliki"],
        ),
        (
            Lang::Ru,
            ["файл", "файла", "файлов", "файлов", "файл", "файла"],
        ),
        (
            Lang::Uk,
            ["файл", "файли", "файлів", "файлів", "файл", "файли"],
        ),
    ] {
        with_lang(lang, || assert_eq!([1, 2, 5, 12, 21, 22].map(files), words));
    }
}

#[test]
fn drop_notice_stays_on_its_half_clear_of_bottom_statistics() {
    use crate::theme::Look;
    for (lang, look, width, height) in [
        (Lang::En, Look::Night, 1280, 720),
        (Lang::De, Look::HighContrast, 1280, 800),
        (Lang::Ja, Look::Night, 3840, 2160),
    ] {
        crate::strings::with_lang(lang, || {
            crate::theme::own_look(look);
            render_drops(lang, width, height);
        });
    }
}

fn render_drops(lang: Lang, width: usize, height: usize) {
    use crate::ui::stream_hud::{Stats, StatsLook, drop_notice, stats_in};
    use egui::{Align2, Color32, Pos2, RawInput, Rect, vec2};
    let ctx = egui::Context::default();
    crate::theme::apply(&ctx);
    if lang == Lang::Ja && std::env::var_os("NIGHTJAR_SHOTS").is_some() {
        crate::ui::tests::scene_shots::load_cjk_font(&ctx);
    }
    let screen = Rect::from_min_size(Pos2::ZERO, vec2(width as f32, height as f32));
    let right = Rect::from_min_max(screen.center_top(), screen.max);
    let name = format!("report-{}final.pdf", "week-".repeat(32));
    let messages = [
        decided(&may(), &[file(&name)]).1,
        Counts {
            arrived: 1,
            failed: 2,
            reason: Some(tr(problem_text(Problem::NoSpace)).into()),
            ..Default::default()
        }
        .outcome("Den", None),
        Counts {
            arrived: 1,
            ..Default::default()
        }
        .outcome("Den", Some(&format!("C:/{}Reports", "folder/".repeat(30)))),
    ];
    let behind = crate::shot::behind(&ctx);
    let mut textures = egui::TexturesDelta::default();
    for (index, message) in messages.iter().enumerate() {
        let mut shapes = Vec::new();
        let mut stats = Rect::NOTHING;
        let mut notice = Rect::NOTHING;
        for _ in 0..3 {
            let output = ctx.run_ui(
                RawInput {
                    screen_rect: Some(screen),
                    ..Default::default()
                },
                |ui| {
                    let ctx = ui.ctx();
                    if let Some(texture) = &behind {
                        for half in [
                            Rect::from_min_max(screen.min, screen.center_bottom()),
                            right,
                        ] {
                            ui.painter().image(
                                texture.id(),
                                half,
                                Rect::from_min_max(egui::pos2(0.25, 0.0), egui::pos2(0.75, 1.0)),
                                Color32::WHITE,
                            );
                        }
                    }
                    stats = stats_in(
                        ctx,
                        (right, 1),
                        Align2::RIGHT_BOTTOM,
                        vec2(-16.0, -16.0),
                        Stats::Compact {
                            mark: "●",
                            health: [0x69, 0xdb, 0x7c],
                            text: "DEMO · 60 fps · 4 ms",
                            notice: None,
                        },
                        StatsLook::default(),
                    );
                    notice = drop_notice(ctx, right, 1, stats, message);
                },
            );
            textures.append(output.textures_delta);
            shapes = output.shapes;
        }
        assert!(
            right.contains_rect(notice) && !stats.intersects(notice),
            "{notice:?} {stats:?}"
        );
        assert!(notice.height() < 80.0, "{notice:?}");
        if let Some(dir) = std::env::var_os("NIGHTJAR_SHOTS")
            && (index == 1 || lang == Lang::En)
        {
            let mut canvas = crate::shot::Canvas::new(width, height);
            canvas.update_textures(&textures);
            canvas.paint(&ctx.tessellate(shapes, 1.0), 1.0);
            canvas.save(&PathBuf::from(dir).join(format!("split-{lang:?}-{index}.png")));
        }
    }
    textures.clear();
}
