//! Optical flow for the presenter's Direct3D 11 pictures: the driver's library, and a thread with a
//! device of its own that makes every call to it.
//!
//! The driver takes a device and its context, and nobody could look here yet at how long its calls
//! take or what they put into that context's queue. So it is never given the presenter's: whatever it
//! does, the stream's own pictures don't stand behind it. The two devices share a texture for each input's
//! luma, one for the vectors, and two fences: `drawn` says a luma is in, `found` that its search is over.
//! The presenter only looks at `found`; it never queues a wait for it.

use std::sync::mpsc::{Receiver, Sender, SyncSender, channel, sync_channel};
use std::sync::{Arc, Mutex, OnceLock, PoisonError};
use std::time::Duration;

use windows::Win32::Foundation::HMODULE;
use windows::Win32::Graphics::Direct3D11::*;
use windows::Win32::Graphics::Dxgi::Common::{DXGI_FORMAT_R8_UNORM, DXGI_FORMAT_R16G16_SINT};
use windows::Win32::Graphics::Dxgi::IDXGIDevice;
use windows::Win32::System::LibraryLoader::{
    GetProcAddress, LOAD_LIBRARY_SEARCH_SYSTEM32, LoadLibraryExW,
};
use windows::core::{Interface, s, w};

use nightjar_core::frame_gen::Search;

use super::super::d3d11::{
    DriverSearch, Luma, Passes, Shared, Waker, Wakes, beside, fail, share, shared_fence, texture,
    view,
};
use super::super::{Fed, Reduce, Turn};
use super::{Api, CreateInstance, GRID, Handle, MaxVersion, SCALE, Session};

const NVIDIA: u32 = 0x10DE;

/// The driver's functions, or why there are none. Loaded once and kept: the driver starts
/// threads of its own that must not lose their code.
fn api() -> Result<Api, String> {
    struct Loaded(Result<Api, String>);
    // SAFETY: a table of function pointers into a library that is never unloaded.
    unsafe impl Send for Loaded {}
    // SAFETY: as above; it is only read.
    unsafe impl Sync for Loaded {}
    static API: OnceLock<Loaded> = OnceLock::new();
    API.get_or_init(|| {
        // SAFETY: the library comes from Windows' own folder, and the exports have the types the
        // public headers give them.
        Loaded(unsafe {
            LoadLibraryExW(w!("nvofapi64.dll"), None, LOAD_LIBRARY_SEARCH_SYSTEM32)
                .map_err(fail("nvofapi64.dll"))
                .and_then(|library: HMODULE| {
                    let create = GetProcAddress(library, s!("NvOFAPICreateInstanceD3D11"))
                        .ok_or("nvofapi64.dll has no Direct3D 11 interface")?;
                    let most = GetProcAddress(library, s!("NvOFGetMaxSupportedApiVersion"));
                    Api::load(
                        std::mem::transmute::<unsafe extern "system" fn() -> isize, CreateInstance>(
                            create,
                        ),
                        most.map(|most| {
                            std::mem::transmute::<unsafe extern "system" fn() -> isize, MaxVersion>(
                                most,
                            )
                        }),
                    )
                })
        })
    })
    .0
    .clone()
}

/// How long the thread may take to open the driver's session.
const OPENS: Duration = Duration::from_secs(if cfg!(test) { 2 } else { 5 });

/// What the thread is asked to do with a picture whose luma is in its slot's shared texture.
struct Ask {
    slot: usize,
    /// To compare it with the other slot's, and whether the last vectors are of that one.
    pair: Option<bool>,
    /// What both fences carry for it.
    value: u64,
}

/// What both devices have.
struct Between<Texture, Fence> {
    lumas: [Texture; 2],
    vectors: Texture,
    drawn: Fence,
    found: Fence,
}

type Handles = Between<Shared, Shared>;

/// The driver's side, on its thread alone.
struct Bench {
    // Dropped first: the driver lets go of the textures before they go.
    session: Session,
    buffers: [Handle; 2],
    output: Handle,
    inputs: [ID3D11Texture2D; 2],
    vectors: ID3D11Texture2D,
    shared: Between<ID3D11Texture2D, ID3D11Fence>,
    context: ID3D11DeviceContext4,
}

impl Bench {
    /// # Safety
    /// `device` is this thread's alone, and the handles are of its adapter.
    unsafe fn new(
        api: Api,
        device: &ID3D11Device,
        handles: Handles,
        size: (u32, u32),
    ) -> Result<Self, String> {
        // SAFETY: the caller's contract; the textures and the context live in `Self` behind the
        // session, which is dropped first.
        unsafe {
            let texture_of = |handle: &Shared| -> Result<ID3D11Texture2D, String> {
                device
                    .cast::<ID3D11Device1>()
                    .and_then(|device| device.OpenSharedResource1(handle.0))
                    .map_err(fail("opening a search texture"))
            };
            let fence_of = |handle: &Shared| -> Result<ID3D11Fence, String> {
                let mut fence = None;
                device
                    .cast::<ID3D11Device5>()
                    .and_then(|device| device.OpenSharedFence(handle.0, &mut fence))
                    .map_err(fail("opening a search's fence"))?;
                fence.ok_or_else(|| "no shared fence".into())
            };
            let [first, second] = &handles.lumas;
            let shared = Between {
                lumas: [texture_of(first)?, texture_of(second)?],
                vectors: texture_of(&handles.vectors)?,
                drawn: fence_of(&handles.drawn)?,
                found: fence_of(&handles.found)?,
            };
            let context = device
                .GetImmediateContext()
                .map_err(fail("GetImmediateContext"))?;
            // Whether the driver takes shared textures is not written anywhere: it gets plain ones, bound as in
            // NVIDIA's sample.
            let own = |size, format, bind| {
                texture(device, size, format, bind, D3D11_RESOURCE_MISC_FLAG(0))
            };
            let input = || {
                own(
                    size,
                    DXGI_FORMAT_R8_UNORM,
                    D3D11_BIND_SHADER_RESOURCE
                        | D3D11_BIND_RENDER_TARGET
                        | D3D11_BIND_UNORDERED_ACCESS,
                )
            };
            let inputs = [input()?, input()?];
            let found = Reduce::new(size, GRID, SCALE).found;
            let vectors = own(
                (found[0], found[1]),
                DXGI_FORMAT_R16G16_SINT,
                D3D11_BIND_SHADER_RESOURCE | D3D11_BIND_RENDER_TARGET | D3D11_BIND_UNORDERED_ACCESS,
            )?;
            let mut session = Session::open(api, device.as_raw(), context.as_raw(), size)?;
            let buffers = [
                session.register(inputs[0].as_raw())?,
                session.register(inputs[1].as_raw())?,
            ];
            let output = session.register(vectors.as_raw())?;
            Ok(Self {
                session,
                buffers,
                output,
                inputs,
                vectors,
                shared,
                context: context
                    .cast()
                    .map_err(fail("no fences in this Direct3D 11"))?,
            })
        }
    }

    fn work(&self, ask: &Ask) -> Result<(), String> {
        let c = &self.context;
        // SAFETY: this thread's context; the fences order the card's work with the presenter's.
        unsafe {
            c.Wait(&self.shared.drawn, ask.value)
                .map_err(fail("waiting for the luma"))?;
            c.CopyResource(&self.inputs[ask.slot], &self.shared.lumas[ask.slot]);
            if let Some(hinted) = ask.pair {
                self.session.run(
                    self.buffers[ask.slot],
                    self.buffers[ask.slot ^ 1],
                    self.output,
                    hinted,
                )?;
                c.CopyResource(&self.shared.vectors, &self.vectors);
            }
            self.over(ask.value)
        }
    }

    /// The presenter sees `value` once the card has done everything before.
    fn over(&self, value: u64) -> Result<(), String> {
        // SAFETY: as `work`.
        unsafe {
            self.context
                .Signal(&self.shared.found, value)
                .map_err(fail("signalling the vectors"))?;
            self.context.Flush();
        }
        Ok(())
    }
}

/// Why the driver's side ended, for the presenter.
type Failed = Arc<Mutex<Option<String>>>;

/// What goes to the thread with it.
struct Carried<T>(T);
// SAFETY: a new device that only this thread uses from here on, and handles, which belong to the process.
unsafe impl<T> Send for Carried<T> {}

/// The thread: makes everything, says so through `ready`, and works until nobody asks any more.
fn run(
    load: impl FnOnce() -> Result<Api, String>,
    device: &ID3D11Device,
    handles: Handles,
    size: (u32, u32),
    ready: &SyncSender<Result<(), String>>,
    asks: &Receiver<Ask>,
    failed: &Failed,
) {
    // SAFETY: the device was made for this thread.
    let bench = match load().and_then(|api| unsafe { Bench::new(api, device, handles, size) }) {
        Ok(bench) => bench,
        Err(why) => {
            let _ = ready.send(Err(why));
            return;
        }
    };
    if ready.send(Ok(())).is_err() {
        return;
    }
    for ask in asks {
        if let Err(why) = bench.work(&ask) {
            *failed.lock().unwrap_or_else(PoisonError::into_inner) = Some(why);
            // It wakes the loop, which then finds the reason.
            let _ = bench.over(ask.value);
            return;
        }
    }
}

/// The optical flow engine for one picture size, as the presenter has it.
pub struct Flow {
    passes: Passes,
    signal: ID3D11DeviceContext4,
    shared: Between<ID3D11Texture2D, ID3D11Fence>,
    vectors: ID3D11ShaderResourceView,
    /// The thread ends with it, and nobody waits for that: everything the driver was given is its own.
    asks: Sender<Ask>,
    failed: Failed,
    turn: Turn,
    /// The value of the last ask, and of the last one with a search in it.
    last: u64,
    searched: u64,
    /// That search's vectors were not handed over yet.
    waiting: bool,
    wakes: Option<Wakes>,
}

impl Flow {
    /// For pictures of `size` on the presenter's device. Opens the driver's session on its thread and
    /// waits for that, so not for the presenting thread. Gives the presenter's context nothing to do.
    ///
    /// # Safety
    /// `device` is the presenter's live device.
    pub unsafe fn new(device: &ID3D11Device, size: (u32, u32)) -> Result<Self, String> {
        // SAFETY: the caller's contract.
        let vendor = unsafe {
            device
                .cast::<IDXGIDevice>()
                .and_then(|dxgi| dxgi.GetAdapter())
                .and_then(|adapter| adapter.GetDesc())
        }
        .map_err(fail("the presenter's adapter"))?
        .VendorId;
        if vendor != NVIDIA {
            return Err("not an NVIDIA card".into());
        }
        // SAFETY: as above.
        unsafe { Self::with(device, beside(device)?, size, api) }
    }

    /// With the driver that `load` finds on the thread, which uses `own`.
    ///
    /// # Safety
    /// Both devices are live and of one adapter, `own` for nobody else.
    unsafe fn with(
        device: &ID3D11Device,
        own: ID3D11Device,
        size: (u32, u32),
        load: impl FnOnce() -> Result<Api, String> + Send + 'static,
    ) -> Result<Self, String> {
        let reduce = Reduce::new(size, GRID, SCALE);
        // SAFETY: the caller's contract; the handles close once the thread has opened them.
        unsafe {
            let made = |size, format| {
                let misc = D3D11_RESOURCE_MISC_SHARED | D3D11_RESOURCE_MISC_SHARED_NTHANDLE;
                let bind = D3D11_BIND_SHADER_RESOURCE | D3D11_BIND_RENDER_TARGET;
                let texture = texture(device, size, format, bind, misc)?;
                let handle = share(&texture)?;
                Ok::<_, String>((texture, handle))
            };
            let (first, first_handle) = made(size, DXGI_FORMAT_R8_UNORM)?;
            let (second, second_handle) = made(size, DXGI_FORMAT_R8_UNORM)?;
            let (vectors, vectors_handle) =
                made((reduce.found[0], reduce.found[1]), DXGI_FORMAT_R16G16_SINT)?;
            let (drawn, drawn_handle) = shared_fence(device)?;
            let (found, found_handle) = shared_fence(device)?;
            let handles = Between {
                lumas: [first_handle, second_handle],
                vectors: vectors_handle,
                drawn: drawn_handle,
                found: found_handle,
            };

            let (asks, asked) = channel();
            let (tell, ready) = sync_channel(1);
            let failed = Failed::default();
            let carried = Carried((own, handles));
            let told = failed.clone();
            std::thread::Builder::new()
                .name("FrameGenFlow".into())
                .spawn(move || {
                    let carried = carried;
                    let Carried((own, handles)) = carried;
                    run(load, &own, handles, size, &tell, &asked, &told);
                })
                .map_err(|error| format!("no thread for optical flow: {error}"))?;
            ready
                .recv_timeout(OPENS)
                .map_err(|_| "the driver does not open optical flow".to_string())??;

            let passes = Passes::new(device, size, reduce)?;
            Ok(Self {
                signal: passes
                    .context()
                    .cast()
                    .map_err(fail("no fences in this Direct3D 11"))?,
                passes,
                vectors: view(device, &vectors)?,
                shared: Between {
                    lumas: [first, second],
                    vectors,
                    drawn,
                    found,
                },
                asks,
                failed,
                turn: Turn::default(),
                last: 0,
                searched: 0,
                waiting: false,
                wakes: None,
            })
        }
    }

    /// Whether the last search is over.
    fn done(&self) -> Result<bool, String> {
        if let Some(why) = &*self.failed.lock().unwrap_or_else(PoisonError::into_inner) {
            return Err(why.clone());
        }
        // SAFETY: a live fence.
        let reached = unsafe { self.shared.found.GetCompletedValue() };
        // A removed device completes every fence.
        if reached == u64::MAX {
            return Err("the Direct3D 11 device is gone".into());
        }
        Ok(reached >= self.searched)
    }
}

impl DriverSearch for Flow {
    fn search(&self) -> Search {
        Search::NvidiaOpticalFlow
    }

    unsafe fn feed(&mut self, luma: Luma<'_>) -> Result<Fed, String> {
        if !self.done()? {
            self.forget();
            return Ok(Fed::Busy);
        }
        self.waiting = false;
        let slot = self.turn.next();
        let pair = self.turn.taken().then(|| self.turn.hinted());
        let value = self.last + 1;
        // SAFETY: the caller's contract. The last search is over, so nothing reads the slot.
        unsafe {
            // The first of the luma's mip levels, all of the texture.
            self.passes.context().CopySubresourceRegion(
                &self.shared.lumas[slot],
                0,
                0,
                0,
                0,
                luma.texture,
                0,
                None,
            );
            self.signal
                .Signal(&self.shared.drawn, value)
                .map_err(fail("signalling the luma"))?;
            // Without it the signal stays in the presenter's queue until its next present.
            self.signal.Flush();
        }
        self.last = value;
        self.asks
            .send(Ask { slot, pair, value })
            .map_err(|_| "optical flow's thread has ended")?;
        if pair.is_none() {
            return Ok(Fed::First);
        }
        self.searched = value;
        self.waiting = true;
        if let Some(wakes) = &self.wakes {
            wakes.at(&self.shared.found, value)?;
        }
        Ok(Fed::Searching)
    }

    fn vectors(&mut self) -> Result<Option<ID3D11ShaderResourceView>, String> {
        if !self.waiting || !self.done()? {
            return Ok(None);
        }
        self.waiting = false;
        // SAFETY: the other device has finished with the texture; on this one's thread.
        unsafe { self.passes.reduce(&self.vectors) }.map(Some)
    }

    fn wake(&mut self, waker: Waker) -> Result<bool, String> {
        self.wakes = Some(Wakes::new(waker)?);
        Ok(true)
    }

    fn again(&mut self) {
        // The driver goes on from its last vectors, and those were of the repeat.
        self.turn.again();
        self.turn.without_hint();
    }

    fn forget(&mut self) {
        self.turn.forget();
        self.waiting = false;
    }
}

#[cfg(test)]
mod tests;
