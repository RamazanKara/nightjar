//! The passes and both searches on this machine's GPU. They run in the macOS job. A Mac in the cloud
//! has a stand-in GPU: right or wrong counts there, the times say little.

use super::super::super::frame_gen_vt::native::available;
use super::*;

const WIDTH: usize = 1280;
const HEIGHT: usize = 720;
const X420: u32 = u32::from_be_bytes(*b"x420");

/// A scene of soft spots, endless in every direction.
fn scene(x: i32, y: i32) -> u8 {
    let (x, y) = (x as f32, y as f32);
    let wave = (x * 0.071 + (y * 0.043).sin() * 3.0).sin()
        + (y * 0.083 + (x * 0.031).cos() * 2.0).sin()
        + (x * 0.27 - y * 0.19).sin() * 0.6
        + ((x * 0.11).sin() * (y * 0.13).cos()) * 1.2;
    (128.0 + wave * 26.0).clamp(16.0, 235.0) as u8
}

fn hud(x: usize, y: usize) -> bool {
    (64..320).contains(&x) && (600..664).contains(&y)
}

/// The scene `step` pictures into a pan of [12, -4] pixels a picture, with a HUD that stands still.
fn luma(step: f32) -> Vec<u8> {
    let (dx, dy) = ((12.0 * step) as i32, (-4.0 * step) as i32);
    (0..HEIGHT * WIDTH)
        .map(|i| {
            let (x, y) = (i % WIDTH, i / WIDTH);
            if hud(x, y) {
                // Strokes, as letters have.
                if (x / 6 + y / 9) % 2 == 0 { 235 } else { 30 }
            } else {
                scene(x as i32 - dx, y as i32 - dy)
            }
        })
        .collect()
}

fn picture(format: u32, luma: &[u8]) -> Picture {
    let made = Picture::new(format, (WIDTH as u32, HEIGHT as u32)).unwrap();
    let ten = format == X420;
    let wide = |bytes: Vec<u8>, row: usize, plane: u32| {
        // Ten bits sit in the high ones of two bytes.
        let mut bytes: Vec<u8> = if ten {
            bytes
                .iter()
                .flat_map(|b| (u16::from(*b) << 8).to_ne_bytes())
                .collect()
        } else {
            bytes
        };
        assert!(made.fill(plane, &mut bytes, if ten { row * 2 } else { row }));
    };
    wide(luma.to_vec(), WIDTH, 0);
    // The chroma goes with the scene: a ramp of its own luma.
    let chroma = (0..HEIGHT / 2 * WIDTH)
        .map(|i| luma[(i / WIDTH * 2) * WIDTH + (i % WIDTH) / 2 * 2])
        .collect();
    wide(chroma, WIDTH, 1);
    made
}

/// The mean difference of two pictures inside a margin, with or without the HUD's place.
fn differs(a: &[u8], b: &[u8], inside_hud: bool) -> f64 {
    let (mut sum, mut count) = (0u64, 0u64);
    for y in 40..HEIGHT - 40 {
        for x in 40..WIDTH - 40 {
            if hud(x, y) == inside_hud {
                sum += u64::from(a[y * WIDTH + x].abs_diff(b[y * WIDTH + x]));
                count += 1;
            }
        }
    }
    sum as f64 / count as f64
}

/// Five pictures of the pan through `search`, then the sixth predicted.
fn predicts_the_pan(engine: &mut Engine, search: Search, format: u32) {
    engine.use_search(search).unwrap();
    engine.restart();
    let mut last = None;
    for step in 0..5 {
        let shown = picture(format, &luma(step as f32));
        // SAFETY: live pictures of ours.
        unsafe { engine.picture_at(step + 1, shown.as_ptr()) };
        assert!(engine.settle(), "{} hangs", search.name());
        last = Some(shown);
    }
    assert_eq!(engine.failure(), None);
    let last = last.unwrap();
    // The one before stays, for the case that the newest turns out to show the same again.
    assert!(engine.knows(5) && engine.knows(4) && !engine.knows(3));
    // SAFETY: as above.
    let unknown = unsafe { engine.draw(3, last.as_ptr(), 0.5) };
    assert!(
        unknown.unwrap().is_none(),
        "an older picture's motion is not known"
    );
    let held = luma(4.0);
    for phase in [0.5, 1.0] {
        let ten = format == X420;
        let read = |picture: &Picture, plane| {
            let row = if ten { WIDTH * 2 } else { WIDTH };
            let bytes = picture.read(plane, row, HEIGHT >> plane).unwrap();
            if ten {
                bytes.as_chunks::<2>().0.iter().map(|b| b[1]).collect()
            } else {
                bytes
            }
        };
        // SAFETY: as above.
        let drawn = unsafe { engine.draw(5, last.as_ptr(), phase) };
        let raw: *const Picture = drawn.unwrap().expect("known motion");
        assert!(engine.settle());
        // SAFETY: the engine keeps its pictures, and nothing is drawn into this one before it is read.
        let drawn: Vec<u8> = read(unsafe { &*raw }, 0);
        let truth = luma(4.0 + phase);
        let (moved, still) = (
            differs(&drawn, &truth, false),
            differs(&held, &truth, false),
        );
        let hud = differs(&drawn, &truth, true);
        eprintln!(
            "nightjar: frame generation: {} in {} at {phase}: {moved:.2} off the true picture, {still:.2} when held, HUD {hud:.2}; search {:.2} ms, draw {:.2} ms",
            search.name(),
            vt::format_name(format),
            engine.took().search.as_secs_f64() * 1e3,
            engine.took().draw.as_secs_f64() * 1e3,
        );
        assert!(moved < still * 0.35, "the scene is not where it goes");
        assert!(hud < 1.0, "the HUD moved: {hud}");
        // The chroma went the same way.
        // SAFETY: as above.
        let chroma: Vec<u8> = read(unsafe { &*raw }, 1);
        let (mut near, mut count) = (0u64, 0u64);
        for y in 30..HEIGHT / 2 - 80 {
            for x in 30..WIDTH / 2 - 30 {
                near += u64::from(chroma[y * WIDTH + x * 2].abs_diff(truth[y * 2 * WIDTH + x * 2]));
                count += 1;
            }
        }
        let chroma = near as f64 / count as f64;
        assert!(chroma < still * 0.5, "the colours stayed behind: {chroma}");
    }
}

#[test]
fn the_shader_search_finds_the_known_motion() {
    for (width, height) in [(640, 384), (1920, 1080), (3840, 2160)] {
        let mut engine = Engine::new(Screen::own().unwrap(), width, height).unwrap();
        let trial = engine.try_search(Search::Shader).unwrap();
        eprintln!(
            "nightjar: frame generation: shader for {width}x{height}: {:.1} % right, {:.2} ms",
            trial.right * 100.0,
            trial.took.as_secs_f64() * 1e3
        );
        assert!(
            trial.right >= nightjar_core::frame_gen::MIN_RIGHT,
            "{trial:?}"
        );
    }
}

/// Each on the pictures the luma pass made smaller, and back at the first after them.
#[test]
fn the_shader_search_finds_the_known_motion_at_the_smaller_sizes_too() {
    let mut engine = Engine::new(Screen::own().unwrap(), 1920, 1080).unwrap();
    let sizes = Plan::sizes(1920, 1080);
    assert!(sizes.len() > 1);
    for plan in sizes.iter().chain(&sizes[..1]) {
        engine.search_at(*plan).unwrap();
        let trial = engine.try_search(Search::Shader).unwrap();
        eprintln!(
            "nightjar: frame generation: shader at {:?}: {:.1} % right, {:.2} ms",
            plan.size,
            trial.right * 100.0,
            trial.took.as_secs_f64() * 1e3
        );
        assert_eq!(trial.size, plan.size);
        assert!(
            trial.right >= nightjar_core::frame_gen::MIN_RIGHT,
            "{trial:?}"
        );
    }
}

/// A screen nothing is fast enough for gets every size tried, and the engine stays usable.
#[test]
fn with_no_time_every_size_is_tried() {
    let (engine, trials) = prepare(
        Screen::own().unwrap(),
        (1920, 1080),
        Duration::ZERO,
        Method::Own,
    )
    .unwrap();
    let own: Vec<_> = (trials.iter())
        .filter(|t| t.search == Search::Shader)
        .map(|t| t.size)
        .collect();
    let all: Vec<_> = (Plan::sizes(1920, 1080).iter()).map(|p| p.size).collect();
    assert_eq!(own, all);
    assert_eq!(Some(engine.plan.size), all.last().copied());
}

/// Check both Mac runners independently of the bridge, so a missing search on 26 fails too.
#[cfg(target_os = "macos")]
#[test]
fn video_toolbox_motion_estimation_starts_with_macos_26() {
    let version = std::process::Command::new("/usr/bin/sw_vers")
        .arg("-productVersion")
        .output()
        .unwrap();
    assert!(version.status.success());
    let product = String::from_utf8(version.stdout).unwrap();
    let (major, _) = product.split_once('.').unwrap();
    assert_eq!(
        available(),
        major.parse::<u32>().unwrap() >= 26,
        "{product}"
    );
}

/// Apple documents neither sign nor unit: what this prints is what there is to know. A system with
/// the search has to answer it in a way that passes, the cloud Mac's too.
#[test]
fn video_toolboxs_search_finds_the_known_motion_where_there_is_one() {
    if !available() {
        eprintln!("nightjar: frame generation: VideoToolbox: not in this system");
        return;
    }
    for (width, height) in [(640, 384), (1920, 1080)] {
        let mut engine = Engine::new(Screen::own().unwrap(), width, height).unwrap();
        let trial = engine.try_search(Search::VideoToolbox).unwrap();
        eprintln!(
            "nightjar: frame generation: VideoToolbox for {width}x{height}: {:.1} % right, {:.2} ms",
            trial.right * 100.0,
            trial.took.as_secs_f64() * 1e3
        );
        assert!(
            trial.right >= nightjar_core::frame_gen::MIN_RIGHT,
            "{trial:?}"
        );
    }
}

#[test]
fn a_pan_is_predicted_in_eight_and_ten_bits_and_the_hud_stays() {
    // Slow is fine here: the first size does.
    let (mut engine, trials) = prepare(
        Screen::own().unwrap(),
        (WIDTH as u32, HEIGHT as u32),
        Duration::from_secs(10),
        // Tries every search there is.
        Method::Chip,
    )
    .unwrap();
    let mut passed = Vec::new();
    for trial in trials {
        assert_eq!(trial.size, (WIDTH as u32, HEIGHT as u32));
        if trial.right >= nightjar_core::frame_gen::MIN_RIGHT {
            predicts_the_pan(&mut engine, trial.search, NV12);
            predicts_the_pan(&mut engine, trial.search, X420);
            passed.push(trial.search);
        }
    }
    assert!(passed.contains(&Search::Shader), "{passed:?}");
    assert_eq!(passed.contains(&Search::VideoToolbox), available());
}

#[test]
fn only_the_chips_own_asks_video_toolbox() {
    for (method, asks) in [(Method::Automatic, false), (Method::Chip, available())] {
        let size = (WIDTH as u32, HEIGHT as u32);
        let screen = Screen::own().unwrap();
        let (engine, trials) = prepare(screen, size, Duration::from_secs(10), method).unwrap();
        let asked = trials.iter().any(|t| t.search == Search::VideoToolbox);
        assert_eq!(asked, asks, "{method:?}");
        assert_eq!(engine.video_toolbox.is_some(), asks, "{method:?}");
    }
}

/// 30 fps in a stream of 60: each picture comes twice. The second is known for the same again, the first
/// one's motion stays, and the next new picture is searched against it.
#[test]
fn a_picture_that_is_sent_again_keeps_the_motion() {
    use nightjar_core::frame_gen::repeats::is_new;
    let mut engine = Engine::new(Screen::own().unwrap(), WIDTH as u32, HEIGHT as u32).unwrap();
    for step in 0..5u32 {
        let (number, of_it) = (step * 2 + 1, luma(step as f32));
        let shown = picture(NV12, &of_it);
        for number in [number, number + 1] {
            // SAFETY: live pictures of ours.
            assert!(unsafe { engine.picture_at(number, shown.as_ptr()) });
            assert!(engine.settle());
            assert_eq!(engine.failure(), None);
            let Poll::Ready(said) = engine.compared(number) else {
                panic!("still busy after settling");
            };
            eprintln!("nightjar: frame generation: picture {number} compared: {said:?}");
            if number == 1 {
                assert_eq!(said, None, "there is none before it");
                continue;
            }
            let [differ, moved] = said.unwrap();
            assert_eq!(is_new(differ, moved), number % 2 == 1, "picture {number}");
            if number % 2 == 0 {
                engine.again(number);
                assert!(!engine.knows(number));
            }
        }
        if step == 0 {
            continue;
        }
        assert!(
            engine.knows(number),
            "the repeat took the motion of {number}"
        );
        // SAFETY: as above.
        let drawn = unsafe { engine.draw(number, shown.as_ptr(), 0.5) };
        let raw: *const Picture = drawn.unwrap().expect("known motion");
        assert!(engine.settle());
        // SAFETY: the engine keeps its pictures, and nothing is drawn into this one before it is read.
        let drawn = unsafe { &*raw }.read(0, WIDTH, HEIGHT).unwrap();
        let truth = luma(step as f32 + 0.5);
        let (moved, still) = (
            differs(&drawn, &truth, false),
            differs(&of_it, &truth, false),
        );
        assert!(moved < still * 0.35, "picture {number}: {moved} of {still}");
    }
}

#[test]
fn a_picture_of_another_kind_is_refused_with_a_reason() {
    let mut engine = Engine::new(Screen::own().unwrap(), 640, 384).unwrap();
    let bgra = Picture::new(u32::from_be_bytes(*b"BGRA"), (640, 384)).unwrap();
    // SAFETY: a live picture of ours.
    assert!(unsafe { describe(bgra.as_ptr()) }.is_none());
    // SAFETY: as above.
    unsafe {
        engine.picture_at(1, bgra.as_ptr());
        assert!(engine.settle());
        assert!(engine.failure().is_some());
        assert!(engine.draw(1, bgra.as_ptr(), 0.5).is_err());
    }
}
