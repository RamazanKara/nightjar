//! When the chip has finished a picture of FFmpeg's Vulkan video (`media::Finish`).

use std::sync::Arc;
use std::time::Duration;

use ash::vk;
use sdl3_sys::everything::SDL_GPUDevice;

use super::{VkFrame, frame_now, zero_copy};
use crate::media::ffi::{AV_PIX_FMT_VULKAN, AVBufferRef, AVHWFramesContext, av_buffer_unref};
use crate::media::{Finish, Finished, Frame};

unsafe extern "C" {
    fn av_buffer_ref(reference: *const AVBufferRef) -> *mut AVBufferRef;
}

/// The renderer's device as the waits use it. Its functions are loaded once a decoder.
pub struct FinishDevice(Arc<ash::Device>);

impl FinishDevice {
    /// # Safety
    /// `gpu` is the renderer's live SDL GPU device, which outlives this and every wait made with it.
    pub unsafe fn of(gpu: *mut SDL_GPUDevice) -> Result<Self, String> {
        // SAFETY: Caller guarantees `gpu` is a live SDL GPU device.
        unsafe {
            let sdl = zero_copy::SdlVulkan::of_device(gpu)?;
            let entry = ash::StaticFn {
                get_instance_proc_addr: zero_copy::get_instance_proc_addr()?,
            };
            let instance = ash::Instance::load(&entry, sdl.instance);
            let device = ash::Device::load(instance.fp_v1_0(), sdl.device);
            Ok(Self(Arc::new(device)))
        }
    }

    /// The end of `frame`'s decoding, read before anything else uses the picture: each use signals
    /// its semaphores one higher.
    pub fn finish(&self, frame: &Frame) -> Option<Box<dyn Finish>> {
        let raw = frame.raw_ptr()?;
        // SAFETY: a live frame the decoder just made; a Vulkan one has its `AVVkFrame` in `data[0]`
        // and its frames context, whose pool keeps every `AVVkFrame` while it is referenced.
        unsafe {
            if (*raw).format != AV_PIX_FMT_VULKAN || (*raw).hw_frames_ctx.is_null() {
                return None;
            }
            let source = (*raw).data[0].cast::<VkFrame>();
            if source.is_null() {
                return None;
            }
            let now = frame_now(source);
            let mut semaphores = now.sem;
            let mut values = now.sem_value;
            let used = compact(&mut semaphores, &mut values);
            if used == 0 {
                return None;
            }
            FramesRef::retain((*raw).hw_frames_ctx).map(|frames| {
                Box::new(FrameFinish {
                    device: self.0.clone(),
                    semaphores,
                    values,
                    used,
                    _frames: frames,
                }) as Box<dyn Finish>
            })
        }
    }
}

struct FrameFinish {
    device: Arc<ash::Device>,
    semaphores: [vk::Semaphore; 8],
    values: [u64; 8],
    used: usize,
    _frames: FramesRef,
}

impl Finish for FrameFinish {
    fn wait(&self, limit: Duration) -> Finished {
        let wait = vk::SemaphoreWaitInfo::default()
            .semaphores(&self.semaphores[..self.used])
            .values(&self.values[..self.used]);
        // SAFETY: timeline semaphores of `device`, alive with the frames context; any thread may wait.
        match unsafe { self.device.wait_semaphores(&wait, limit.as_nanos() as u64) } {
            Ok(()) => Finished::Yes,
            Err(vk::Result::TIMEOUT) => Finished::NotYet,
            Err(_) => Finished::Unknown,
        }
    }
}

/// A reference to FFmpeg's frames context.
pub(super) struct FramesRef(*mut AVBufferRef);

impl FramesRef {
    /// # Safety
    /// The reference must point to a live AVHWFramesContext.
    pub(super) unsafe fn retain(reference: *const AVBufferRef) -> Option<Self> {
        // SAFETY: The caller holds a reference throughout the call.
        let owned = unsafe { av_buffer_ref(reference) };
        (!owned.is_null()).then(|| Self(owned))
    }

    pub(super) fn context(&self) -> *mut AVHWFramesContext {
        // SAFETY: Our reference keeps the original context and its address alive.
        unsafe { (*self.0).data.cast() }
    }
}

// SAFETY: FFmpeg counts buffer references atomically, so any thread may let one go.
unsafe impl Send for FramesRef {}

impl Drop for FramesRef {
    fn drop(&mut self) {
        // SAFETY: the one reference `retain` made.
        unsafe { av_buffer_unref(&mut self.0) };
    }
}

fn compact(semaphores: &mut [vk::Semaphore; 8], values: &mut [u64; 8]) -> usize {
    let mut used = 0;
    for i in 0..semaphores.len() {
        if semaphores[i] != vk::Semaphore::null() {
            semaphores[used] = semaphores[i];
            values[used] = values[i];
            used += 1;
        }
    }
    used
}

#[test]
fn sparse_planes_keep_their_own_timeline_values() {
    use ash::vk::Handle;
    let mut semaphores = [vk::Semaphore::null(); 8];
    let mut values = [10, 11, 12, 13, 14, 15, 16, 17];
    assert_eq!(compact(&mut semaphores, &mut values), 0);
    semaphores[2] = vk::Semaphore::from_raw(9);
    semaphores[7] = vk::Semaphore::from_raw(6);
    assert_eq!(compact(&mut semaphores, &mut values), 2);
    assert_eq!([semaphores[0].as_raw(), semaphores[1].as_raw()], [9, 6]);
    assert_eq!(&values[..2], &[12, 17]);
}
