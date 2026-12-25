//! Motion search with `ID3D12VideoMotionEstimator`: the video encoder's own search, on its own
//! part of the graphics card, for any vendor whose driver offers it (Windows 10 2004 and later).
//!
//! Microsoft's description (DirectX-Specs, "D3D12 Motion Estimation") leaves the direction of the
//! vectors open. They are read as the encoder's: from the newest picture's block to where it was
//! in the reference, in quarter pixels. The self-test (`frame_gen::test_pictures`) is what
//! decides whether a driver means that.
//!
//! The pictures are NV12 textures of the presenter's Direct3D 11 device, opened here. Both
//! devices order their work with two shared fences: `drawn` says a picture's luma is in, `found`
//! that its vectors are out. The presenter only looks at `found`; it never queues a wait for it.

use std::mem::ManuallyDrop;
use std::time::Duration;

use windows::Win32::Foundation::{CloseHandle, WAIT_OBJECT_0};
use windows::Win32::Graphics::Direct3D::D3D_FEATURE_LEVEL_11_0;
use windows::Win32::Graphics::Direct3D11::*;
use windows::Win32::Graphics::Direct3D12::*;
use windows::Win32::Graphics::Dxgi::Common::*;
use windows::Win32::Graphics::Dxgi::IDXGIDevice;
use windows::Win32::Media::MediaFoundation::*;
use windows::Win32::System::Threading::{CreateEventW, WaitForSingleObject};
use windows::core::{Interface, PCWSTR};

use nightjar_core::frame_gen::{BLOCK, Search};

use super::d3d11::{
    DriverSearch, Luma, Passes, Waker, Wakes, fail, share, shared_fence, texture, view,
};
use super::{Fed, Reduce, Turn};

/// What a driver offers, from `CheckFeatureSupport`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Offer {
    pub blocks_8: bool,
    pub blocks_16: bool,
    pub quarter: bool,
    pub least: (u32, u32),
    pub most: (u32, u32),
}

impl Offer {
    /// The block edge to search `size` with, or why it cannot be searched. The contract's blocks
    /// are 16 pixels; smaller ones cost more and are reduced to them.
    pub fn block(&self, size: (u32, u32)) -> Result<u32, String> {
        if !self.quarter || !(self.blocks_8 || self.blocks_16) {
            return Err("the driver has no motion estimation".into());
        }
        let fits = |edge: u32, least: u32, most: u32| (least..=most).contains(&edge);
        if !fits(size.0, self.least.0, self.most.0) || !fits(size.1, self.least.1, self.most.1) {
            return Err(format!(
                "{}x{} is outside the driver's {}x{} to {}x{}",
                size.0, size.1, self.least.0, self.least.1, self.most.0, self.most.1
            ));
        }
        Ok(if self.blocks_16 { 16 } else { 8 })
    }
}

/// An interface pointer for an argument struct that only borrows it for the call.
///
/// # Safety
/// The result must not outlive `from`.
unsafe fn lent<T: Interface>(from: &T) -> ManuallyDrop<Option<T>> {
    // SAFETY: an interface is one pointer, and `Option` of it the same; `ManuallyDrop` keeps the
    // reference count as it is.
    unsafe { std::mem::transmute_copy(from) }
}

/// The device's motion estimation, asked in the format all drivers know.
///
/// # Safety
/// `video` is live.
unsafe fn offer(video: &ID3D12VideoDevice) -> Result<Offer, String> {
    let mut data = D3D12_FEATURE_DATA_VIDEO_MOTION_ESTIMATOR {
        InputFormat: DXGI_FORMAT_NV12,
        ..Default::default()
    };
    // SAFETY: the structure this feature is asked with, at its size.
    unsafe {
        video.CheckFeatureSupport(
            D3D12_FEATURE_VIDEO_MOTION_ESTIMATOR,
            (&raw mut data).cast(),
            std::mem::size_of_val(&data) as u32,
        )
    }
    .map_err(fail("asking for motion estimation"))?;
    Ok(Offer {
        blocks_8: data
            .BlockSizeFlags
            .contains(D3D12_VIDEO_MOTION_ESTIMATOR_SEARCH_BLOCK_SIZE_FLAG_8X8),
        blocks_16: data
            .BlockSizeFlags
            .contains(D3D12_VIDEO_MOTION_ESTIMATOR_SEARCH_BLOCK_SIZE_FLAG_16X16),
        quarter: data
            .PrecisionFlags
            .contains(D3D12_VIDEO_MOTION_ESTIMATOR_VECTOR_PRECISION_FLAG_QUARTER_PEL),
        least: (data.SizeRange.MinWidth, data.SizeRange.MinHeight),
        most: (data.SizeRange.MaxWidth, data.SizeRange.MaxHeight),
    })
}

/// A Direct3D 12 device on the adapter of `device`.
///
/// # Safety
/// `device` is live.
unsafe fn same_adapter(device: &ID3D11Device) -> Result<ID3D12Device, String> {
    // SAFETY: plain queries on a live device and an owned output.
    unsafe {
        let adapter = device
            .cast::<IDXGIDevice>()
            .and_then(|dxgi| dxgi.GetAdapter())
            .map_err(fail("the presenter's adapter"))?;
        let mut made = None;
        D3D12CreateDevice(&adapter, D3D_FEATURE_LEVEL_11_0, &mut made)
            .map_err(fail("D3D12CreateDevice"))?;
        made.ok_or_else(|| "no Direct3D 12 device".into())
    }
}

/// What the driver behind `device` offers.
///
/// # Safety
/// `device` is live.
pub unsafe fn ask(device: &ID3D11Device) -> Result<Offer, String> {
    // SAFETY: the caller's contract.
    unsafe {
        let video: ID3D12VideoDevice = same_adapter(device)?
            .cast()
            .map_err(fail("no Direct3D 12 video device"))?;
        offer(&video)
    }
}

/// One input picture: the presenter draws it, the estimator reads it.
struct Input {
    plane: ID3D11RenderTargetView,
    /// Until the first picture: only the luma is searched, the chroma turns grey then for good.
    chroma: Option<ID3D11RenderTargetView>,
    picture: ID3D12Resource,
    /// The estimator's own output for this picture, the next search's hint.
    heap: ID3D12VideoMotionVectorHeap,
}

pub struct Estimator {
    passes: Passes,
    signal: ID3D11DeviceContext4,
    drawn: ID3D11Fence,
    drawn_12: ID3D12Fence,
    found: ID3D12Fence,
    queue: ID3D12CommandQueue,
    allocator: ID3D12CommandAllocator,
    list: ID3D12VideoEncodeCommandList,
    estimator: ID3D12VideoMotionEstimator,
    inputs: [Input; 2],
    resolved: ID3D12Resource,
    resolved_view: ID3D11ShaderResourceView,
    size: (u32, u32),
    turn: Turn,
    /// The value both fences carry for the last search the card was given. One that failed before that
    /// has nothing to wait for.
    last: u64,
    /// A search was begun and its vectors were not handed over yet.
    waiting: bool,
    wakes: Option<Wakes>,
    device: ID3D12Device,
}

impl Estimator {
    /// For pictures of `picture`'s size on the presenter's device. Gives the presenter's context nothing
    /// to do, so a device that allows threads may be handed this on another one.
    ///
    /// # Safety
    /// `device` is live.
    pub unsafe fn new(device: &ID3D11Device, picture: (u32, u32)) -> Result<Self, String> {
        // AMD's driver gives wrong vectors for a width that ends within a block, and no error. The columns
        // past the picture stay as they were made.
        let size = (picture.0.next_multiple_of(BLOCK as u32), picture.1);
        // SAFETY: the caller's contract; outputs are owned, and shared handles close once opened.
        unsafe {
            let device_12 = same_adapter(device)?;
            let video: ID3D12VideoDevice1 = device_12
                .cast()
                .map_err(fail("no Direct3D 12 motion estimation in this Windows"))?;
            let block = offer(&video.cast().map_err(fail("ID3D12VideoDevice"))?)?.block(size)?;
            let block_size = if block == 16 {
                D3D12_VIDEO_MOTION_ESTIMATOR_SEARCH_BLOCK_SIZE_16X16
            } else {
                D3D12_VIDEO_MOTION_ESTIMATOR_SEARCH_BLOCK_SIZE_8X8
            };
            let range = D3D12_VIDEO_SIZE_RANGE {
                MaxWidth: size.0,
                MaxHeight: size.1,
                MinWidth: size.0,
                MinHeight: size.1,
            };
            let estimator: ID3D12VideoMotionEstimator = video
                .CreateVideoMotionEstimator(
                    &D3D12_VIDEO_MOTION_ESTIMATOR_DESC {
                        NodeMask: 0,
                        InputFormat: DXGI_FORMAT_NV12,
                        BlockSize: block_size,
                        Precision: D3D12_VIDEO_MOTION_ESTIMATOR_VECTOR_PRECISION_QUARTER_PEL,
                        SizeRange: range,
                    },
                    None::<&ID3D12ProtectedResourceSession>,
                )
                .map_err(fail("CreateVideoMotionEstimator"))?;

            let open = |made: &ID3D11Texture2D| -> Result<ID3D12Resource, String> {
                let handle = share(made)?;
                let mut opened = None;
                device_12
                    .OpenSharedHandle(handle.0, &mut opened)
                    .map_err(fail("opening a search texture"))?;
                opened.ok_or_else(|| "no shared texture".into())
            };
            let shared = D3D11_RESOURCE_MISC_SHARED | D3D11_RESOURCE_MISC_SHARED_NTHANDLE;
            let input = || -> Result<Input, String> {
                let made = texture(
                    device,
                    size,
                    DXGI_FORMAT_NV12,
                    D3D11_BIND_SHADER_RESOURCE | D3D11_BIND_RENDER_TARGET,
                    shared,
                )?;
                let target = |format| {
                    let mut target = None;
                    device
                        .CreateRenderTargetView(
                            &made,
                            Some(&D3D11_RENDER_TARGET_VIEW_DESC {
                                Format: format,
                                ViewDimension: D3D11_RTV_DIMENSION_TEXTURE2D,
                                ..Default::default()
                            }),
                            Some(&mut target),
                        )
                        .map_err(fail("a view of an NV12 plane"))?;
                    target.ok_or_else(|| "no plane view".to_string())
                };
                Ok(Input {
                    chroma: Some(target(DXGI_FORMAT_R8G8_UNORM)?),
                    plane: target(DXGI_FORMAT_R8_UNORM)?,
                    picture: open(&made)?,
                    heap: video
                        .CreateVideoMotionVectorHeap(
                            &D3D12_VIDEO_MOTION_VECTOR_HEAP_DESC {
                                NodeMask: 0,
                                InputFormat: DXGI_FORMAT_NV12,
                                BlockSize: block_size,
                                Precision:
                                    D3D12_VIDEO_MOTION_ESTIMATOR_VECTOR_PRECISION_QUARTER_PEL,
                                SizeRange: range,
                            },
                            None::<&ID3D12ProtectedResourceSession>,
                        )
                        .map_err(fail("CreateVideoMotionVectorHeap"))?,
                })
            };
            let inputs = [input()?, input()?];
            let reduce = Reduce::new(size, block, -0.25);
            let resolved = texture(
                device,
                (reduce.found[0], reduce.found[1]),
                DXGI_FORMAT_R16G16_SINT,
                D3D11_BIND_SHADER_RESOURCE | D3D11_BIND_RENDER_TARGET,
                shared,
            )?;
            let resolved_view = view(device, &resolved)?;

            let (drawn, handle) = shared_fence(device)?;
            let mut drawn_12 = None;
            device_12
                .OpenSharedHandle(handle.0, &mut drawn_12)
                .map_err(fail("opening the fence"))?;

            let queue: ID3D12CommandQueue = device_12
                .CreateCommandQueue(&D3D12_COMMAND_QUEUE_DESC {
                    Type: D3D12_COMMAND_LIST_TYPE_VIDEO_ENCODE,
                    ..Default::default()
                })
                .map_err(fail("the video encode queue"))?;
            let allocator: ID3D12CommandAllocator = device_12
                .CreateCommandAllocator(D3D12_COMMAND_LIST_TYPE_VIDEO_ENCODE)
                .map_err(fail("the command allocator"))?;
            let list: ID3D12VideoEncodeCommandList = device_12
                .CreateCommandList(
                    0,
                    D3D12_COMMAND_LIST_TYPE_VIDEO_ENCODE,
                    &allocator,
                    None::<&ID3D12PipelineState>,
                )
                .map_err(fail("the command list"))?;
            list.Close().map_err(fail("closing the command list"))?;
            let passes = Passes::new(device, picture, reduce)?;
            Ok(Self {
                signal: passes
                    .context()
                    .cast()
                    .map_err(fail("no fences in this Direct3D 11"))?,
                passes,
                drawn,
                drawn_12: drawn_12.ok_or("no fence")?,
                found: device_12
                    .CreateFence(0, D3D12_FENCE_FLAG_NONE)
                    .map_err(fail("the vectors' fence"))?,
                queue,
                allocator,
                list,
                estimator,
                inputs,
                resolved: open(&resolved)?,
                resolved_view,
                size,
                turn: Turn::default(),
                last: 0,
                waiting: false,
                wakes: None,
                device: device_12,
            })
        }
    }

    /// Whether the search last begun is over.
    fn done(&self) -> Result<bool, String> {
        // SAFETY: a live fence and device.
        let reached = unsafe { self.found.GetCompletedValue() };
        if reached == u64::MAX {
            // A removed device completes every fence.
            // SAFETY: as above.
            let why = unsafe { self.device.GetDeviceRemovedReason() };
            return Err(format!("the Direct3D 12 device is gone: {why:?}"));
        }
        Ok(reached >= self.last)
    }

    /// Records and submits the comparison of the two inputs, which both fences carry as `value`.
    ///
    /// # Safety
    /// The last search is over.
    unsafe fn compare(&mut self, value: u64) -> Result<(), String> {
        let newest = &self.inputs[self.turn.newest];
        let previous = &self.inputs[self.turn.next()];
        let step = |resource: &ID3D12Resource, before, after| D3D12_RESOURCE_BARRIER {
            Type: D3D12_RESOURCE_BARRIER_TYPE_TRANSITION,
            Flags: D3D12_RESOURCE_BARRIER_FLAG_NONE,
            Anonymous: D3D12_RESOURCE_BARRIER_0 {
                Transition: ManuallyDrop::new(D3D12_RESOURCE_TRANSITION_BARRIER {
                    // SAFETY: the barrier is used while `self` holds the resource.
                    pResource: unsafe { lent(resource) },
                    Subresource: D3D12_RESOURCE_BARRIER_ALL_SUBRESOURCES,
                    StateBefore: before,
                    StateAfter: after,
                }),
            },
        };
        let (rest, read, write) = (
            D3D12_RESOURCE_STATE_COMMON,
            D3D12_RESOURCE_STATE_VIDEO_ENCODE_READ,
            D3D12_RESOURCE_STATE_VIDEO_ENCODE_WRITE,
        );
        // SAFETY: the allocator's last list has finished, the arguments borrow what `self` holds,
        // and shared textures are back in COMMON at the end, as Direct3D 11 needs them.
        unsafe {
            self.allocator
                .Reset()
                .map_err(fail("resetting the allocator"))?;
            self.list
                .Reset(&self.allocator)
                .map_err(fail("resetting the command list"))?;
            self.list.ResourceBarrier(&[
                step(&newest.picture, rest, read),
                step(&previous.picture, rest, read),
                step(&self.resolved, rest, write),
            ]);
            self.list.EstimateMotion(
                &self.estimator,
                &D3D12_VIDEO_MOTION_ESTIMATOR_OUTPUT {
                    pMotionVectorHeap: lent(&newest.heap),
                },
                &D3D12_VIDEO_MOTION_ESTIMATOR_INPUT {
                    pInputTexture2D: lent(&newest.picture),
                    InputSubresourceIndex: 0,
                    pReferenceTexture2D: lent(&previous.picture),
                    ReferenceSubresourceIndex: 0,
                    pHintMotionVectorHeap: if self.turn.hinted() {
                        lent(&previous.heap)
                    } else {
                        ManuallyDrop::new(None)
                    },
                },
            );
            self.list.ResolveMotionVectorHeap(
                &D3D12_RESOLVE_VIDEO_MOTION_VECTOR_HEAP_OUTPUT {
                    pMotionVectorTexture2D: lent(&self.resolved),
                    MotionVectorCoordinate: Default::default(),
                },
                &D3D12_RESOLVE_VIDEO_MOTION_VECTOR_HEAP_INPUT {
                    pMotionVectorHeap: lent(&newest.heap),
                    PixelWidth: self.size.0,
                    PixelHeight: self.size.1,
                },
            );
            self.list.ResourceBarrier(&[
                step(&newest.picture, read, rest),
                step(&previous.picture, read, rest),
                step(&self.resolved, write, rest),
            ]);
            self.list
                .Close()
                .map_err(fail("the motion estimation commands"))?;
            let list = self.list.cast().map_err(fail("the command list"))?;
            self.queue
                .Wait(&self.drawn_12, value)
                .map_err(fail("waiting for the luma"))?;
            self.last = value;
            self.queue.ExecuteCommandLists(&[Some(list)]);
            self.queue
                .Signal(&self.found, self.last)
                .map_err(fail("signalling the vectors"))?;
            if let Some(wakes) = &self.wakes {
                self.found
                    .SetEventOnCompletion(self.last, wakes.event())
                    .map_err(fail("the event of the vectors"))?;
            }
            Ok(())
        }
    }
}

impl DriverSearch for Estimator {
    fn search(&self) -> Search {
        Search::Direct3D12
    }

    unsafe fn feed(&mut self, luma: Luma<'_>) -> Result<Fed, String> {
        if !self.done()? {
            self.turn.forget();
            self.waiting = false;
            return Ok(Fed::Busy);
        }
        let slot = self.turn.next();
        let value = self.last + 1;
        let grey = self.inputs[slot].chroma.take();
        // SAFETY: the caller's contract. The estimator is idle, so the slot is free.
        unsafe {
            if let Some(chroma) = &grey {
                self.passes
                    .context()
                    .ClearRenderTargetView(chroma, &[0.5; 4]);
            }
            self.passes.draw_luma(luma, &self.inputs[slot].plane)?;
            if !self.turn.taken() {
                self.waiting = false;
                return Ok(Fed::First);
            }
            self.signal
                .Signal(&self.drawn, value)
                .map_err(fail("signalling the luma"))?;
            // Without it the signal stays in the presenter's queue until its next present.
            self.signal.Flush();
            self.compare(value)?;
        }
        self.waiting = true;
        Ok(Fed::Searching)
    }

    fn vectors(&mut self) -> Result<Option<ID3D11ShaderResourceView>, String> {
        if !self.waiting || !self.done()? {
            return Ok(None);
        }
        self.waiting = false;
        // SAFETY: the estimator has finished with the texture, on this device and thread.
        unsafe { self.passes.reduce(&self.resolved_view) }.map(Some)
    }

    fn wake(&mut self, waker: Waker) -> Result<bool, String> {
        self.wakes = Some(Wakes::new(waker)?);
        Ok(true)
    }

    fn again(&mut self) {
        // Each picture has a heap of its own, so the hint is still there.
        self.turn.again();
    }

    fn forget(&mut self) {
        self.turn.forget();
        self.waiting = false;
    }
}

/// How long letting go of a search waits for the card.
const LETS_GO: Duration = Duration::from_secs(3);

/// Whether `fence` reaches `value` within `limit`.
fn reaches(fence: &ID3D12Fence, value: u64, limit: Duration) -> bool {
    // SAFETY: a live fence, and an event that stays open if the fence may still set it.
    unsafe {
        let Ok(event) = CreateEventW(None, true, false, PCWSTR::null()) else {
            return false;
        };
        let reached = fence.SetEventOnCompletion(value, event).is_ok()
            && WaitForSingleObject(event, limit.as_millis() as u32) == WAIT_OBJECT_0;
        if reached {
            let _ = CloseHandle(event);
        }
        reached
    }
}

impl Drop for Estimator {
    fn drop(&mut self) {
        // The queue must be idle before its resources go.
        if !matches!(self.done(), Ok(false)) || reaches(&self.found, self.last, LETS_GO) {
            return;
        }
        eprintln!(
            "nightjar: frame generation: a Direct3D 12 search does not end; its memory stays"
        );
        // The card may still use them.
        std::mem::forget((
            self.queue.clone(),
            self.allocator.clone(),
            self.list.clone(),
            self.estimator.clone(),
            self.resolved.clone(),
            (self.inputs.each_ref()).map(|input| (input.picture.clone(), input.heap.clone())),
            (self.drawn_12.clone(), self.found.clone()),
            self.device.clone(),
        ));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::motion_search::d3d11::tests::{known_motion, times};

    const ALL: Offer = Offer {
        blocks_8: true,
        blocks_16: true,
        quarter: true,
        least: (64, 64),
        most: (4096, 2304),
    };

    #[test]
    fn a_size_or_block_the_driver_lacks_is_refused_with_its_reason() {
        assert_eq!(ALL.block((1920, 1080)), Ok(16));
        let small = Offer {
            blocks_16: false,
            ..ALL
        };
        assert_eq!(small.block((1920, 1080)), Ok(8));
        for (offer, size, reason) in [
            (ALL, (32, 1080), "outside"),
            (ALL, (1080, 2400), "outside"),
            (
                Offer {
                    quarter: false,
                    ..ALL
                },
                (640, 384),
                "no motion estimation",
            ),
            (
                Offer {
                    blocks_8: false,
                    ..small
                },
                (640, 384),
                "no motion estimation",
            ),
        ] {
            let error = offer.block(size).unwrap_err();
            assert!(error.contains(reason), "{error}");
        }
    }

    /// # Safety
    /// `device` is live on this thread.
    unsafe fn make(device: &ID3D11Device, size: (u32, u32)) -> Result<Estimator, String> {
        // SAFETY: the caller's contract.
        unsafe {
            println!("{:?}", ask(device));
            Estimator::new(device, size)
        }
    }

    #[test]
    fn the_wait_for_the_card_has_an_end() {
        use windows::Win32::Graphics::Dxgi::{CreateDXGIFactory1, IDXGIAdapter, IDXGIFactory4};
        let mut device: Option<ID3D12Device> = None;
        // SAFETY: plain calls for Windows' software renderer; the fence is owned.
        let fence: ID3D12Fence = unsafe {
            let factory: IDXGIFactory4 = CreateDXGIFactory1().unwrap();
            let warp: IDXGIAdapter = factory.EnumWarpAdapter().unwrap();
            D3D12CreateDevice(&warp, D3D_FEATURE_LEVEL_11_0, &mut device).unwrap();
            (device.unwrap().CreateFence(0, D3D12_FENCE_FLAG_NONE)).unwrap()
        };
        assert!(!reaches(&fence, 1, Duration::from_millis(50)));
        // SAFETY: a live fence.
        unsafe { fence.Signal(1) }.unwrap();
        assert!(reaches(&fence, 1, Duration::from_secs(20)));
    }

    /// The card was given nothing, so letting go must not wait for it, and the reason is told.
    #[test]
    #[ignore = "needs a GPU"]
    fn a_comparison_that_fails_leaves_nothing_to_wait_for() {
        use crate::motion_search::d3d11::{tests::on_hardware, upload};
        on_hardware(|device, name| {
            let size = (1280, 720);
            // SAFETY: a live device, used on this thread.
            unsafe {
                let mut search = match make(device, size) {
                    Ok(search) => search,
                    Err(why) => return println!("{name}: no search: {why}"),
                };
                let grey = vec![128; (size.0 * size.1) as usize];
                let (texture, view) = &upload(device, size, &grey).unwrap();
                assert_eq!(search.feed(Luma { texture, view }), Ok(Fed::First));
                // Left open, the list keeps its allocator from being reset.
                search.list.Reset(&search.allocator).unwrap();
                let error = search.feed(Luma { texture, view }).unwrap_err();
                assert!(error.contains("resetting the allocator"), "{name}: {error}");
                let begun = std::time::Instant::now();
                assert_eq!(search.done(), Ok(true));
                drop(search);
                assert!(begun.elapsed() < Duration::from_secs(1), "{name}");
            }
        });
    }

    #[test]
    #[ignore = "needs a GPU"]
    fn this_driver_finds_the_known_motion() {
        // SAFETY: a live device, used on this thread.
        known_motion("d3d12", |device, size| unsafe { make(device, size) });
    }

    #[test]
    #[ignore = "needs a GPU"]
    fn this_drivers_times() {
        // SAFETY: as above.
        times("d3d12", |device, size| unsafe { make(device, size) });
    }
}
