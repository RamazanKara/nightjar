//! The thread and what the two devices share, on Windows' software renderer with a stand-in for
//! the driver. What NVIDIA's library is told is tested against its rules in `super::super::tests`.

use std::sync::mpsc::TryRecvError;
use std::time::Instant;

use windows::Win32::Foundation::HMODULE;
use windows::Win32::Graphics::Direct3D::{D3D_DRIVER_TYPE_WARP, D3D_FEATURE_LEVEL_11_0};

use super::super::fake::{self, Fake};
use super::*;
use crate::motion_search::d3d11::finish;
use crate::motion_search::d3d11::tests::{known_motion, times};
use crate::motion_search::d3d11::{read, upload};

const SIZE: (u32, u32) = (64, 48);

fn software() -> ID3D11Device {
    let mut device = None;
    // SAFETY: a plain device of the software renderer.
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

/// What the stand-in saw: the grey of the newest and of the previous picture, and whether it was
/// allowed to go on from its last vectors.
type Seen = (u8, u8, bool);

/// The grey of a picture, read on the driver's device.
///
/// # Safety
/// `texture` is a live `R8_UNORM` texture, on the thread of its device's context.
unsafe fn grey(texture: &ID3D11Texture2D) -> u8 {
    // SAFETY: the caller's contract; the mapped row holds at least one texel.
    unsafe {
        let device = texture.GetDevice().unwrap();
        let mut desc = D3D11_TEXTURE2D_DESC::default();
        texture.GetDesc(&mut desc);
        desc.Usage = D3D11_USAGE_STAGING;
        desc.BindFlags = 0;
        desc.CPUAccessFlags = D3D11_CPU_ACCESS_READ.0 as u32;
        let mut staging = None;
        device
            .CreateTexture2D(&desc, None, Some(&mut staging))
            .unwrap();
        let staging = staging.unwrap();
        let context = device.GetImmediateContext().unwrap();
        context.CopyResource(&staging, texture);
        let mut mapped = D3D11_MAPPED_SUBRESOURCE::default();
        context
            .Map(&staging, 0, D3D11_MAP_READ, 0, Some(&mut mapped))
            .unwrap();
        let grey = *mapped.pData.cast::<u8>();
        context.Unmap(&staging, 0);
        grey
    }
}

/// A search whose driver says what it saw and answers 5 pixels right and 3 up everywhere, once
/// `gate` lets it. A closed gate fails the call.
fn flow(device: &ID3D11Device, seen: Sender<Seen>, gate: Receiver<()>) -> Result<Flow, String> {
    let load = move || {
        // It keeps nothing of Direct3D: it goes with its thread, where Windows forbids most calls.
        Fake::real(Box::new(move |newest, previous, vectors, hinted| {
            // SAFETY: the textures this thread registered, live as long as the session.
            unsafe {
                let [newest, previous, vectors] = [newest, previous, vectors].map(|texture| {
                    ID3D11Texture2D::from_raw_borrowed(&texture)
                        .unwrap()
                        .clone()
                });
                let greys = (grey(&newest), grey(&previous));
                seen.send((greys.0, greys.1, hinted)).unwrap();
                if gate.recv().is_err() {
                    return false;
                }
                let mut desc = D3D11_TEXTURE2D_DESC::default();
                vectors.GetDesc(&mut desc);
                // The driver's unit and direction: newest to previous, 1/32 pixels.
                let found = vec![[-5i16 * 32, 3 * 32]; (desc.Width * desc.Height) as usize];
                let device = vectors.GetDevice().unwrap();
                device.GetImmediateContext().unwrap().UpdateSubresource(
                    &vectors,
                    0,
                    None,
                    found.as_ptr().cast(),
                    desc.Width * 4,
                    0,
                );
            }
            true
        }));
        // SAFETY: the stand-in's own functions, on the thread that made it.
        unsafe { Api::load(fake::create_instance, Some(fake::max_version)) }
    };
    // SAFETY: live devices of the one software adapter, the second for nobody else.
    unsafe { Flow::with(device, software(), SIZE, load) }
}

fn give(device: &ID3D11Device, flow: &mut Flow, grey: u8) -> Result<Fed, String> {
    let bytes = vec![grey; (SIZE.0 * SIZE.1) as usize];
    // SAFETY: the device is this thread's.
    unsafe {
        let (texture, view) = &upload(device, SIZE, &bytes).unwrap();
        flow.feed(Luma { texture, view })
    }
}

#[test]
fn the_driver_sees_every_picture_on_its_own_device_and_never_holds_up_the_presenter() {
    let device = software();
    let ((seen, saw), (open, gate)) = (channel(), channel());
    let mut flow = flow(&device, seen, gate).unwrap();
    let (tell, woken) = channel();
    let tells = flow.wake(Arc::new(move || {
        let _ = tell.send(());
    }));
    assert!(tells.unwrap());

    assert_eq!(give(&device, &mut flow, 10), Ok(Fed::First));
    assert_eq!(give(&device, &mut flow, 20), Ok(Fed::Searching));
    assert_eq!(saw.recv().unwrap(), (20, 10, false));
    // The driver is inside its call. The presenter goes on, and leaves a picture out.
    assert!(flow.vectors().unwrap().is_none());
    assert!(woken.try_recv() == Err(TryRecvError::Empty));
    assert_eq!(give(&device, &mut flow, 30), Ok(Fed::Busy));
    open.send(()).unwrap();
    woken.recv_timeout(Duration::from_secs(20)).unwrap();
    assert!(flow.vectors().unwrap().is_none(), "nobody wants those");

    // It starts anew.
    assert_eq!(give(&device, &mut flow, 40), Ok(Fed::First));
    for (grey, expected) in [(50, (50, 40, false)), (60, (60, 50, true))] {
        open.send(()).unwrap();
        assert_eq!(give(&device, &mut flow, grey), Ok(Fed::Searching));
        assert_eq!(saw.recv().unwrap(), expected);
        let found = finish(&mut flow).unwrap();
        // SAFETY: the device is this thread's.
        let vectors = unsafe { read(&device, &found, (4, 3)) }.unwrap();
        assert!(vectors.iter().all(|v| *v == [5.0, -3.0]), "{vectors:?}");
        assert!(flow.vectors().unwrap().is_none(), "once");
    }

    // 60 was 50 again: the next is compared with 50, without the vectors in between.
    flow.again();
    open.send(()).unwrap();
    assert_eq!(give(&device, &mut flow, 70), Ok(Fed::Searching));
    assert_eq!(saw.recv().unwrap(), (70, 50, false));
}

#[test]
fn a_call_that_fails_is_said_with_its_reason() {
    let device = software();
    let ((seen, _saw), (open, gate)) = (channel(), channel::<()>());
    let mut flow = flow(&device, seen, gate).unwrap();
    drop(open);
    assert_eq!(give(&device, &mut flow, 10), Ok(Fed::First));
    assert_eq!(give(&device, &mut flow, 20), Ok(Fed::Searching));
    let error = finish(&mut flow).unwrap_err();
    assert!(error.contains("NvOFExecute"), "{error}");
    assert!(give(&device, &mut flow, 30).is_err());
}

/// A driver that hangs in its call must not take the presenting thread with it.
#[test]
fn letting_go_of_it_waits_for_nothing() {
    let device = software();
    let ((seen, saw), (open, gate)) = (channel(), channel());
    let mut flow = flow(&device, seen, gate).unwrap();
    give(&device, &mut flow, 10).unwrap();
    give(&device, &mut flow, 20).unwrap();
    saw.recv().unwrap();
    let begun = Instant::now();
    drop(flow);
    assert!(begun.elapsed() < Duration::from_secs(2));
    // The thread ends by itself once the call returns, and with it the stand-in.
    open.send(()).unwrap();
    assert!(saw.recv_timeout(Duration::from_secs(20)).is_err());
}

#[test]
fn a_driver_that_cannot_be_opened_says_why() {
    let device = software();
    // SAFETY: live devices of the one software adapter.
    let made = unsafe { Flow::with(&device, software(), SIZE, || Err("no such driver".into())) };
    assert_eq!(made.err().as_deref(), Some("no such driver"));
}

#[test]
fn a_pc_without_the_library_says_so() {
    if std::path::Path::new(r"C:\Windows\System32\nvofapi64.dll").exists() {
        return;
    }
    let device = software();
    // SAFETY: live devices of the one software adapter.
    let made = unsafe { Flow::with(&device, software(), SIZE, api) };
    let error = made.err().unwrap();
    assert!(error.contains("nvofapi64.dll"), "{error}");
    // SAFETY: a live device.
    let made = unsafe { Flow::new(&device, SIZE) };
    assert_eq!(made.err().as_deref(), Some("not an NVIDIA card"));
}

#[test]
fn a_driver_that_hangs_while_it_opens_is_given_up() {
    let device = software();
    let (open, gate) = channel::<()>();
    let load = move || {
        let _ = gate.recv();
        Err("too late".into())
    };
    // SAFETY: live devices of the one software adapter.
    let made = unsafe { Flow::with(&device, software(), SIZE, load) };
    let error = made.err().unwrap();
    assert!(error.contains("does not open optical flow"), "{error}");
    drop(open);
}

/// A removed device completes every fence with the largest value.
#[test]
fn a_lost_device_is_said() {
    let device = software();
    let ((seen, _saw), (_open, gate)) = (channel(), channel());
    let mut flow = flow(&device, seen, gate).unwrap();
    assert_eq!(give(&device, &mut flow, 10), Ok(Fed::First));
    // The thread's own signal first, which would take the value down again.
    let begun = Instant::now();
    // SAFETY: a live fence.
    while unsafe { flow.shared.found.GetCompletedValue() } < flow.last {
        assert!(begun.elapsed() < Duration::from_secs(20));
        std::thread::yield_now();
    }
    // SAFETY: this thread's context and a live fence.
    unsafe {
        flow.signal.Signal(&flow.shared.found, u64::MAX).unwrap();
        flow.signal.Flush();
    }
    let error = loop {
        match flow.done() {
            Err(why) => break why,
            Ok(_) => assert!(begun.elapsed() < Duration::from_secs(20)),
        }
        std::thread::yield_now();
    };
    assert!(error.contains("device is gone"), "{error}");
    assert!(give(&device, &mut flow, 20).is_err());
}

#[test]
#[ignore = "needs a GPU"]
fn this_driver_finds_the_known_motion() {
    // SAFETY: a live device, used on this thread.
    known_motion("nvof", |device, size| unsafe { Flow::new(device, size) });
}

#[test]
#[ignore = "needs a GPU"]
fn this_drivers_times() {
    // SAFETY: as above.
    times("nvof", |device, size| unsafe { Flow::new(device, size) });
}
