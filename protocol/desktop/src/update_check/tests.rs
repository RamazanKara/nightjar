use super::*;
use crate::tests::Folder;
use crate::update_net::{Response, Url};
use std::io::Write;
use std::net::TcpListener;
use std::path::PathBuf;
use std::sync::Mutex;
use std::time::{Duration, Instant};

fn setup() -> String {
    CopyKind::Installed.asset_name("4.1.0").unwrap()
}
const DIGEST: &str = "sha256:AB12000000000000000000000000000000000000000000000000000000000000";

fn answer(tag: &str, draft: bool, pre: bool, assets: &str) -> String {
    format!(
        r#"{{"tag_name":"{tag}","draft":{draft},"prerelease":{pre},"html_url":"https://github.com/RamazanKara/nightjar/releases/tag/{tag}","assets":[{assets}]}}"#
    )
}

fn setup_asset(url: &str, digest: &str) -> String {
    format!(
        r#"{{"name":"{}","size":1000,"browser_download_url":"{url}"{digest}}}"#,
        setup()
    )
}

fn github_url() -> String {
    format!(
        "https://github.com/RamazanKara/nightjar/releases/download/v4.1.0/{}",
        setup()
    )
}

#[test]
fn desktop_release_offer_and_asset_mapping_smoke() {
    assert!(
        newer_stable("v4.0.1", "4.0.0")
            && !newer_stable("v4.1.0-rc.1", "4.0.0")
            && !newer_stable("v9.9.9+a/b", "4.0.0")
    );
    assert_eq!(
        offer(
            &answer("v4.1.0", true, false, ""),
            "4.0.0",
            &CopyKind::Portable
        ),
        Ok(None)
    );
    assert!(
        offer(
            r#"{"tag_name":"v9.0.0","html_url":"https://evil.example/"}"#,
            "4.0.0",
            &CopyKind::Portable
        )
        .is_err()
    );
    let read = |assets: &str| {
        offer(
            &answer("v4.1.0", false, false, assets),
            "4.0.0",
            &CopyKind::Installed,
        )
        .unwrap()
        .unwrap()
        .asset
    };
    let d = format!(r#","digest":"{DIGEST}""#);
    assert_eq!(
        read(&setup_asset(&github_url(), &d)),
        Ok(Asset {
            name: setup(),
            url: github_url(),
            digest: DIGEST[7..].to_ascii_lowercase(),
            size: 1000
        })
    );
    assert_eq!(read(""), Err(Failure::NoInstaller));
    assert_eq!(
        read(&setup_asset(&github_url(), "")),
        Err(Failure::NoDigest)
    );
    let bad = format!(
        "https://evil.example/RamazanKara/nightjar/releases/download/v4.1.0/{}",
        setup()
    );
    assert_eq!(read(&setup_asset(&bad, &d)), Err(Failure::Address(bad)));
}

#[test]
fn an_apple_device_waits_for_its_package_that_follows_the_release() {
    for copy in [
        CopyKind::MacApp(PathBuf::from("/Applications/Nightjar.app")),
        CopyKind::Sideloaded("ios"),
        CopyKind::Sideloaded("tvos"),
    ] {
        let read = |assets: &str| offer(&answer("v4.1.0", false, false, assets), "4.0.0", &copy);
        let windows = setup_asset(&github_url(), &format!(r#","digest":"{DIGEST}""#));
        assert_eq!(read(&windows), Ok(None), "{copy:?}");
        let name = copy.asset_name("4.1.0").unwrap();
        let package = windows.replace(&setup(), &name);
        let found = read(&format!("{windows},{package}")).unwrap().unwrap();
        assert_eq!(found.asset.unwrap().name, name);
        // Something wrong with the package itself is still shown.
        let bare = setup_asset(&github_url(), "").replace(&setup(), &name);
        assert_eq!(
            read(&bare).unwrap().unwrap().asset,
            Err(Failure::NoDigest),
            "{copy:?}"
        );
    }
}

/// A list entry for this copy: a tag with `-` is a pre-release, `own` adds the copy's package.
fn listed(copy: &CopyKind, version: &str, own: bool) -> String {
    let tag = format!("v{version}");
    let asset = copy.asset_name(version).filter(|_| own).map(|name| {
        format!(
            r#"{{"name":"{name}","size":1000,"browser_download_url":"https://github.com/RamazanKara/nightjar/releases/download/{tag}/{name}","digest":"{DIGEST}"}}"#
        )
    });
    answer(
        &tag,
        false,
        version.contains('-'),
        &asset.unwrap_or_default(),
    )
}

#[test]
fn beta_releases_offer_the_newest_version_with_this_copys_package() {
    let copies = [
        CopyKind::Installed,
        CopyKind::MacApp(PathBuf::from("/Applications/Nightjar.app")),
        CopyKind::Sideloaded("ios"),
        CopyKind::Sideloaded("macos"),
    ];
    for copy in &copies {
        let pick = |entries: &[String], current: &str| {
            newest_listed(&format!("[{}]", entries.join(",")), copy)
                .unwrap()
                .and_then(|newest| offer_beta(newest, current, copy))
                .map(|release| (release.version, release.asset.is_ok()))
        };
        let rc = |n: u32, own| listed(copy, &format!("4.1.0-rc.{n}"), own);
        let last = listed(copy, "4.0.0", true);
        let found = |version: &str, ready| Some((version.to_owned(), ready));
        let list = [rc(11, false), rc(9, true), rc(10, true), last.clone()];
        assert_eq!(pick(&list, "4.0.0"), found("4.1.0-rc.10", true), "{copy:?}");
        assert_eq!(pick(&list, "4.1.0-rc.10"), None, "{copy:?}");
        // A final version without the package: an Apple copy waits, the others say so as before.
        let list = [listed(copy, "4.1.0", false), rc(10, true), last.clone()];
        let expected = if copy.waits_for_package() {
            found("4.1.0-rc.10", true)
        } else {
            found("4.1.0", false)
        };
        assert_eq!(pick(&list, "4.0.0"), expected, "{copy:?}");
        let list = [rc(10, true), listed(copy, "4.1.0", true), "7".into()];
        assert_eq!(pick(&list, "4.1.0-rc.10"), found("4.1.0", true), "{copy:?}");
        let elsewhere = rc(12, true).replace("https://github.com/", "https://evil.example/");
        let draft = rc(13, true).replace(r#""draft":false"#, r#""draft":true"#);
        assert_eq!(pick(&[draft, elsewhere, last], "4.0.0"), None, "{copy:?}");
    }
    // A copy that only links to the page needs no package.
    let list = format!("[{}]", listed(&CopyKind::Portable, "4.1.0-rc.1", false));
    let found = newest_listed(&list, &CopyKind::Portable).unwrap();
    assert_eq!(found.unwrap().tag, "v4.1.0-rc.1");
    assert!(newest_listed("{}", &CopyKind::Portable).is_err());
}

/// Off, the request and the answer are the old ones; turning the switch on makes a check due that
/// ran without betas, and off again takes back a beta the launcher still offers.
#[test]
fn the_beta_switch_changes_the_request_and_makes_the_next_check_due() {
    struct GitHub(Mutex<Vec<String>>);
    impl Transport for GitHub {
        fn get(&self, url: &Url, _: bool) -> Result<Response, String> {
            self.0.lock().unwrap().push(url.path.clone());
            let last = listed(&CopyKind::Installed, "4.0.0", true);
            let body = if url.path.ends_with("/latest") {
                last
            } else {
                let rc = listed(&CopyKind::Installed, "4.1.0-rc.1", true);
                format!("[{rc},{last}]")
            };
            Ok(Response {
                status: 200,
                location: None,
                length: None,
                body: Box::new(std::io::Cursor::new(body.into_bytes())),
            })
        }
    }
    let dir = folder("beta-switch");
    let file = dir.join("update-last-check.txt");
    let net = Arc::new(GitHub(Mutex::default()));
    let launch = |beta| {
        Updates::begin_inner(
            true,
            beta,
            true,
            CopyKind::Installed,
            net.clone(),
            None,
            "4.0.0",
            || true,
            Arc::new(|| {}),
            Some(file.clone()),
        )
    };
    let asked = || net.0.lock().unwrap().clone();
    let latest = "/repos/RamazanKara/nightjar/releases/latest";
    let list = "/repos/RamazanKara/nightjar/releases?per_page=30";

    let mut updates = launch(false);
    wait_until("no check", || read_last_check(&file, false) > 0);
    assert_eq!(asked(), [latest]);
    assert_eq!(read_last_check(&file, true), 0, "due for betas");
    assert!(!updates.set_beta(false) && updates.set_beta(true) && !updates.set_beta(true));

    let mut updates = launch(true);
    wait_until("no beta", || {
        updates.step();
        updates.found.is_some()
    });
    assert_eq!(asked(), [latest, list]);
    assert_eq!(updates.found.as_ref().unwrap().version, "4.1.0-rc.1");
    assert!(read_last_check(&file, true) > 0 && read_last_check(&file, false) > 0);
    assert!(!updates.set_beta(false));
    assert!(updates.found.is_none(), "off: the beta is not offered");

    // Check for updates now follows the switch.
    for (beta, answer, address) in [
        (false, Answer::UpToDate, latest),
        (true, Answer::Found, list),
    ] {
        updates.set_beta(beta);
        assert!(updates.check_now());
        wait_until("no answer", || {
            updates.step();
            !updates.checking()
        });
        assert_eq!(updates.answer(), Some(answer));
        assert_eq!(asked().last().unwrap(), address);
    }
}

/// Betas that came without this copy's package hide no full release behind them.
#[test]
fn with_no_beta_for_this_copy_the_latest_full_release_is_offered() {
    struct GitHub(CopyKind);
    impl Transport for GitHub {
        fn get(&self, url: &Url, _: bool) -> Result<Response, String> {
            let body = if url.path.ends_with("/latest") {
                listed(&self.0, "4.0.1", true)
            } else {
                let betas: Vec<_> = (1..=10)
                    .map(|n| listed(&self.0, &format!("4.0.2-beta.{n}"), false))
                    .collect();
                format!("[{}]", betas.join(","))
            };
            Ok(Response {
                status: 200,
                location: None,
                length: None,
                body: Box::new(std::io::Cursor::new(body.into_bytes())),
            })
        }
    }
    for copy in [
        CopyKind::Installed,
        CopyKind::MacApp(PathBuf::from("/Applications/Nightjar.app")),
        CopyKind::Sideloaded("ios"),
    ] {
        let net = GitHub(copy.clone());
        let found = |current| check(&net, &copy, true, current, || true, None).unwrap();
        assert_eq!(found("4.0.0").unwrap().version, "4.0.1", "{copy:?}");
        assert_eq!(found("4.0.1"), None, "{copy:?}");
        assert_eq!(found("4.0.2-beta.1"), None, "never back: {copy:?}");
    }
}

/// Answers each request when told to, the list of releases with a beta.
struct SlowGitHub {
    answers: Mutex<Receiver<()>>,
    asked: AtomicU64,
}

impl Transport for SlowGitHub {
    fn get(&self, url: &Url, _: bool) -> Result<Response, String> {
        self.asked.fetch_add(1, Ordering::SeqCst);
        self.answers
            .lock()
            .unwrap()
            .recv()
            .map_err(|e| e.to_string())?;
        let rc = listed(&CopyKind::Installed, "4.1.0-rc.1", true);
        let body = if url.path.ends_with("/latest") {
            listed(&CopyKind::Installed, "4.0.0", true)
        } else {
            format!("[{rc}]")
        };
        Ok(Response {
            status: 200,
            location: None,
            length: None,
            body: Box::new(std::io::Cursor::new(body.into_bytes())),
        })
    }
}

#[test]
fn a_beta_switch_turned_back_before_github_answers_offers_nothing() {
    let (answer, answers) = channel();
    let net = Arc::new(SlowGitHub {
        answers: Mutex::new(answers),
        asked: AtomicU64::new(0),
    });
    let answered = Arc::new(AtomicU64::new(0));
    let woken = answered.clone();
    let mut updates = Updates::begin(
        false,
        CopyKind::Installed,
        net.clone(),
        None,
        "4.0.0",
        || true,
        Arc::new(move || {
            woken.fetch_add(1, Ordering::SeqCst);
        }),
    );
    // On asks for betas, off before the answer.
    assert!(updates.set_beta(true) && updates.check_now());
    assert!(!updates.set_beta(false));
    assert_eq!(updates.ui_status(), crate::ui::UpdateCheckStatus::Idle);
    answer.send(()).unwrap();
    wait_until("no answer", || answered.load(Ordering::SeqCst) == 1);
    updates.step();
    assert!(updates.found.is_none(), "the beta is not offered");
    assert_eq!(updates.answer(), None);
    assert_eq!(updates.ui_status(), crate::ui::UpdateCheckStatus::Idle);

    // On again while a check without betas is still out: the switch gets its own answer.
    assert!(updates.check_now());
    wait_until("not asked", || net.asked.load(Ordering::SeqCst) == 2);
    assert!(updates.set_beta(true) && updates.check_now());
    answer.send(()).unwrap();
    answer.send(()).unwrap();
    wait_until("no beta", || {
        updates.step();
        !updates.checking()
    });
    assert_eq!(updates.answer(), Some(Answer::Found));
    assert_eq!(updates.found.as_ref().unwrap().version, "4.1.0-rc.1");
}

#[test]
fn a_beta_whose_download_stops_after_the_switch_is_off_is_not_offered_again() {
    for cancelled in [false, true] {
        let mut updates = Updates {
            beta: true,
            found: Some(Release {
                version: "4.1.0-rc.1".into(),
                url: "https://github.com/RamazanKara/nightjar/releases/tag/v4.1.0-rc.1".into(),
                asset: Err(Failure::NoInstaller),
            }),
            ..Updates::default()
        };
        let (send, done) = channel();
        updates.job = Some(Job {
            progress: Arc::new(Progress {
                cancel: AtomicBool::new(false),
                received: AtomicU64::new(0),
                wake: Arc::new(|| {}),
            }),
            size: 1,
            done,
        });
        updates.set_beta(false);
        assert!(updates.found.is_some(), "a running download finishes");
        if cancelled {
            updates.cancel();
        } else {
            send.send(Err(Failure::Digest)).unwrap();
            assert!(updates.step().is_none());
        }
        assert!(
            updates.found.is_none() && updates.failure.is_none(),
            "cancelled: {cancelled}"
        );
    }
}

#[test]
fn a_beta_that_did_not_install_says_so() {
    let dir = folder("beta-attempt");
    let marker = dir.join("attempt.json");
    let attempt = Attempt {
        version: "4.1.0-rc.2".into(),
        url: "https://github.com/RamazanKara/nightjar/releases/tag/v4.1.0-rc.2".into(),
    };
    for (running, reported) in [("4.0.0", true), ("4.1.0-rc.1", true), ("4.1.0-rc.2", false)] {
        self_update::write_attempt(&marker, &attempt).unwrap();
        assert_eq!(
            failed_attempt(&marker, running).is_some(),
            reported,
            "{running}"
        );
    }
}

/// The real request: `cargo test -p nightjar-desktop asks_github -- --ignored`.
#[test]
#[ignore = "asks GitHub over the network"]
fn asks_github() {
    let net = Native::new("Nightjar/test".into());
    let json = check(&net, &CopyKind::Installed, false, "0.0.1", || true, None)
        .unwrap()
        .unwrap();
    assert!(
        json.url
            .starts_with("https://github.com/RamazanKara/nightjar/"),
        "{json:?}"
    );
    assert!(
        json.asset
            .as_ref()
            .is_ok_and(|a| a.size > 0 && a.digest.len() == 64),
        "{json:?}"
    );
    assert_eq!(
        check(&net, &CopyKind::Installed, false, "999.0.0", || true, None).unwrap(),
        None
    );
}

/// The real download, through GitHub's real redirect, without running anything:
/// `cargo test -p nightjar-desktop downloads_the_real -- --ignored`.
#[test]
#[ignore = "downloads from GitHub over the network"]
fn downloads_the_real_setup() {
    let net = Native::new("Nightjar/test".into());
    let asset = check(&net, &CopyKind::Installed, false, "0.0.1", || true, None)
        .unwrap()
        .unwrap()
        .asset
        .unwrap();
    let dir = folder("real");
    let part = dir.join("setup.part");
    let progress = Progress {
        cancel: AtomicBool::new(false),
        received: AtomicU64::new(0),
        wake: Arc::new(|| {}),
    };
    self_update::download(&net, self_update::download_host, &asset, &part, &progress).unwrap();
    assert_eq!(std::fs::metadata(&part).unwrap().len(), asset.size);
    std::fs::remove_file(&part).unwrap();
}

#[test]
fn off_is_off_and_no_request_is_made() {
    let dir = folder("start");
    let updates = Updates::start(
        false,
        false,
        false,
        Arc::new(|| {}),
        dir.join("update-skipped.txt"),
    );
    assert!(updates.pending.is_none() && updates.found.is_none());
}

#[test]
fn with_the_check_off_leftovers_still_go_and_nothing_is_asked() {
    let installer = Installer::new("off-leftovers");
    let part = installer.dir.join(".nightjar-update-1-2.part");
    std::fs::write(&part, b"x").unwrap();
    std::fs::File::options()
        .write(true)
        .open(&part)
        .unwrap()
        .set_modified(std::time::SystemTime::now() - Duration::from_secs(7200))
        .unwrap();
    let count = Arc::new(Counting::default());
    let net: Arc<dyn Transport> = count.clone();
    let updates = Updates::begin(
        false,
        CopyKind::Installed,
        net.clone(),
        Some(installer.steps(net, local)),
        "4.0.0",
        || true,
        Arc::new(|| {}),
    );
    wait_until("the leftover stays", || !part.exists());
    std::thread::sleep(Duration::from_millis(50));
    assert_eq!(count.gets.load(Ordering::Relaxed), 0, "no request");
    assert!(updates.pending.is_none() && updates.found.is_none() && !updates.checking());
}

#[test]
fn check_now_asks_once_when_chosen_with_the_setting_off() {
    let installer = Installer::new("check-now");
    let count = Arc::new(Counting::default());
    let digest = format!(r#","digest":"{DIGEST}""#);
    *count.answer.lock().unwrap() =
        answer("v4.1.0", false, false, &setup_asset(&github_url(), &digest));
    let net: Arc<dyn Transport> = count.clone();
    let mut updates = Updates::begin(
        false,
        CopyKind::Installed,
        net.clone(),
        Some(installer.steps(net, local)),
        "4.0.0",
        || true,
        Arc::new(|| {}),
    );
    std::thread::sleep(Duration::from_millis(50));
    assert_eq!(
        count.gets.load(Ordering::Relaxed),
        0,
        "nothing until it is chosen"
    );
    assert!(updates.check_now());
    assert!(!updates.check_now(), "one check at a time");
    wait_until("no answer", || {
        updates.step();
        !updates.checking()
    });
    assert_eq!(updates.answer(), Some(Answer::Found));
    assert_eq!(updates.answer(), None, "the answer comes once");
    assert!(
        updates.found.as_ref().unwrap().asset.is_ok(),
        "the notice offers Update now"
    );
    assert_eq!(count.gets.load(Ordering::Relaxed), 1);
    assert!(
        installer.ran().is_empty(),
        "nothing installs without the click"
    );

    // Dismissed, the notice comes back with the next check; this version is up to date.
    updates.found = None;
    assert!(updates.check_now());
    wait_until("no second answer", || {
        updates.step();
        !updates.checking()
    });
    assert_eq!(updates.answer(), Some(Answer::Found));
    assert!(updates.found.is_some());
    *count.answer.lock().unwrap() = answer("v4.0.0", false, false, "");
    assert!(updates.check_now());
    wait_until("no third answer", || {
        updates.step();
        !updates.checking()
    });
    assert_eq!(updates.answer(), Some(Answer::UpToDate));
    assert_eq!(
        Answer::UpToDate.toast(),
        Some("You have the latest version")
    );
    *count.answer.lock().unwrap() = "<html>".into();
    assert!(updates.check_now());
    wait_until("no fourth answer", || {
        updates.step();
        !updates.checking()
    });
    assert_eq!(updates.answer(), Some(Answer::Failed));
    assert_eq!(
        Answer::Failed.toast(),
        Some("Couldn’t check for updates. Check your internet connection, or try again later.")
    );
    assert_eq!(Answer::Found.toast(), None, "the notice says it");
    assert!(matches!(
        updates.ui_status(),
        crate::ui::UpdateCheckStatus::Failed
    ));
}

#[test]
fn ui_status_tracks_checking_available_up_to_date_and_failure() {
    let installer = Installer::new("ui-status");
    let count = Arc::new(Counting::default());
    let digest = format!(r#","digest":"{DIGEST}""#);
    *count.answer.lock().unwrap() =
        answer("v5.2.0", false, false, &setup_asset(&github_url(), &digest));
    let net: Arc<dyn Transport> = count.clone();
    let mut updates = Updates::begin(
        false,
        CopyKind::Installed,
        net.clone(),
        Some(installer.steps(net, local)),
        "5.0.0",
        || true,
        Arc::new(|| {}),
    );
    assert_eq!(updates.ui_status(), crate::ui::UpdateCheckStatus::Idle);
    assert!(updates.check_now());
    assert_eq!(updates.ui_status(), crate::ui::UpdateCheckStatus::Checking);
    wait_until("available", || {
        updates.step();
        !updates.checking()
    });
    assert_eq!(
        updates.ui_status(),
        crate::ui::UpdateCheckStatus::Available("5.2.0".into())
    );
    // Dismissing banner and re-checking when up to date switches to UpToDate.
    updates.found = None;
    *count.answer.lock().unwrap() = answer("v5.0.0", false, false, "");
    assert!(updates.check_now());
    wait_until("up to date", || {
        updates.step();
        !updates.checking()
    });
    assert_eq!(updates.ui_status(), crate::ui::UpdateCheckStatus::UpToDate);
}

#[test]
fn a_managed_copy_has_no_check_now() {
    let mut updates = Updates::default();
    assert!(!updates.check_now());
    assert!(!updates.checking() && updates.answer().is_none());
}

#[test]
fn user_agent_is_plain_nightjar_for_every_os() {
    assert_eq!(user_agent("7.0.0", "macos"), "Nightjar");
    assert_eq!(user_agent("7.0.0", "windows"), "Nightjar");
    assert_eq!(user_agent("7.0.0", "linux"), "Nightjar");
}

// A local server stands in for GitHub; the real WinHTTP or ureq talks to it.

#[derive(Clone)]
enum Reply {
    Body(Vec<u8>),
    /// Says one length and sends fewer bytes.
    Short(u64, Vec<u8>),
    /// No length: the end of the connection ends the body.
    Unsized(Vec<u8>),
    Redirect(String),
    /// Sends the first part, then waits for the release before sending the rest.
    Hold(Vec<u8>, Vec<u8>, Arc<Mutex<Option<Receiver<()>>>>),
}

struct Fixture {
    port: u16,
    hits: Arc<Mutex<Vec<String>>>,
}

impl Fixture {
    fn start(route: impl Fn(&str, u16) -> Reply + Send + Sync + 'static) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let hits = Arc::new(Mutex::new(Vec::new()));
        let (seen, route) = (hits.clone(), Arc::new(route));
        std::thread::spawn(move || {
            for connection in listener.incoming().flatten() {
                let (seen, route) = (seen.clone(), route.clone());
                std::thread::spawn(move || serve(connection, &seen, &*route, port));
            }
        });
        Self { port, hits }
    }

    fn url(&self, path: &str) -> String {
        format!("http://127.0.0.1:{}{path}", self.port)
    }

    fn hits(&self) -> Vec<String> {
        self.hits.lock().unwrap().clone()
    }
}

fn serve(
    mut connection: std::net::TcpStream,
    seen: &Mutex<Vec<String>>,
    route: &(dyn Fn(&str, u16) -> Reply + Send + Sync),
    port: u16,
) {
    let mut request = Vec::new();
    let mut byte = [0u8];
    while !request.ends_with(b"\r\n\r\n") {
        if connection.read(&mut byte).unwrap_or(0) == 0 {
            return;
        }
        request.push(byte[0]);
    }
    let text = String::from_utf8_lossy(&request);
    let path = text.split_whitespace().nth(1).unwrap_or("").to_owned();
    seen.lock().unwrap().push(path.clone());
    let _ = match route(&path, port) {
        Reply::Body(body) => write!(
            connection,
            "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
            body.len()
        )
        .and_then(|()| connection.write_all(&body)),
        Reply::Short(declared, body) => write!(
            connection,
            "HTTP/1.1 200 OK\r\nContent-Length: {declared}\r\nConnection: close\r\n\r\n"
        )
        .and_then(|()| connection.write_all(&body)),
        Reply::Unsized(body) => write!(connection, "HTTP/1.1 200 OK\r\nConnection: close\r\n\r\n")
            .and_then(|()| connection.write_all(&body)),
        Reply::Redirect(to) => write!(
            connection,
            "HTTP/1.1 302 Found\r\nLocation: {to}\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
        ),
        Reply::Hold(first, rest, release) => {
            let length = first.len() + rest.len();
            let receiver = release.lock().unwrap().take();
            write!(
                connection,
                "HTTP/1.1 200 OK\r\nContent-Length: {length}\r\nConnection: close\r\n\r\n"
            )
            .and_then(|()| connection.write_all(&first))
            .and_then(|()| connection.flush())
            .map(|()| {
                if let Some(r) = receiver {
                    let _ = r.recv_timeout(Duration::from_secs(20));
                }
            })
            .and_then(|()| connection.write_all(&rest))
        }
    };
}

fn local(url: &Url) -> bool {
    !url.secure && url.host == "127.0.0.1"
}

fn folder(name: &str) -> Folder {
    Folder::new(&format!("update-check-{name}"))
}

/// The download worker can outlive a cancellation or a failed assertion.
/// Keep the directory until the worker drops its copy of the transport.
struct Download {
    net: Arc<dyn Transport>,
    _dir: Arc<Folder>,
}

impl Transport for Download {
    fn get(&self, url: &Url, api: bool) -> Result<Response, String> {
        self.net.get(url, api)
    }
}

fn sha256(bytes: &[u8]) -> String {
    nightjar_core::update::sha256_hex(bytes)
}

/// The fake installer: keeps what it was handed instead of running anything.
struct Installer {
    dir: Arc<Folder>,
    ran: Arc<Mutex<Vec<Vec<u8>>>>,
}

impl Installer {
    fn new(name: &str) -> Self {
        Self {
            dir: Arc::new(folder(name)),
            ran: Arc::default(),
        }
    }

    fn steps(&self, net: Arc<dyn Transport>, allow: fn(&Url) -> bool) -> Steps {
        let ran = self.ran.clone();
        Steps {
            net: Arc::new(Download {
                net,
                _dir: self.dir.clone(),
            }),
            allow,
            dir: self.dir.to_path_buf(),
            own_dir: true,
            beside: None,
            marker: Some(self.marker()),
            stream_elsewhere: || false,
            setup_running: || false,
            prepare: None,
            apply: Box::new(move |part, _| {
                ran.lock().unwrap().push(std::fs::read(part).unwrap());
                std::fs::remove_file(part).unwrap();
                Ok(())
            }),
        }
    }

    fn marker(&self) -> PathBuf {
        self.dir.join("update-pending.json")
    }

    fn ran(&self) -> Vec<Vec<u8>> {
        self.ran.lock().unwrap().clone()
    }

    /// After cancellation the job is gone. Only the test holds the progress
    /// handle once the worker has finished removing the partial download.
    fn cancelled(&self, progress: &Arc<Progress>) {
        wait_until("cancelled download still running or left a file", || {
            Arc::strong_count(progress) == 1 && self.parts() == 0
        });
    }

    /// No unfinished file stays behind.
    fn parts(&self) -> usize {
        std::fs::read_dir(&*self.dir)
            .unwrap()
            .flatten()
            .filter(|e| e.file_name().to_string_lossy().ends_with(".part"))
            .count()
    }
}

fn native() -> Arc<dyn Transport> {
    Arc::new(Native::new("Nightjar/test".into()))
}

fn notice(asset: Result<Asset, Failure>, steps: Option<Steps>) -> Updates {
    Updates {
        found: Some(Release {
            version: "4.1.0".into(),
            url: "https://github.com/RamazanKara/nightjar/releases/tag/v4.1.0".into(),
            asset,
        }),
        steps,
        ..Updates::default()
    }
}

fn asset_at(url: String, body: &[u8]) -> Asset {
    Asset {
        name: setup(),
        url,
        digest: sha256(body),
        size: body.len() as u64,
    }
}

/// Steps until the download is over. Whether Nightjar should exit.
fn finish(updates: &mut Updates) -> bool {
    let deadline = Instant::now() + Duration::from_secs(30);
    while updates.job.is_some() {
        assert!(Instant::now() < deadline, "the download never ended");
        if let Some(part) = updates.step() {
            return updates.hand_over(&part);
        }
        std::thread::sleep(Duration::from_millis(2));
    }
    false
}

fn body() -> Vec<u8> {
    (0..300_000u32).map(|i| (i % 251) as u8).collect()
}

#[test]
fn update_now_downloads_checks_hands_over_and_exits() {
    let bytes = body();
    let served = bytes.clone();
    let fixture = Fixture::start(move |path, port| match path {
        "/setup" => Reply::Redirect(format!("http://127.0.0.1:{port}/storage?sig=1")),
        _ => Reply::Body(served.clone()),
    });
    let installer = Installer::new("good");
    let mut updates = notice(
        Ok(asset_at(fixture.url("/setup"), &bytes)),
        Some(installer.steps(native(), local)),
    );
    updates.update_now();
    assert!(finish(&mut updates), "Nightjar exits for the installer");
    assert_eq!(installer.ran(), [bytes]);
    assert_eq!(fixture.hits(), ["/setup", "/storage?sig=1"]);
    assert_eq!(installer.parts(), 0);
    let attempt = self_update::take_attempt(&installer.marker()).expect("the next launch can tell");
    assert_eq!(attempt.version, "4.1.0");
}

fn refused(reply: Reply, asset: impl FnOnce(&Fixture) -> Asset) -> Failure {
    let fixture = Fixture::start(move |_, _| reply.clone());
    let installer = Installer::new("refused");
    let mut updates = notice(Ok(asset(&fixture)), Some(installer.steps(native(), local)));
    updates.update_now();
    assert!(!finish(&mut updates), "Nightjar stays open");
    assert!(installer.ran().is_empty(), "nothing ran");
    assert_eq!(installer.parts(), 0, "nothing stays behind");
    assert!(!installer.marker().exists());
    updates.failure.expect("the notice says why")
}

#[test]
fn a_tampered_download_never_runs() {
    let bytes = body();
    let mut tampered = bytes.clone();
    tampered[1000] ^= 1;
    assert_eq!(
        refused(Reply::Body(tampered), |f| asset_at(f.url("/setup"), &bytes)),
        Failure::Digest
    );
}

#[test]
fn a_truncated_download_never_runs() {
    let bytes = body();
    let half = bytes[..bytes.len() / 2].to_vec();
    let failure = refused(Reply::Short(bytes.len() as u64, half.clone()), |f| {
        asset_at(f.url("/setup"), &bytes)
    });
    assert!(
        matches!(failure, Failure::Size | Failure::Network(_)),
        "the connection ended early: {failure:?}"
    );
    assert_eq!(
        refused(Reply::Unsized(half), |f| asset_at(f.url("/setup"), &bytes)),
        Failure::Size,
        "no length to go by"
    );
}

#[test]
fn a_download_of_another_size_never_runs() {
    let bytes = body();
    let mut longer = bytes.clone();
    longer.push(0);
    assert_eq!(
        refused(Reply::Body(longer.clone()), |f| asset_at(
            f.url("/setup"),
            &bytes
        )),
        Failure::Size,
        "the length says so"
    );
    assert_eq!(
        refused(Reply::Unsized(longer), |f| asset_at(
            f.url("/setup"),
            &bytes
        )),
        Failure::Size,
        "the bytes say so"
    );
}

#[test]
fn a_redirect_to_another_host_is_refused_unvisited() {
    let bytes = body();
    for target in [
        "http://localhost:{port}/evil",
        "https://evil.example/evil",
        "https://127.0.0.1:{port}/evil",
    ] {
        let fixture = Fixture::start(move |path, port| match path {
            "/setup" => Reply::Redirect(target.replace("{port}", &port.to_string())),
            _ => Reply::Body(Vec::new()),
        });
        let installer = Installer::new("redirect");
        let mut updates = notice(
            Ok(asset_at(fixture.url("/setup"), &bytes)),
            Some(installer.steps(native(), local)),
        );
        updates.update_now();
        assert!(!finish(&mut updates));
        assert!(
            matches!(updates.failure, Some(Failure::Address(_))),
            "{target}: {:?}",
            updates.failure
        );
        assert_eq!(fixture.hits(), ["/setup"], "{target}");
        assert!(installer.ran().is_empty());
    }
}

#[test]
fn a_wrong_host_is_refused_before_connecting() {
    let bytes = body();
    let fixture = Fixture::start(|_, _| Reply::Body(Vec::new()));
    let installer = Installer::new("host");
    // With the real rule, the fixture's plain local address is itself a wrong host.
    let mut updates = notice(
        Ok(asset_at(fixture.url("/setup"), &bytes)),
        Some(installer.steps(native(), self_update::download_host)),
    );
    updates.update_now();
    assert!(!finish(&mut updates));
    assert_eq!(updates.failure, Some(Failure::Address("127.0.0.1".into())));
    assert!(fixture.hits().is_empty());
    assert!(installer.ran().is_empty());
}

#[test]
fn a_missing_digest_refuses_on_click_and_the_link_stays() {
    let installer = Installer::new("no-digest");
    let count = Arc::new(Counting::default());
    let mut updates = notice(
        Err(Failure::NoDigest),
        Some(installer.steps(count.clone(), local)),
    );
    updates.update_now();
    assert_eq!(updates.failure, Some(Failure::NoDigest));
    assert!(updates.job.is_none() && updates.step().is_none() && installer.ran().is_empty());
    assert_eq!(count.gets.load(Ordering::Relaxed), 0, "nothing is fetched");
    assert!(updates.found.is_some(), "the release link stays");
    assert!(Failure::NoDigest.is_final(), "and Update now goes");
    assert!(!failure_text(&Failure::NoDigest, "4.1.0").is_empty());
}

fn held_reply(bytes: &[u8]) -> (Reply, std::sync::mpsc::Sender<()>) {
    let (release, wait) = channel();
    let (first, rest) = bytes.split_at(bytes.len() / 3);
    (
        Reply::Hold(
            first.to_vec(),
            rest.to_vec(),
            Arc::new(Mutex::new(Some(wait))),
        ),
        release,
    )
}

fn wait_until(what: &str, mut done: impl FnMut() -> bool) {
    let deadline = Instant::now() + Duration::from_secs(30);
    while !done() {
        assert!(Instant::now() < deadline, "{what}");
        std::thread::sleep(Duration::from_millis(2));
    }
}

#[test]
fn a_server_that_goes_silent_fails_the_download() {
    let bytes = body();
    // Kept until the end: the reply never goes on.
    let (reply, _release) = held_reply(&bytes);
    let fixture = Fixture::start(move |_, _| reply.clone());
    let installer = Installer::new("silent");
    let net: Arc<dyn Transport> = Arc::new(Native::with_read_timeout(
        "Nightjar/test".into(),
        Duration::from_millis(300),
    ));
    let mut updates = notice(
        Ok(asset_at(fixture.url("/setup"), &bytes)),
        Some(installer.steps(net, local)),
    );
    updates.update_now();
    assert!(!finish(&mut updates), "Nightjar stays open");
    assert!(
        matches!(updates.failure, Some(Failure::Network(_))),
        "{:?}",
        updates.failure
    );
    assert_eq!(installer.parts(), 0);
    assert!(installer.ran().is_empty());
}

#[test]
fn cancel_stops_the_download_and_runs_nothing() {
    let bytes = body();
    let (reply, release) = held_reply(&bytes);
    let fixture = Fixture::start(move |_, _| reply.clone());
    let installer = Installer::new("cancel");
    let mut updates = notice(
        Ok(asset_at(fixture.url("/setup"), &bytes)),
        Some(installer.steps(native(), local)),
    );
    updates.update_now();
    let progress = updates.job.as_ref().unwrap().progress.clone();
    wait_until("no progress", || {
        progress.received.load(Ordering::Relaxed) > 0
    });
    updates.cancel();
    assert!(
        updates.job.is_none() && updates.failure.is_none(),
        "cancelling isn't a failure"
    );
    let _ = release.send(());
    installer.cancelled(&progress);
    for _ in 0..50 {
        assert!(updates.step().is_none());
        std::thread::sleep(Duration::from_millis(2));
    }
    assert!(installer.ran().is_empty());
    assert!(!installer.marker().exists());
    updates.update_now();
    assert!(updates.job.is_some(), "and it can start over");
    let progress = updates.job.as_ref().unwrap().progress.clone();
    updates.cancel();
    installer.cancelled(&progress);
}

#[test]
fn a_stream_starting_stops_the_download_and_nothing_runs() {
    let bytes = body();
    let (reply, release) = held_reply(&bytes);
    let fixture = Fixture::start(move |_, _| reply.clone());
    let installer = Installer::new("stream");
    let mut updates = notice(
        Ok(asset_at(fixture.url("/setup"), &bytes)),
        Some(installer.steps(native(), local)),
    );
    updates.update_now();
    let progress = updates.job.as_ref().unwrap().progress.clone();
    wait_until("no progress", || {
        progress.received.load(Ordering::Relaxed) > 0
    });
    updates.hold(true);
    assert!(updates.job.is_none(), "no download next to a stream");
    let _ = release.send(());
    installer.cancelled(&progress);
    assert!(updates.step().is_none());
    assert!(installer.ran().is_empty());
}

#[test]
fn update_now_does_nothing_during_a_stream() {
    let bytes = body();
    let count = Arc::new(Counting::default());
    let installer = Installer::new("streaming");
    let mut updates = notice(
        Ok(asset_at("http://127.0.0.1:1/setup".into(), &bytes)),
        Some(installer.steps(count.clone(), local)),
    );
    updates.hold(true);
    updates.update_now();
    assert!(updates.job.is_none());
    std::thread::sleep(Duration::from_millis(20));
    assert_eq!(count.gets.load(Ordering::Relaxed), 0);
    updates.hold(false);
    updates.update_now();
    assert!(updates.job.is_some(), "back on the launcher it works");
    let progress = updates.job.as_ref().unwrap().progress.clone();
    updates.cancel();
    installer.cancelled(&progress);
}

#[test]
fn a_finished_download_is_never_handed_over_once_a_stream_started() {
    let bytes = body();
    let served = bytes.clone();
    let fixture = Fixture::start(move |_, _| Reply::Body(served.clone()));
    let installer = Installer::new("finished");
    let mut updates = notice(
        Ok(asset_at(fixture.url("/setup"), &bytes)),
        Some(installer.steps(native(), local)),
    );
    updates.update_now();
    // The download may end before the stream's first pass of the main loop; step isn't called
    // until after that pass. The thread is done when only the job and this test hold this.
    let progress = updates.job.as_ref().unwrap().progress.clone();
    wait_until("the download never ended", || {
        Arc::strong_count(&progress) == 2
    });
    updates.hold(true);
    assert!(updates.step().is_none());
    installer.cancelled(&progress);
    assert!(installer.ran().is_empty());
}

#[test]
fn a_stream_in_another_process_stops_the_update() {
    static STREAMING: AtomicBool = AtomicBool::new(true);
    let bytes = body();
    let served = bytes.clone();
    let fixture = Fixture::start(move |_, _| Reply::Body(served.clone()));
    let installer = Installer::new("elsewhere");
    let mut steps = installer.steps(native(), local);
    steps.stream_elsewhere = || STREAMING.load(Ordering::SeqCst);
    let mut updates = notice(Ok(asset_at(fixture.url("/setup"), &bytes)), Some(steps));
    updates.update_now();
    assert_eq!(
        updates.failure,
        Some(Failure::StreamElsewhere),
        "it says why"
    );
    assert!(
        updates.job.is_none() && fixture.hits().is_empty(),
        "nothing is fetched"
    );
    assert!(
        !Failure::StreamElsewhere.is_final(),
        "Update now stays for after that stream"
    );
    // It starts during the download: the file goes and nothing runs.
    STREAMING.store(false, Ordering::SeqCst);
    updates.update_now();
    let progress = updates.job.as_ref().unwrap().progress.clone();
    wait_until("the download never ended", || {
        Arc::strong_count(&progress) == 2
    });
    STREAMING.store(true, Ordering::SeqCst);
    assert!(updates.step().is_none(), "Nightjar stays open");
    assert_eq!(updates.failure, Some(Failure::StreamElsewhere));
    assert!(installer.ran().is_empty() && !installer.marker().exists());
    assert_eq!(installer.parts(), 0);
}

#[test]
fn a_setup_already_running_stops_the_hand_over() {
    let bytes = body();
    let served = bytes.clone();
    let fixture = Fixture::start(move |_, _| Reply::Body(served.clone()));
    let installer = Installer::new("second-setup");
    let mut steps = installer.steps(native(), local);
    steps.setup_running = || true;
    let mut updates = notice(Ok(asset_at(fixture.url("/setup"), &bytes)), Some(steps));
    updates.update_now();
    assert!(!finish(&mut updates), "Nightjar stays open");
    assert!(
        matches!(updates.failure, Some(Failure::Apply(_))),
        "it says why: {:?}",
        updates.failure
    );
    assert!(
        !updates.failure.as_ref().unwrap().is_final(),
        "Update now stays for afterwards"
    );
    assert!(
        installer.ran().is_empty() && !installer.marker().exists(),
        "no second setup, no false alarm"
    );
    assert_eq!(installer.parts(), 0);
}

/// The next Nightjar can read its files as soon as it starts, while this one is still leaving.
#[test]
fn nothing_runs_before_the_caller_has_saved() {
    let bytes = body();
    let served = bytes.clone();
    let fixture = Fixture::start(move |_, _| Reply::Body(served.clone()));
    let installer = Installer::new("saves-first");
    let mut updates = notice(
        Ok(asset_at(fixture.url("/setup"), &bytes)),
        Some(installer.steps(native(), local)),
    );
    updates.update_now();
    let deadline = Instant::now() + Duration::from_secs(30);
    let part = loop {
        assert!(Instant::now() < deadline, "the download never ended");
        if let Some(part) = updates.step() {
            break part;
        }
        std::thread::sleep(Duration::from_millis(2));
    };
    assert!(
        installer.ran().is_empty() && !installer.marker().exists(),
        "the caller's turn to save"
    );
    assert_eq!(std::fs::read(&part).unwrap(), bytes);
    assert!(updates.hand_over(&part));
    assert_eq!(installer.ran(), [bytes]);
    assert!(installer.marker().exists());

    let launcher = include_str!("../app/launcher.rs");
    let frame = launcher
        .split("self.updates.step()")
        .nth(1)
        .expect("the main loop steps the update");
    let (saved, handed) = (
        frame.find("self.save_for_next_run()").unwrap(),
        frame.find("self.updates.hand_over(").unwrap(),
    );
    assert!(saved < handed, "the main loop saves first");
}

#[test]
fn a_hand_over_that_fails_after_the_save_stays_open_and_says_why() {
    let bytes = body();
    let served = bytes.clone();
    let fixture = Fixture::start(move |_, _| Reply::Body(served.clone()));
    let installer = Installer::new("late-failure");
    let mut steps = installer.steps(native(), local);
    steps.apply = Box::new(|_, _| Err(Failure::Restart("no".into())));
    let mut updates = notice(Ok(asset_at(fixture.url("/setup"), &bytes)), Some(steps));
    updates.update_now();
    assert!(!finish(&mut updates));
    assert_eq!(updates.failure, Some(Failure::Restart("no".into())));
}

#[cfg(windows)]
#[test]
fn a_stream_here_is_visible_from_other_processes() {
    let mut updates = Updates::default();
    updates.hold(true);
    assert!(self_update::mutex_exists(self_update::STREAM_MUTEX));
    updates.hold(true);
    assert!(updates.stream_mark.is_some(), "while it runs");
    updates.hold(false);
    assert!(updates.stream_mark.is_none(), "and not after");
}

/// Answers the release question and counts what it is asked.
#[derive(Default)]
struct Counting {
    gets: AtomicU64,
    answer: Mutex<String>,
}

impl Transport for Counting {
    fn get(&self, _: &Url, _: bool) -> Result<Response, String> {
        self.gets.fetch_add(1, Ordering::Relaxed);
        let body = self.answer.lock().unwrap().clone().into_bytes();
        Ok(Response {
            status: 200,
            location: None,
            length: None,
            body: Box::new(std::io::Cursor::new(body)),
        })
    }
}

fn frame(updates: &mut Updates, ctx: &egui::Context) {
    ctx.run_ui(egui::RawInput::default(), |ui| updates.show(ui.ctx()))
        .textures_delta
        .clear();
}

#[test]
fn drawing_the_notice_never_takes_the_answer_to_exit() {
    let bytes = body();
    let served = bytes.clone();
    let fixture = Fixture::start(move |_, _| Reply::Body(served.clone()));
    let installer = Installer::new("two-passes");
    let mut updates = notice(
        Ok(asset_at(fixture.url("/setup"), &bytes)),
        Some(installer.steps(native(), local)),
    );
    updates.update_now();
    let progress = updates.job.as_ref().unwrap().progress.clone();
    wait_until("the download never ended", || {
        Arc::strong_count(&progress) == 2
    });
    // egui runs a frame's closure a second time after request_discard.
    let ctx = egui::Context::default();
    frame(&mut updates, &ctx);
    frame(&mut updates, &ctx);
    assert!(installer.ran().is_empty(), "nothing happens while drawing");
    assert!(updates.step().is_some(), "the main loop gets the answer");
}

fn checked(
    copy: CopyKind,
    steps: impl FnOnce(Arc<dyn Transport>) -> Option<Steps>,
) -> (Updates, Arc<Counting>) {
    let count = Arc::new(Counting::default());
    let digest = format!(r#","digest":"{DIGEST}""#);
    *count.answer.lock().unwrap() =
        answer("v4.1.0", false, false, &setup_asset(&github_url(), &digest));
    let net: Arc<dyn Transport> = count.clone();
    let steps = steps(net.clone());
    let mut updates = Updates::begin(true, copy, net, steps, "4.0.0", || true, Arc::new(|| {}));
    wait_until("no answer", || {
        updates.step();
        updates.found.is_some()
    });
    (updates, count)
}

#[test]
fn the_notice_starts_nothing_without_the_click() {
    let installer = Installer::new("no-click");
    let ctx = egui::Context::default();
    let (mut updates, count) =
        checked(CopyKind::Installed, |net| Some(installer.steps(net, local)));
    for _ in 0..20 {
        frame(&mut updates, &ctx);
        assert!(updates.step().is_none());
    }
    assert!(updates.job.is_none());
    assert!(updates.found.as_ref().unwrap().asset.is_ok());
    assert_eq!(
        count.gets.load(Ordering::Relaxed),
        1,
        "only the release question"
    );
    assert!(installer.ran().is_empty());
}

#[test]
fn a_portable_copy_only_has_the_link() {
    let ctx = egui::Context::default();
    let (mut updates, count) = checked(CopyKind::Portable, |_| None);
    assert_eq!(
        updates.found.as_ref().unwrap().asset,
        Err(Failure::NoInstaller)
    );
    updates.update_now();
    for _ in 0..5 {
        frame(&mut updates, &ctx);
        assert!(updates.step().is_none());
    }
    assert!(updates.job.is_none() && updates.failure.is_none());
    assert_eq!(count.gets.load(Ordering::Relaxed), 1);
}

#[test]
fn a_setup_that_did_not_install_says_so_on_the_next_launch() {
    let installer = Installer::new("failed-setup");
    let attempt = Attempt {
        version: "4.1.0".into(),
        url: "https://github.com/RamazanKara/nightjar/releases/tag/v4.1.0".into(),
    };
    self_update::write_attempt(&installer.marker(), &attempt).unwrap();
    let count: Arc<dyn Transport> = Arc::new(Counting::default());
    let mut updates = Updates::begin(
        true,
        CopyKind::Installed,
        count.clone(),
        Some(installer.steps(count, local)),
        "4.0.0",
        || false,
        Arc::new(|| {}),
    );
    assert_eq!(updates.failure, Some(Failure::NotInstalled));
    assert_eq!(
        updates.found.as_ref().unwrap().url,
        attempt.url,
        "the link is there"
    );
    assert!(!installer.marker().exists(), "it says so once");
    updates.update_now();
    assert!(
        updates.job.is_none(),
        "nothing to download until the check answers"
    );
    frame(&mut updates, &egui::Context::default());
}

#[test]
fn a_failed_setup_is_reported_with_the_check_off_but_only_where_the_launcher_shows_it() {
    let installer = Installer::new("failed-setup-off");
    let attempt = Attempt {
        version: "4.1.0".into(),
        url: "https://github.com/RamazanKara/nightjar/releases/tag/v4.1.0".into(),
    };
    self_update::write_attempt(&installer.marker(), &attempt).unwrap();
    let count = Arc::new(Counting::default());
    let launch = |launcher| {
        let net: Arc<dyn Transport> = count.clone();
        Updates::begin_inner(
            false,
            false,
            launcher,
            CopyKind::Installed,
            net.clone(),
            Some(installer.steps(net, local)),
            "4.0.0",
            || true,
            Arc::new(|| {}),
            None,
        )
    };
    let streaming = launch(false);
    assert!(streaming.failure.is_none() && installer.marker().exists());
    let shown = launch(true);
    assert_eq!(shown.failure, Some(Failure::NotInstalled));
    assert_eq!(shown.found.unwrap().version, "4.1.0");
    assert!(!installer.marker().exists(), "it says so once");
    std::thread::sleep(Duration::from_millis(50));
    assert_eq!(count.gets.load(Ordering::Relaxed), 0, "no request");
}

/// The launch's check is up to 12 hours away after the one that found the update.
#[test]
fn update_now_after_a_failed_setup_asks_again_instead_of_repeating_the_failure() {
    let installer = Installer::new("retry-setup");
    let attempt = Attempt {
        version: "4.1.0".into(),
        url: "https://github.com/RamazanKara/nightjar/releases/tag/v4.1.0".into(),
    };
    self_update::write_attempt(&installer.marker(), &attempt).unwrap();
    let file = installer.dir.join("update-last-check.txt");
    write_last_check(&file, now_ms(), false);
    let count = Arc::new(Counting::default());
    let digest = format!(r#","digest":"{DIGEST}""#);
    *count.answer.lock().unwrap() =
        answer("v4.1.0", false, false, &setup_asset(&github_url(), &digest));
    let net: Arc<dyn Transport> = count.clone();
    let mut updates = Updates::begin_inner(
        true,
        false,
        true,
        CopyKind::Installed,
        net.clone(),
        Some(installer.steps(net, local)),
        "4.0.0",
        || true,
        Arc::new(|| {}),
        Some(file),
    );
    assert_eq!(updates.failure, Some(Failure::NotInstalled));
    // Its thread has ended: a click in the same millisecond would record a time after the launch's.
    wait_until("the launch's check did not end", || {
        let launch = updates.pending.as_ref().unwrap();
        matches!(launch.try_recv(), Err(TryRecvError::Disconnected))
    });
    assert_eq!(count.gets.load(Ordering::Relaxed), 0, "checked recently");
    updates.update_now();
    wait_until("the click asked nothing", || {
        updates.step();
        !updates.checking()
    });
    assert_eq!(count.gets.load(Ordering::Relaxed), 1);
    assert_eq!(updates.failure, None);
    assert!(
        updates.found.as_ref().unwrap().asset.is_ok(),
        "Update now has a download again"
    );
}

#[test]
fn a_setup_that_did_install_says_nothing() {
    for running in ["4.1.0", "4.2.0"] {
        let installer = Installer::new("good-setup");
        let attempt = Attempt {
            version: "4.1.0".into(),
            url: "https://github.com/RamazanKara/nightjar/releases/tag/v4.1.0".into(),
        };
        self_update::write_attempt(&installer.marker(), &attempt).unwrap();
        assert_eq!(
            failed_attempt(&installer.marker(), running),
            None,
            "{running}"
        );
        assert!(!installer.marker().exists());
    }
}

#[test]
fn the_appimage_flow_replaces_the_file_with_the_verified_download() {
    let bytes = body();
    let served = bytes.clone();
    let fixture = Fixture::start(move |_, _| Reply::Body(served.clone()));
    let dir = Arc::new(folder("appimage"));
    let target = dir.join("Nightjar.AppImage");
    std::fs::write(&target, b"old").unwrap();
    let started = Arc::new(AtomicBool::new(false));
    let (copy, flag) = (target.clone(), started.clone());
    let steps = Steps {
        net: Arc::new(Download {
            net: native(),
            _dir: dir.clone(),
        }),
        allow: local,
        dir: dir.to_path_buf(),
        own_dir: false,
        beside: None,
        marker: None,
        stream_elsewhere: || false,
        setup_running: || false,
        prepare: None,
        apply: Box::new(move |part, _| {
            self_update::replace_file(part, &copy).map_err(Failure::Apply)?;
            flag.store(true, Ordering::Relaxed);
            Ok(())
        }),
    };
    let mut updates = notice(Ok(asset_at(fixture.url("/image"), &bytes)), Some(steps));
    updates.update_now();
    assert!(finish(&mut updates));
    assert_eq!(std::fs::read(&target).unwrap(), bytes);
    assert!(started.load(Ordering::Relaxed));
    assert_eq!(
        std::fs::read_dir(&*dir).unwrap().count(),
        1,
        "only the new AppImage"
    );
}

/// A Mac's copy out of the disk image takes seconds, so the download's thread makes it.
#[test]
fn what_would_hold_the_launcher_up_is_done_before_it_gets_the_download() {
    let bytes = body();
    let served = bytes.clone();
    let fixture = Fixture::start(move |_, _| Reply::Body(served.clone()));
    let installer = Installer::new("prepared");
    let prepared = Arc::new(Mutex::new(Vec::new()));
    let seen = prepared.clone();
    let mut steps = installer.steps(native(), local);
    steps.prepare = Some(Arc::new(move |part, asset, cancel| {
        let thread = std::thread::current().name().map(str::to_owned);
        seen.lock().unwrap().push((
            thread,
            std::fs::read(part).unwrap().len() as u64 == asset.size,
            cancel.load(Ordering::SeqCst),
        ));
        Ok(())
    }));
    let mut updates = notice(Ok(asset_at(fixture.url("/image"), &bytes)), Some(steps));
    updates.update_now();
    assert!(finish(&mut updates));
    assert_eq!(
        *prepared.lock().unwrap(),
        [(Some("update-download".to_owned()), true, false)],
        "once, off the launcher's thread, with the whole file"
    );
    assert_eq!(installer.ran(), [bytes], "and then it is handed over");
}

#[test]
fn a_download_that_cannot_be_prepared_is_not_handed_over() {
    let bytes = body();
    let served = bytes.clone();
    let fixture = Fixture::start(move |_, _| Reply::Body(served.clone()));
    let installer = Installer::new("unprepared");
    let mut steps = installer.steps(native(), local);
    steps.prepare = Some(Arc::new(|part, _, _| {
        std::fs::remove_file(part).unwrap();
        Err(Failure::Apply("no bundle".into()))
    }));
    let mut updates = notice(Ok(asset_at(fixture.url("/image"), &bytes)), Some(steps));
    updates.update_now();
    assert!(!finish(&mut updates), "Nightjar stays open");
    assert_eq!(updates.failure, Some(Failure::Apply("no bundle".into())));
    assert!(installer.ran().is_empty() && installer.parts() == 0 && !installer.marker().exists());
}

#[test]
fn a_failed_hand_over_stays_open_and_says_why() {
    let bytes = body();
    let served = bytes.clone();
    let fixture = Fixture::start(move |_, _| Reply::Body(served.clone()));
    let installer = Installer::new("no-start");
    let mut steps = installer.steps(native(), local);
    steps.apply = Box::new(|part, _| {
        std::fs::remove_file(part).unwrap();
        Err(Failure::Apply("no".into()))
    });
    let mut updates = notice(Ok(asset_at(fixture.url("/setup"), &bytes)), Some(steps));
    updates.update_now();
    assert!(!finish(&mut updates));
    assert_eq!(updates.failure, Some(Failure::Apply("no".into())));
    assert!(
        !installer.marker().exists(),
        "no false alarm on the next launch"
    );
}

#[test]
fn every_failure_has_words() {
    for failure in [
        Failure::NoInstaller,
        Failure::NoDigest,
        Failure::Digest,
        Failure::Size,
        Failure::Address("x".into()),
        Failure::Network("x".into()),
        Failure::Apply("x".into()),
        Failure::Restart("x".into()),
        Failure::NotInstalled,
        Failure::StreamElsewhere,
    ] {
        assert!(!failure_text(&failure, "4.1.0").is_empty(), "{failure:?}");
    }
}

#[test]
fn a_skipped_version_is_not_offered_again_and_a_newer_one_is() {
    let dir = folder("skip");
    let file = dir.join("update-skipped.txt");
    let (mut updates, _) = checked(CopyKind::Portable, |_| None);
    updates.skip_file = Some(file.clone());
    updates.skip();
    assert!(updates.found.is_none(), "the notice goes");
    assert_eq!(std::fs::read_to_string(&file).unwrap(), "4.1.0");
    // The next launch finds the same release and keeps quiet about it.
    let count = Arc::new(Counting::default());
    *count.answer.lock().unwrap() = answer(
        "v4.1.0",
        false,
        false,
        &setup_asset(&github_url(), &format!(r#","digest":"{DIGEST}""#)),
    );
    let net: Arc<dyn Transport> = count.clone();
    let mut again = Updates::begin(
        true,
        CopyKind::Portable,
        net,
        None,
        "4.0.0",
        || true,
        Arc::new(|| {}),
    )
    .with_skip_file(file.clone());
    wait_until("no answer", || {
        again.step();
        again.pending.is_none()
    });
    assert!(again.found.is_none(), "a skipped version is not offered");
    // A newer one is.
    let count = Arc::new(Counting::default());
    *count.answer.lock().unwrap() = answer(
        "v4.2.0",
        false,
        false,
        &setup_asset(&github_url(), &format!(r#","digest":"{DIGEST}""#)),
    );
    let net: Arc<dyn Transport> = count.clone();
    let mut newer = Updates::begin(
        true,
        CopyKind::Portable,
        net,
        None,
        "4.0.0",
        || true,
        Arc::new(|| {}),
    )
    .with_skip_file(file);
    wait_until("no answer", || {
        newer.step();
        newer.found.is_some()
    });
    assert_eq!(newer.found.as_ref().unwrap().version, "4.2.0");
}

static ONLINE: AtomicBool = AtomicBool::new(false);

#[test]
fn a_launch_before_the_network_is_up_makes_one_attempt_and_leaves_it_to_the_next_launch() {
    let count = Arc::new(Counting::default());
    *count.answer.lock().unwrap() = answer(
        "v4.1.0",
        false,
        false,
        &setup_asset(&github_url(), &format!(r#","digest":"{DIGEST}""#)),
    );
    let net: Arc<dyn Transport> = count.clone();
    ONLINE.store(false, Ordering::SeqCst);
    let mut updates = Updates::begin(
        true,
        CopyKind::Portable,
        net,
        None,
        "4.0.0",
        || ONLINE.load(Ordering::SeqCst),
        Arc::new(|| {}),
    );
    // No busy-wait for the network: the one attempt is skipped offline, nothing is asked.
    std::thread::sleep(Duration::from_millis(200));
    assert!(updates.step().is_none() && updates.found.is_none());
    assert_eq!(
        count.gets.load(Ordering::Relaxed),
        0,
        "nothing asked while offline"
    );
    ONLINE.store(true, Ordering::SeqCst);
}

#[test]
fn an_automatic_check_inside_twelve_hours_asks_nothing_and_a_due_one_records_its_time() {
    let dir = folder("last-check");
    let file = dir.join("update-last-check.txt");
    let now = now_ms();
    std::fs::write(&file, now.to_string()).unwrap();
    let count = Arc::new(Counting::default());
    *count.answer.lock().unwrap() = answer(
        "v4.1.0",
        false,
        false,
        &setup_asset(&github_url(), &format!(r#","digest":"{DIGEST}""#)),
    );
    let net: Arc<dyn Transport> = count.clone();
    let mut updates = Updates::begin_inner(
        true,
        false,
        true,
        CopyKind::Portable,
        net.clone(),
        None,
        "4.0.0",
        || true,
        Arc::new(|| {}),
        Some(file.clone()),
    );
    std::thread::sleep(Duration::from_millis(200));
    assert!(updates.step().is_none() && updates.found.is_none());
    assert_eq!(
        count.gets.load(Ordering::Relaxed),
        0,
        "checked just now: nothing asked"
    );
    assert_eq!(
        read_last_check(&file, false),
        now,
        "the recorded time stands"
    );

    // Older than the interval: the check runs and records its own time.
    let old = now - nightjar_policy::update::CHECK_INTERVAL_MS - 1;
    std::fs::write(&file, old.to_string()).unwrap();
    let mut due = Updates::begin_inner(
        true,
        false,
        true,
        CopyKind::Portable,
        net,
        None,
        "4.0.0",
        || true,
        Arc::new(|| {}),
        Some(file.clone()),
    );
    wait_until("no due check", || {
        due.step();
        due.found.is_some()
    });
    assert_eq!(count.gets.load(Ordering::Relaxed), 1);
    assert!(
        read_last_check(&file, false) > old,
        "the due check recorded its time"
    );
}

#[test]
fn a_check_that_never_reached_github_does_not_count_for_the_next_launch() {
    struct Status(u16);
    impl Transport for Status {
        fn get(&self, _: &Url, _: bool) -> Result<Response, String> {
            if self.0 == 0 {
                return Err("no route".into());
            }
            Ok(Response {
                status: self.0,
                location: None,
                length: None,
                body: Box::new(std::io::Cursor::new(
                    answer("v4.0.0", false, false, "").into_bytes(),
                )),
            })
        }
    }
    let dir = folder("unreached-check");
    let file = dir.join("update-last-check.txt");
    let run = |status, online: fn() -> bool| {
        let net = Status(status);
        let copy = CopyKind::Portable;
        check(&net, &copy, false, "4.0.0", online, Some(&file)).is_ok()
    };
    // Offline, GitHub out of reach, and GitHub itself down.
    assert!(!run(200, || false));
    assert!(!run(0, || true));
    assert!(!run(503, || true));
    assert_eq!(read_last_check(&file, false), 0, "nothing was checked");
    // Asking too often: another launch soon after would only repeat it.
    assert!(!run(403, || true));
    assert!(read_last_check(&file, false) > 0);
    std::fs::remove_file(&file).unwrap();
    assert!(run(200, || true));
    assert!(read_last_check(&file, false) > 0);
}

#[test]
fn probe_tries_later_addresses_and_interleaves_families_when_first_fails() {
    use std::net::{Ipv4Addr, Ipv6Addr, SocketAddr, TcpListener};

    let live = TcpListener::bind("127.0.0.1:0").unwrap();
    let live_addr = live.local_addr().unwrap();

    // Bind and immediately drop a TCP listener so its port refuses connections quickly.
    let closed_v4 = {
        let sock = TcpListener::bind("127.0.0.1:0").unwrap();
        sock.local_addr().unwrap()
    };
    let unreach_v6_a = SocketAddr::new(Ipv6Addr::LOCALHOST.into(), 1);
    let unreach_v6_b = SocketAddr::new(Ipv6Addr::LOCALHOST.into(), 2);

    // First address(es) unreachable, live IPv4 address comes later: probe must still succeed,
    // and ordering interleaves IPv4 ahead of a second unreachable IPv6.
    let ordered = super::order_probe_addresses([unreach_v6_a, unreach_v6_b, closed_v4, live_addr]);
    assert_eq!(
        ordered,
        vec![unreach_v6_a, closed_v4, unreach_v6_b, live_addr]
    );
    assert!(super::any_address_reachable(
        [unreach_v6_a, unreach_v6_b, live_addr],
        Duration::from_millis(200),
    ));

    // When every address refuses, returns false.
    let all_closed = SocketAddr::new(Ipv4Addr::LOCALHOST.into(), closed_v4.port());
    assert!(!super::any_address_reachable(
        [unreach_v6_a, all_closed],
        Duration::from_millis(100),
    ));
}
