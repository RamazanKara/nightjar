//! When the chip has finished a picture. The hardware decoders hand a picture on as soon as the
//! chip has the job, so their own call says how long that took, not how long the decoding does.
//! A [`Finish`] waits for the fence or timeline value the decoding signals, away from the threads
//! the picture runs through, and holds neither the picture nor its image.

use std::time::Duration;

use super::{Frame, Picture, VideoDecoder};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Finished {
    Yes,
    /// Not within the time given.
    NotYet,
    /// The device is gone or the wait failed: this picture's end will never be known.
    Unknown,
}

pub trait Finish: Send {
    /// Waits on the calling thread, for `limit` at most.
    fn wait(&self, limit: Duration) -> Finished;
}

/// A D3D11 fence and the value signalled behind the decoding: FFmpeg's D3D11VA behind its copy for
/// the renderer (`DecodeBridge::export`), or PyroWave's planes.
#[cfg(windows)]
pub(super) struct D3d11Finish {
    pub(super) fence: windows::Win32::Graphics::Direct3D11::ID3D11Fence,
    pub(super) value: u64,
}

#[cfg(windows)]
impl Finish for D3d11Finish {
    fn wait(&self, limit: Duration) -> Finished {
        use windows::Win32::System::Threading::WaitForSingleObject;
        // A lost device completes every fence at `u64::MAX`.
        let reached = |completed: u64| match completed {
            u64::MAX => Some(Finished::Unknown),
            completed if completed >= self.value => Some(Finished::Yes),
            _ => None,
        };
        // SAFETY: a live fence, which any thread may read; the event is ours and closed once.
        unsafe {
            if let Some(answer) = reached(self.fence.GetCompletedValue()) {
                return answer;
            }
            let Some(event) = fence_event::take() else {
                return Finished::Unknown;
            };
            let handle = fence_event::handle(&event);
            if self.fence.SetEventOnCompletion(self.value, handle).is_err() {
                return Finished::Unknown;
            }
            fence_event::finish(
                event,
                WaitForSingleObject(handle, limit.as_millis().min(1000) as u32),
            );
            reached(self.fence.GetCompletedValue()).unwrap_or(Finished::NotYet)
        }
    }
}

/// PyroWave's planes on the renderer's Vulkan device and the value their decode signals.
// Linux and macOS (unix): PyroWave's Vulkan images.
#[cfg(unix)]
struct PlanesFinish {
    images: std::sync::Arc<crate::stream::pyrowave_sdk::zero_copy::SharedImages>,
    value: u64,
}

// Linux and macOS (unix): PyroWave's Vulkan images.
#[cfg(unix)]
impl Finish for PlanesFinish {
    fn wait(&self, limit: Duration) -> Finished {
        self.images.wait_decoded(self.value, limit)
    }
}

/// Finds the end of an FFmpeg decoder's pictures. FFmpeg's other decoders (VAAPI, NVDEC, V4L2,
/// VideoToolbox, software) and D3D11VA on the renderer's own device give none: the first ones wait
/// for the picture themselves.
#[derive(Default)]
pub struct FrameEnds {
    /// The renderer's device, for the pictures of FFmpeg's Vulkan video.
    #[cfg(target_os = "linux")]
    vulkan: Option<crate::vulkan_video::FinishDevice>,
}

impl FrameEnds {
    /// The renderer whose device `decoder` decodes on outlives this and every end it finds.
    pub fn of(decoder: &VideoDecoder) -> Self {
        #[cfg(not(target_os = "linux"))]
        let _ = decoder;
        Self {
            #[cfg(target_os = "linux")]
            vulkan: match decoder.hardware {
                super::Hardware::Vulkan(gpu) => {
                    // SAFETY: the renderer's live device, which outlives its decoders.
                    let device = unsafe { crate::vulkan_video::FinishDevice::of(gpu.cast()) };
                    if let Err(error) = &device {
                        eprintln!("nightjar: the chip's decode time is not measured: {error}");
                    }
                    device.ok()
                }
                _ => None,
            },
        }
    }

    /// The end of a picture the decoder just made and nothing has used yet.
    pub fn finish(&self, frame: &Frame) -> Option<Box<dyn Finish>> {
        #[cfg(target_os = "linux")]
        {
            self.vulkan.as_ref()?.finish(frame)
        }
        #[cfg(windows)]
        {
            Some(Box::new(frame.shared.as_ref()?.finish()))
        }
        #[cfg(not(any(target_os = "linux", windows)))]
        {
            let _ = frame;
            None
        }
    }
}

impl Picture {
    /// What says when the chip has finished this picture of a built-in decoder, where that did not
    /// wait for it. FFmpeg's have theirs in [`FrameEnds`].
    pub fn finish(&self) -> Option<Box<dyn Finish>> {
        match self {
            Self::VkVideo { lease, .. } => lease.finish(),
            #[cfg(windows)]
            Self::D3d12Video { lease, .. } => Some(lease.finish()),
            #[cfg(windows)]
            Self::GpuPlanes { lease, fence_value } => Some(Box::new(D3d11Finish {
                fence: lease.planes().decode_fence().clone(),
                value: *fence_value,
            })),
            // Linux and macOS (unix): planes read back to memory have value 0, the decoder waited.
            #[cfg(unix)]
            Self::GpuPlanes { lease, fence_value } if *fence_value > 0 => {
                let images = lease.planes().images()?.clone();
                Some(Box::new(PlanesFinish {
                    images,
                    value: *fence_value,
                }))
            }
            _ => None,
        }
    }
}

#[cfg(windows)]
mod fence_event {
    use std::cell::Cell;
    use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
    use windows::Win32::Foundation::{HANDLE, WAIT_EVENT, WAIT_OBJECT_0};
    use windows::Win32::System::Threading::CreateEventW;

    thread_local! {
        static EVENT: Cell<Option<OwnedHandle>> = const { Cell::new(None) };
    }

    pub(super) fn take() -> Option<OwnedHandle> {
        EVENT.take().or_else(|| {
            // SAFETY: A new, unnamed auto-reset event, owned until thread exit or a failed wait.
            unsafe {
                let event = CreateEventW(None, false, false, windows::core::PCWSTR::null()).ok()?;
                Some(OwnedHandle::from_raw_handle(event.0))
            }
        })
    }

    pub(super) fn handle(event: &OwnedHandle) -> HANDLE {
        HANDLE(event.as_raw_handle())
    }

    pub(super) fn finish(event: OwnedHandle, result: WAIT_EVENT) {
        // A timeout may leave a late signal pending. Only a consumed event is clean.
        if result == WAIT_OBJECT_0 {
            EVENT.set(Some(event));
        }
    }

    #[test]
    fn only_a_consumed_fence_event_is_reused() {
        use windows::Win32::Foundation::{WAIT_FAILED, WAIT_TIMEOUT};
        let event = take().unwrap();
        let original = handle(&event);
        finish(event, WAIT_OBJECT_0);
        let cached = EVENT.take().unwrap();
        assert_eq!(handle(&cached), original);
        finish(cached, WAIT_TIMEOUT);
        assert!(EVENT.take().is_none());
        finish(take().unwrap(), WAIT_FAILED);
        assert!(EVENT.take().is_none());
    }
}
