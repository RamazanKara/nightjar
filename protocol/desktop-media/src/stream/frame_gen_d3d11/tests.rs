//! The whole way on Windows' software renderer: pictures in, a predicted one out. The runs on real
//! cards are the ignored ones.

use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::mpsc::Receiver;
use std::sync::{Arc, Mutex};

use windows::Win32::Foundation::HMODULE;
use windows::Win32::Graphics::Direct3D::{D3D_DRIVER_TYPE_WARP, D3D_FEATURE_LEVEL_11_0};
use windows::Win32::Graphics::Dxgi::Common::*;

use nightjar_core::frame_gen::{TEST_HEIGHT, TEST_WIDTH, Vector, search_sizes, test_pictures};

use super::*;
use crate::motion_search::d3d11::{read, texture, upload, view};
use crate::stream::direct::{Direct, Output, Picture, Tone, Transfer};

pub(super) const SIZE: (u32, u32) = (512, 320);
/// How far the test's scene moves from picture to picture.
const V: Vector = [12.0, -6.0];

pub(super) fn software() -> ID3D11Device {
    let mut device = None;
    // SAFETY: a plain device of the software renderer, used on this thread.
    unsafe {
        D3D11CreateDevice(
            None,
            D3D_DRIVER_TYPE_WARP,
            HMODULE::default(),
            D3D11_CREATE_DEVICE_FLAG(0),
            Some(&[D3D_FEATURE_LEVEL_11_0]),
            D3D11_SDK_VERSION,
            Some(&mut device),
            None,
            None,
        )
        .unwrap();
    }
    device.unwrap()
}

/// The scene `periods` picture periods after the first: a window sliding over a larger picture.
pub(super) fn scene(periods: f32) -> Vec<u8> {
    let (_, large) = test_pictures();
    let left = (100.0 - V[0] * periods) as usize;
    let top = (20.0 - V[1] * periods) as usize;
    assert!(left + SIZE.0 as usize <= TEST_WIDTH && top + SIZE.1 as usize <= TEST_HEIGHT);
    (0..SIZE.1 as usize)
        .flat_map(|y| large[(top + y) * TEST_WIDTH + left..][..SIZE.0 as usize].to_vec())
        .collect()
}

/// `luma` as a decoder leaves it: NV12, in a texture larger than the picture, chroma grey.
pub(super) unsafe fn decoded(device: &ID3D11Device, luma: &[u8]) -> ID3D11Texture2D {
    let (w, h) = (SIZE.0 as usize, SIZE.1 as usize);
    let coded = h + 16;
    let mut bytes = vec![255u8; w * coded];
    bytes[..w * h].copy_from_slice(luma);
    bytes.extend(std::iter::repeat_n(128u8, w * coded / 2));
    // SAFETY: the caller's live device; the bytes are a whole NV12 picture.
    unsafe {
        let made = texture(
            device,
            (SIZE.0, coded as u32),
            DXGI_FORMAT_NV12,
            D3D11_BIND_SHADER_RESOURCE,
            D3D11_RESOURCE_MISC_FLAG(0),
        )
        .unwrap();
        device.GetImmediateContext().unwrap().UpdateSubresource(
            &made,
            0,
            None,
            bytes.as_ptr().cast(),
            SIZE.0,
            0,
        );
        made
    }
}

pub(super) fn picture(texture: &ID3D11Texture2D) -> Picture {
    Picture {
        texture: texture.as_raw(),
        slice: 0,
        size: SIZE,
        ten_bit: false,
        full_range: true,
        matrix: 1,
        transfer: Transfer::Sdr,
        centred_chroma: false,
    }
}

/// `picture` as the presenter draws it, its red channel (the luma of a grey picture).
unsafe fn drawn(device: &ID3D11Device, pass: &mut Direct, picture: &Picture) -> Vec<u8> {
    // SAFETY: the caller's live device and thread; the mapped rows hold `SIZE.0` texels.
    unsafe {
        let target = texture(
            device,
            SIZE,
            DXGI_FORMAT_R8G8B8A8_UNORM,
            D3D11_BIND_RENDER_TARGET,
            D3D11_RESOURCE_MISC_FLAG(0),
        )
        .unwrap();
        let mut seen = None;
        device
            .CreateRenderTargetView(&target, None, Some(&mut seen))
            .unwrap();
        let output = Output {
            linear: false,
            dither_8bit: false,
            color_scale: 1.0,
            headroom: 1.0,
        };
        let viewport = [0.0, 0.0, SIZE.0 as f32, SIZE.1 as f32];
        pass.draw(
            &seen.unwrap(),
            viewport,
            picture,
            output,
            Tone::default(),
            |f| f(),
        )
        .unwrap();
        let mut desc = D3D11_TEXTURE2D_DESC::default();
        target.GetDesc(&mut desc);
        desc.Usage = D3D11_USAGE_STAGING;
        desc.BindFlags = 0;
        desc.CPUAccessFlags = D3D11_CPU_ACCESS_READ.0 as u32;
        let mut staging = None;
        device
            .CreateTexture2D(&desc, None, Some(&mut staging))
            .unwrap();
        let staging = staging.unwrap();
        let context = device.GetImmediateContext().unwrap();
        context.CopyResource(&staging, &target);
        let mut mapped = D3D11_MAPPED_SUBRESOURCE::default();
        context
            .Map(&staging, 0, D3D11_MAP_READ, 0, Some(&mut mapped))
            .unwrap();
        let mut out = Vec::new();
        for y in 0..SIZE.1 {
            let row = mapped
                .pData
                .cast::<u8>()
                .add((y * mapped.RowPitch) as usize);
            out.extend((0..SIZE.0).map(|x| *row.add(x as usize * 4)));
        }
        context.Unmap(&staging, 0);
        out
    }
}

/// The mean difference well inside the picture: what comes in at the edges nobody can know.
fn apart(a: &[u8], b: &[u8]) -> f32 {
    let (mut sum, mut count) = (0u32, 0u32);
    for y in 48..SIZE.1 as usize - 48 {
        for x in 48..SIZE.0 as usize - 48 {
            let at = y * SIZE.0 as usize + x;
            sum += u32::from(a[at].abs_diff(b[at]));
            count += 1;
        }
    }
    sum as f32 / count as f32
}

/// Feeds `made` the scene's first `count` pictures, numbered from 0, and returns the last.
unsafe fn play(
    device: &ID3D11Device,
    pass: &mut Direct,
    made: &mut Engine,
    count: usize,
) -> ID3D11Texture2D {
    let mut newest = None;
    for n in 0..count {
        // SAFETY: the caller's live device and thread.
        unsafe {
            let texture = decoded(device, &scene(n as f32));
            let source = pass.luma(&picture(&texture), &mut |f| f()).unwrap();
            made.feed(n as u32, &source, false, &mut |f| f()).unwrap();
            newest = Some(texture);
        }
    }
    newest.unwrap()
}

#[test]
fn a_predicted_picture_is_nearer_the_truth_than_the_held_one() {
    let device = software();
    // SAFETY: the device is this thread's.
    unsafe {
        let mut pass = Direct::new(&device).unwrap();
        let mut made = Engine::new(&device, SIZE, Finder::Shader).unwrap();
        assert!(made.moved(0, 0.5).is_none(), "nothing was shown yet");
        let newest = play(&device, &mut pass, &mut made, 4);
        let grid = blocks(SIZE, BLOCK as u32);
        let vectors = read(&device, made.found(), grid).unwrap();
        let middle = vectors[(grid.1 / 2 * grid.0 + grid.0 / 2) as usize];
        assert!(
            (middle[0] - V[0]).abs() < 1.0 && (middle[1] - V[1]).abs() < 1.0,
            "{middle:?}"
        );

        let held = drawn(&device, &mut pass, &picture(&newest));
        assert!(
            apart(&held, &scene(3.0)) < 1.5,
            "a real picture is as it came"
        );
        let truth = scene(3.5);
        let before = apart(&held, &truth);
        pass.moved = made.moved(3, 0.5);
        assert!(pass.moved.is_some());
        let predicted = drawn(&device, &mut pass, &picture(&newest));
        let after = apart(&predicted, &truth);
        assert!(after < before * 0.3, "{after} against {before} held");

        // The next real picture is drawn as if nothing had been.
        pass.moved = made.moved(3, 0.0);
        assert!(pass.moved.is_none());
        assert_eq!(drawn(&device, &mut pass, &picture(&newest)), held);

        made.forget();
        assert!(made.moved(3, 0.5).is_none(), "a cut starts anew");
    }
}

/// A driver whose answer comes when the test lets it.
pub(super) struct Slow {
    vectors: ID3D11ShaderResourceView,
    fed: u32,
    pub answers: Arc<AtomicBool>,
    pub busy: Arc<AtomicBool>,
    /// It can tell its end, and the waker it got for that.
    pub tells: bool,
    pub waker: Arc<Mutex<Option<Waker>>>,
    /// So many repeats it was told of.
    pub again: Arc<AtomicU32>,
    /// It is only let go of once this says so.
    pub goes: Option<Receiver<()>>,
}

impl Drop for Slow {
    fn drop(&mut self) {
        if let Some(goes) = &self.goes {
            let _ = goes.recv();
        }
    }
}

impl Slow {
    /// It finds `V` everywhere.
    pub fn new(device: &ID3D11Device) -> Self {
        let grid = blocks(SIZE, BLOCK as u32);
        // `V` in half floats.
        let halves = vec![[0x4A00u16, 0xC600]; (grid.0 * grid.1) as usize];
        // SAFETY: the test's live device and thread; the halves are the whole texture.
        let vectors = unsafe {
            let found = texture(
                device,
                grid,
                DXGI_FORMAT_R16G16_FLOAT,
                D3D11_BIND_SHADER_RESOURCE,
                D3D11_RESOURCE_MISC_FLAG(0),
            )
            .unwrap();
            device.GetImmediateContext().unwrap().UpdateSubresource(
                &found,
                0,
                None,
                halves.as_ptr().cast(),
                grid.0 * 4,
                0,
            );
            view(device, &found).unwrap()
        };
        Self {
            vectors,
            fed: 0,
            answers: Arc::default(),
            busy: Arc::default(),
            tells: false,
            waker: Arc::default(),
            again: Arc::default(),
            goes: None,
        }
    }
}

impl DriverSearch for Slow {
    fn search(&self) -> Search {
        Search::Direct3D12
    }
    unsafe fn feed(&mut self, _: Luma<'_>) -> Result<Fed, String> {
        if self.busy.load(Ordering::Relaxed) {
            self.fed = 0;
            return Ok(Fed::Busy);
        }
        self.fed += 1;
        Ok(if self.fed == 1 {
            Fed::First
        } else {
            Fed::Searching
        })
    }
    fn vectors(&mut self) -> Result<Option<ID3D11ShaderResourceView>, String> {
        Ok(self
            .answers
            .load(Ordering::Relaxed)
            .then(|| self.vectors.clone()))
    }
    fn wake(&mut self, waker: Waker) -> Result<bool, String> {
        *self.waker.lock().unwrap() = Some(waker);
        Ok(self.tells)
    }
    fn again(&mut self) {
        self.again.fetch_add(1, Ordering::Relaxed);
    }
    fn forget(&mut self) {
        self.fed = 0;
    }
}

/// A whole patch tracks the next tile, so taking the middle of five still gives
/// the wrong answer. Away from the tiles the same disagreement must survive.
#[test]
fn a_repeated_pattern_keeps_its_motion_even_when_the_camera_vector_jumps() {
    let device = software();
    let driver = Slow::new(&device);
    driver.answers.store(true, Ordering::Relaxed);
    let grid = blocks(SIZE, BLOCK as u32);
    let mut vectors = vec![[0x4A00u16, 0xC600]; (grid.0 * grid.1) as usize];
    for x in [9, 25] {
        for y in 8..13 {
            for dx in x - 2..=x + 2 {
                // 76 instead of 12, one period too far.
                vectors[y * grid.0 as usize + dx][0] = 0x54C0;
            }
        }
    }
    // SAFETY: this test owns the context and supplies the whole vector texture.
    unsafe {
        let field = driver.vectors.GetResource().unwrap();
        device.GetImmediateContext().unwrap().UpdateSubresource(
            &field,
            0,
            None,
            vectors.as_ptr().cast(),
            grid.0 * 4,
            0,
        );
        let mut pass = Direct::new(&device).unwrap();
        let mut made = Engine::new(&device, SIZE, Finder::Driver(Box::new(driver))).unwrap();
        for n in 0..3 {
            let mut luma = vec![0; (SIZE.0 * SIZE.1) as usize];
            for row in luma.as_chunks_mut::<{ SIZE.0 as usize }>().0 {
                for (x, pixel) in row.iter_mut().enumerate() {
                    *pixel = if x < 256 {
                        ((x + 64 - n * 12) % 64 * 4) as u8
                    } else {
                        // This part really does move by 76, with a different period.
                        ((x - n * 76) % 83 * 3) as u8
                    };
                }
            }
            let texture = decoded(&device, &luma);
            let source = pass.luma(&picture(&texture), &mut |f| f()).unwrap();
            made.feed(n as u32, &source, false, &mut |f| f()).unwrap();
            if n == 0 {
                continue;
            }
            assert!(made.poll().unwrap());
            let filled = read(&device, &made.textures.filled[made.row.checked].read, grid).unwrap();
            let row = &filled[10 * grid.0 as usize..];
            assert_eq!(row[9], V);
            assert_eq!(row[25], [76.0, -6.0]);
            // Now even the majority has found the next tile.
            vectors.fill([0x54C0, 0xC600]);
            device.GetImmediateContext().unwrap().UpdateSubresource(
                &field,
                0,
                None,
                vectors.as_ptr().cast(),
                grid.0 * 4,
                0,
            );
        }
    }
}

#[test]
fn a_driver_that_is_late_leaves_the_picture_as_it_came() {
    let device = software();
    let driver = Slow::new(&device);
    let (answers, busy) = (Arc::clone(&driver.answers), Arc::clone(&driver.busy));
    // SAFETY: the device is this thread's.
    unsafe {
        let mut pass = Direct::new(&device).unwrap();
        let mut made = Engine::new(&device, SIZE, Finder::Driver(Box::new(driver))).unwrap();
        let newest = play(&device, &mut pass, &mut made, 4);
        assert!(
            !made.poll().unwrap() && made.moved(3, 0.5).is_none(),
            "no answer"
        );
        answers.store(true, Ordering::Relaxed);
        assert!(made.poll().unwrap(), "the answer is there");
        pass.moved = made.moved(3, 0.5);
        let truth = scene(3.5);
        let predicted = drawn(&device, &mut pass, &picture(&newest));
        assert!(apart(&predicted, &truth) < apart(&scene(3.0), &truth) * 0.3);

        // The driver is behind: that picture has no vectors, and the next one no pair.
        busy.store(true, Ordering::Relaxed);
        play(&device, &mut pass, &mut made, 1);
        assert!(!made.poll().unwrap() && made.moved(0, 0.5).is_none());
        busy.store(false, Ordering::Relaxed);
        play(&device, &mut pass, &mut made, 1);
        assert!(!made.poll().unwrap(), "one picture has no motion");
        play(&device, &mut pass, &mut made, 1);
        assert!(made.poll().unwrap());
    }
}

#[test]
fn the_ring_gives_the_oldest_again_and_goes_on_only_from_what_was_checked() {
    let mut row = Row::default();
    row.next(0);
    assert_eq!((row.luma(0), row.luma(3)), (row.newest, row.newest));
    row.next(1);
    assert!(!row.last && row.luma(1) != row.luma(0) && row.luma(3) == row.luma(1));
    row.check();
    row.next(2);
    assert!(row.last && !row.ready);
    row.next(3);
    assert!(!row.last, "the picture before was never checked");
    let all: std::collections::HashSet<_> = (0..LUMAS).map(|back| row.luma(back)).collect();
    assert_eq!(all.len(), LUMAS);
}

#[test]
fn a_repeat_gives_its_place_to_the_next_picture() {
    let mut row = Row::default();
    for number in 0..3 {
        row.next(number);
        if number > 0 {
            row.check();
        }
    }
    let (held, before) = (row.newest, row.luma(1));
    let vectors = row.checked;
    row.next(3);
    let repeat = row.newest;
    assert!(!row.again(3), "it was not compared yet");
    row.check();
    assert!(!row.again(2), "not the newest");
    assert!(row.again(3) && !row.again(3), "once");
    assert_eq!(row.motion(2), Some(vectors), "the held one still moves");
    assert!(row.motion(3).is_none(), "a repeat has none of its own");
    row.next(4);
    assert_eq!(row.newest, repeat);
    assert_eq!((row.luma(1), row.luma(2)), (held, before));
    assert!(row.last && row.checked == vectors, "its vectors are a hint");
    row.check();
    assert_eq!(row.motion(2), Some(vectors), "until the next is known");
    assert!(row.motion(4).is_some() && row.motion(3).is_none());
}

/// 30 fps in a stream of 60: every picture comes twice, and only the new ones have a motion.
#[test]
fn a_picture_sent_again_is_known_and_the_next_is_searched_from_the_last_new_one() {
    use nightjar_core::frame_gen::repeats::is_new;
    let device = software();
    // SAFETY: the device is this thread's.
    unsafe {
        let mut pass = Direct::new(&device).unwrap();
        let mut made = Engine::new(&device, SIZE, Finder::Shader).unwrap();
        for number in 0..8u32 {
            let texture = decoded(&device, &scene((number / 2) as f32));
            let source = pass.luma(&picture(&texture), &mut |f| f()).unwrap();
            made.feed(number, &source, false, &mut |f| f()).unwrap();
            if number == 0 {
                assert!(made.compared().is_none(), "nothing to compare it with");
                continue;
            }
            let begun = std::time::Instant::now();
            let (of, [differ, moved]) = loop {
                if let Some(said) = made.compared() {
                    break said;
                }
                assert!(begun.elapsed() < Duration::from_secs(20));
                std::thread::yield_now();
            };
            assert!(made.compared().is_none(), "said once");
            assert_eq!((of, is_new(differ, moved)), (number, number % 2 == 0));
            if number % 2 == 1 {
                made.again(number);
                assert!(made.moved(number, 0.5).is_none());
                assert_eq!(made.moved(number - 1, 0.5).is_some(), number > 1);
                continue;
            }
            let grid = blocks(SIZE, BLOCK as u32);
            let vectors = read(&device, made.found(), grid).unwrap();
            let middle = vectors[(grid.1 / 2 * grid.0 + grid.0 / 2) as usize];
            assert!(
                (middle[0] - V[0]).abs() < 1.0 && (middle[1] - V[1]).abs() < 1.0,
                "{number}: {middle:?}"
            );
        }
    }
}

#[test]
fn a_halved_picture_is_read_between_its_texels() {
    let device = software();
    // SAFETY: the device is this thread's.
    let (_, view) = unsafe { upload(&device, (16, 16), &[0; 256]) }.unwrap();
    let source = |picture, texture| Source {
        view: view.clone(),
        array: false,
        picture,
        texture,
        pick: [1.0, 0.0, 0.0, 0.0],
    };
    let whole = source((1920, 1080), (1920, 1088)).take((1920, 1080));
    assert_eq!((whole.taps, whole.part[1]), (1, 1080.0 / 1088.0));
    assert_eq!(
        source((3840, 2160), (3840, 2160)).take((1920, 1080)).taps,
        1
    );
    assert_eq!(source((5120, 1440), (5120, 1440)).take((1280, 360)).taps, 2);
}

/// What each card in this PC offers, whether it is right and how long a picture takes.
#[test]
#[ignore = "needs a GPU"]
fn this_pcs_searches() {
    use crate::motion_search::d3d11::tests::{Steps, on_hardware};
    let mut steps = Steps::new("trials");
    on_hardware(|device, name| {
        for size in [
            (1920, 1080),
            (1280, 720),
            (960, 540),
            (1280, 360),
            (540, 1200),
        ] {
            steps.say(format_args!("{name}: {size:?}: trying every search"));
            // SAFETY: a live device, used on this thread.
            let trials =
                unsafe { trial::try_at(&mut trial::SEARCHES.to_vec(), device, size, size) };
            for trial in &trials {
                steps.say(format_args!("{name}: {size:?}: {trial:?}"));
            }
            assert!(
                trials
                    .iter()
                    .any(|t| t.search == Search::Shader && t.right >= 0.85)
            );
        }
        // What a slow card goes down to: a search that is right at the first size is at the others too.
        let sizes = search_sizes(1920, 1080);
        let mut left = trial::SEARCHES.to_vec();
        let mut right = Vec::new();
        for &size in &sizes {
            steps.say(format_args!("{name}: {size:?} of {:?}", sizes[0]));
            // SAFETY: as above.
            let trials = unsafe { trial::try_at(&mut left, device, size, sizes[0]) };
            steps.say(format_args!("{name}: {size:?}: {trials:?}"));
            if size == sizes[0] {
                right.clone_from(&left);
            }
            assert_eq!(left, right, "{size:?}");
        }
        steps.say(format_args!("{name}: done"));
    });
}
