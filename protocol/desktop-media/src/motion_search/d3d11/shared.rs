//! What a search shares with the presenter's Direct3D 11 device: textures and fences for another device,
//! and the call that says a search is over.

use windows::Win32::Foundation::{CloseHandle, GENERIC_ALL, HANDLE, HMODULE, INVALID_HANDLE_VALUE};
use windows::Win32::Graphics::Direct3D::{D3D_DRIVER_TYPE_UNKNOWN, D3D_FEATURE_LEVEL_11_0};
use windows::Win32::Graphics::Direct3D11::*;
use windows::Win32::Graphics::Dxgi::{
    DXGI_SHARED_RESOURCE_READ, DXGI_SHARED_RESOURCE_WRITE, IDXGIDevice, IDXGIResource1,
};
use windows::Win32::System::Threading::{
    CreateEventW, INFINITE, RegisterWaitForSingleObject, UnregisterWaitEx, WT_EXECUTEINWAITTHREAD,
};
use windows::core::{Interface, PCWSTR};

use super::{Waker, fail};

/// Closes a shared handle once it was opened.
pub struct Shared(pub HANDLE);

impl Drop for Shared {
    fn drop(&mut self) {
        // SAFETY: made by `CreateSharedHandle`, closed once here.
        let _ = unsafe { CloseHandle(self.0) };
    }
}

/// Calls a waker each time its event is set, on a thread of Windows' own.
pub struct Wakes {
    event: HANDLE,
    wait: HANDLE,
    /// What the callback is given: boxed, so that it stays where it is.
    _waker: Box<Waker>,
}

unsafe extern "system" fn wake(waker: *mut std::ffi::c_void, _: bool) {
    // SAFETY: the box of the `Wakes` whose drop waits for this call.
    unsafe { (*waker.cast_const().cast::<Waker>())() };
}

impl Wakes {
    pub fn new(waker: Waker) -> Result<Self, String> {
        let waker = Box::new(waker);
        // SAFETY: owned handles; the waker outlives the wait (`drop`).
        unsafe {
            let event = CreateEventW(None, false, false, PCWSTR::null())
                .map_err(fail("the event of a search's end"))?;
            let mut wait = HANDLE::default();
            let waits = RegisterWaitForSingleObject(
                &mut wait,
                event,
                Some(wake),
                Some(std::ptr::from_ref::<Waker>(&waker).cast()),
                INFINITE,
                WT_EXECUTEINWAITTHREAD,
            );
            if let Err(error) = waits {
                let _ = CloseHandle(event);
                return Err(format!("waiting for a search's end: {error}"));
            }
            Ok(Self {
                event,
                wait,
                _waker: waker,
            })
        }
    }

    /// The event that calls the waker.
    pub fn event(&self) -> HANDLE {
        self.event
    }

    /// Calls the waker once `fence` reaches `value`.
    pub fn at(&self, fence: &ID3D11Fence, value: u64) -> Result<(), String> {
        // SAFETY: a live fence and event.
        unsafe { fence.SetEventOnCompletion(value, self.event) }
            .map_err(fail("the event of the vectors"))
    }
}

impl Drop for Wakes {
    fn drop(&mut self) {
        // SAFETY: closed once here, the event after the last callback has returned.
        unsafe {
            let _ = UnregisterWaitEx(self.wait, Some(INVALID_HANDLE_VALUE));
            let _ = CloseHandle(self.event);
        }
    }
}

/// A handle on `made`, a texture with `SHARED` and `SHARED_NTHANDLE`, for another device.
///
/// # Safety
/// `made` is live.
pub unsafe fn share(made: &ID3D11Texture2D) -> Result<Shared, String> {
    // SAFETY: the caller's contract.
    unsafe {
        made.cast::<IDXGIResource1>().and_then(|resource| {
            resource.CreateSharedHandle(
                None,
                DXGI_SHARED_RESOURCE_READ.0 | DXGI_SHARED_RESOURCE_WRITE.0,
                PCWSTR::null(),
            )
        })
    }
    .map(Shared)
    .map_err(fail("sharing a search texture"))
}

/// A fence of `device`, and a handle on it for another one.
///
/// # Safety
/// `device` is live.
pub unsafe fn shared_fence(device: &ID3D11Device) -> Result<(ID3D11Fence, Shared), String> {
    let mut fence = None;
    // SAFETY: the caller's contract and owned outputs.
    unsafe {
        device
            .cast::<ID3D11Device5>()
            .map_err(fail("no fences in this Direct3D 11"))?
            .CreateFence(0, D3D11_FENCE_FLAG_SHARED, &mut fence)
            .map_err(fail("the shared fence"))?;
        let fence: ID3D11Fence = fence.ok_or("no shared fence")?;
        let handle = fence
            .CreateSharedHandle(None, GENERIC_ALL.0, PCWSTR::null())
            .map_err(fail("sharing the fence"))?;
        Ok((fence, Shared(handle)))
    }
}

/// Another device on the graphics card of `presenter`.
///
/// # Safety
/// `presenter` is live.
pub unsafe fn beside(presenter: &ID3D11Device) -> Result<ID3D11Device, String> {
    let mut made = None;
    // SAFETY: the caller's contract and an owned output.
    unsafe {
        let adapter = presenter
            .cast::<IDXGIDevice>()
            .and_then(|dxgi| dxgi.GetAdapter())
            .map_err(fail("the presenter's adapter"))?;
        D3D11CreateDevice(
            &adapter,
            D3D_DRIVER_TYPE_UNKNOWN,
            HMODULE::default(),
            D3D11_CREATE_DEVICE_BGRA_SUPPORT,
            Some(&[D3D_FEATURE_LEVEL_11_0]),
            D3D11_SDK_VERSION,
            Some(&mut made),
            None,
            None,
        )
        .map_err(fail("a device for the search"))?;
    }
    made.ok_or_else(|| "no device for the search".into())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Without it the render loop would have to look every millisecond.
    #[test]
    fn a_searchs_end_calls_the_waker_and_dropping_ends_the_calls() {
        let (tell, told) = std::sync::mpsc::channel();
        let wakes = Wakes::new(std::sync::Arc::new(move || {
            let _ = tell.send(());
        }))
        .unwrap();
        for _ in 0..3 {
            // SAFETY: a live event.
            unsafe { windows::Win32::System::Threading::SetEvent(wakes.event) }.unwrap();
            told.recv_timeout(std::time::Duration::from_secs(10))
                .expect("the waker was called");
        }
        assert!(told.try_recv().is_err(), "once each time");
        drop(wakes);
        assert!(told.recv().is_err(), "the waker is let go");
    }
}
