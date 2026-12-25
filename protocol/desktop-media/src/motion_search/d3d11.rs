//! The Direct3D 11 side of a search: its input pictures, the pass that turns a driver's vectors
//! into the contract's, and the test every search has to pass before it is used.

use std::time::Duration;
#[cfg(test)]
use std::time::Instant;

use windows::Win32::Graphics::Direct3D::D3D_PRIMITIVE_TOPOLOGY_TRIANGLELIST;
use windows::Win32::Graphics::Direct3D11::*;
use windows::Win32::Graphics::Dxgi::Common::*;
use windows::core::{Interface, PCSTR, s};

#[cfg(test)]
use nightjar_core::frame_gen;
use nightjar_core::frame_gen::{Search, Vector};

use super::{Fed, Reduce, blocks};
use crate::stream::d3d11::compile;

mod shared;

pub(crate) use shared::beside;
pub(super) use shared::{Shared, Wakes, share, shared_fence};

const SOURCE: &[u8] = include_bytes!("../reduce_motion.hlsl");

/// A picture's luma at the search's size, `R8_UNORM`, on the presenter's device.
#[derive(Clone, Copy)]
pub struct Luma<'a> {
    pub texture: &'a ID3D11Texture2D,
    pub view: &'a ID3D11ShaderResourceView,
}

/// Wakes the render loop.
pub type Waker = std::sync::Arc<dyn Fn() + Send + Sync>;

/// A search the driver offers, on the presenter's device and thread.
pub trait DriverSearch {
    fn search(&self) -> Search;

    /// Takes the next picture and starts comparing it with the one before.
    ///
    /// # Safety
    /// `luma` belongs to the device this was made for and has its size; called on its thread.
    unsafe fn feed(&mut self, luma: Luma<'_>) -> Result<Fed, String>;

    /// The vectors of the last `feed` that began a search once they are there, one a block
    /// (`R16G16_FLOAT`, [`blocks`] across and down). Never waits.
    fn vectors(&mut self) -> Result<Option<ID3D11ShaderResourceView>, String>;

    /// Has `waker` called, on any thread, whenever a search is over. False when this one's end can
    /// only be asked for.
    fn wake(&mut self, _waker: Waker) -> Result<bool, String> {
        Ok(false)
    }

    /// The last picture, whose vectors were handed over, showed the same as the one before it: the next
    /// one is compared with that one.
    fn again(&mut self);

    /// The next picture does not follow the last one: a cut, a gap, a menu.
    fn forget(&mut self);
}

pub(crate) fn fail(what: &'static str) -> impl Fn(windows::core::Error) -> String {
    move |e| format!("{what}: {e}")
}

/// # Safety
/// `device` is live.
pub(crate) unsafe fn texture(
    device: &ID3D11Device,
    size: (u32, u32),
    format: DXGI_FORMAT,
    bind: D3D11_BIND_FLAG,
    misc: D3D11_RESOURCE_MISC_FLAG,
) -> Result<ID3D11Texture2D, String> {
    let desc = D3D11_TEXTURE2D_DESC {
        Width: size.0,
        Height: size.1,
        MipLevels: 1,
        ArraySize: 1,
        Format: format,
        SampleDesc: DXGI_SAMPLE_DESC {
            Count: 1,
            Quality: 0,
        },
        Usage: D3D11_USAGE_DEFAULT,
        BindFlags: bind.0 as u32,
        CPUAccessFlags: 0,
        MiscFlags: misc.0 as u32,
    };
    let mut made = None;
    // SAFETY: a live device and an owned output.
    unsafe { device.CreateTexture2D(&desc, None, Some(&mut made)) }.map_err(|e| {
        format!(
            "a {}x{} texture of format {}: {e}",
            size.0, size.1, format.0
        )
    })?;
    made.ok_or_else(|| "no texture".into())
}

/// # Safety
/// `texture` is live on `device`.
pub(crate) unsafe fn view(
    device: &ID3D11Device,
    texture: &ID3D11Texture2D,
) -> Result<ID3D11ShaderResourceView, String> {
    let mut made = None;
    // SAFETY: the caller's contract and an owned output.
    unsafe { device.CreateShaderResourceView(texture, None, Some(&mut made)) }
        .map_err(fail("a texture's view"))?;
    made.ok_or_else(|| "no view".into())
}

/// # Safety
/// `entry` and `profile` are NUL-terminated.
unsafe fn code(entry: PCSTR, profile: PCSTR) -> Result<Vec<u8>, String> {
    // SAFETY: the caller's contract; the blob is plain memory of its own size.
    unsafe {
        let blob = compile(SOURCE, entry, profile).map_err(fail("a search shader"))?;
        Ok(
            std::slice::from_raw_parts(blob.GetBufferPointer().cast::<u8>(), blob.GetBufferSize())
                .to_vec(),
        )
    }
}

/// The passes around a driver's search. They record on a deferred context, so the state SDL
/// believes to be set on the presenter's context holds.
pub(super) struct Passes {
    context: ID3D11DeviceContext,
    deferred: ID3D11DeviceContext,
    reduce: ID3D11ComputeShader,
    corner: ID3D11VertexShader,
    plane: ID3D11PixelShader,
    constants: ID3D11Buffer,
    target: ID3D11UnorderedAccessView,
    vectors: ID3D11ShaderResourceView,
    size: (u32, u32),
}

impl Passes {
    /// For pictures of `size`. Gives the presenter's context nothing to do, so a device that
    /// allows threads may be handed this on another one.
    ///
    /// # Safety
    /// `device` is live.
    pub unsafe fn new(
        device: &ID3D11Device,
        size: (u32, u32),
        reduce: Reduce,
    ) -> Result<Self, String> {
        // SAFETY: the caller's contract; every output is owned.
        unsafe {
            let (mut shader, mut corner, mut plane) = (None, None, None);
            device
                .CreateComputeShader(&code(s!("reduce"), s!("cs_5_0"))?, None, Some(&mut shader))
                .map_err(fail("the vectors' shader"))?;
            device
                .CreateVertexShader(&code(s!("corner"), s!("vs_5_0"))?, None, Some(&mut corner))
                .map_err(fail("the luma vertex shader"))?;
            device
                .CreatePixelShader(&code(s!("plane"), s!("ps_5_0"))?, None, Some(&mut plane))
                .map_err(fail("the luma shader"))?;
            let mut constants = None;
            device
                .CreateBuffer(
                    &D3D11_BUFFER_DESC {
                        ByteWidth: std::mem::size_of::<Reduce>() as u32,
                        Usage: D3D11_USAGE_IMMUTABLE,
                        BindFlags: D3D11_BIND_CONSTANT_BUFFER.0 as u32,
                        ..Default::default()
                    },
                    Some(&D3D11_SUBRESOURCE_DATA {
                        pSysMem: (&raw const reduce).cast(),
                        ..Default::default()
                    }),
                    Some(&mut constants),
                )
                .map_err(fail("the vectors' constants"))?;
            let constants = constants.ok_or("no constants")?;
            let made = texture(
                device,
                blocks(size),
                DXGI_FORMAT_R16G16_FLOAT,
                D3D11_BIND_SHADER_RESOURCE | D3D11_BIND_UNORDERED_ACCESS,
                D3D11_RESOURCE_MISC_FLAG(0),
            )?;
            let mut target = None;
            device
                .CreateUnorderedAccessView(&made, None, Some(&mut target))
                .map_err(fail("the vectors' target"))?;
            let mut deferred = None;
            device
                .CreateDeferredContext(0, Some(&mut deferred))
                .map_err(fail("CreateDeferredContext"))?;
            let deferred: ID3D11DeviceContext = deferred.ok_or("no deferred context")?;
            let context = device
                .GetImmediateContext()
                .map_err(fail("GetImmediateContext"))?;
            Ok(Self {
                reduce: shader.ok_or("no shader")?,
                corner: corner.ok_or("no shader")?,
                plane: plane.ok_or("no shader")?,
                constants,
                target: target.ok_or("no target")?,
                vectors: view(device, &made)?,
                context,
                deferred,
                size,
            })
        }
    }

    pub fn context(&self) -> &ID3D11DeviceContext {
        &self.context
    }

    /// Runs what was recorded; the presenter's context keeps its state.
    fn submit(&self) -> Result<(), String> {
        let mut commands = None;
        // SAFETY: both contexts are live on this thread.
        unsafe {
            self.deferred
                .FinishCommandList(false, Some(&mut commands))
                .map_err(fail("FinishCommandList"))?;
            self.context
                .ExecuteCommandList(&commands.ok_or("no command list")?, true);
        }
        Ok(())
    }

    /// Draws `luma` into the luma plane `target` shows.
    ///
    /// # Safety
    /// Both belong to the device; called on its thread.
    pub unsafe fn draw_luma(
        &self,
        luma: Luma<'_>,
        target: &ID3D11RenderTargetView,
    ) -> Result<(), String> {
        let c = &self.deferred;
        // SAFETY: the caller's contract.
        unsafe {
            c.ClearState();
            c.OMSetRenderTargets(Some(&[Some(target.clone())]), None);
            c.RSSetViewports(Some(&[D3D11_VIEWPORT {
                Width: self.size.0 as f32,
                Height: self.size.1 as f32,
                MaxDepth: 1.0,
                ..Default::default()
            }]));
            c.IASetPrimitiveTopology(D3D_PRIMITIVE_TOPOLOGY_TRIANGLELIST);
            c.VSSetShader(&self.corner, None);
            c.PSSetShader(&self.plane, None);
            c.PSSetShaderResources(0, Some(&[Some(luma.view.clone())]));
            c.Draw(3, 0);
        }
        self.submit()
    }

    /// Turns the driver's vectors (`R16G16_SINT`) into the contract's.
    ///
    /// # Safety
    /// `found` belongs to the device; called on its thread.
    pub unsafe fn reduce(
        &self,
        found: &ID3D11ShaderResourceView,
    ) -> Result<ID3D11ShaderResourceView, String> {
        let c = &self.deferred;
        let (across, down) = blocks(self.size);
        // SAFETY: the caller's contract.
        unsafe {
            c.ClearState();
            c.CSSetShader(&self.reduce, None);
            c.CSSetConstantBuffers(0, Some(&[Some(self.constants.clone())]));
            c.CSSetShaderResources(0, Some(&[Some(found.clone())]));
            let target = [Some(self.target.clone())];
            c.CSSetUnorderedAccessViews(0, 1, Some(target.as_ptr()), None);
            c.Dispatch(across.div_ceil(8), down.div_ceil(8), 1);
        }
        self.submit()?;
        Ok(self.vectors.clone())
    }
}

/// How long the test waits for a search before it counts as stuck.
pub(crate) const STUCK: Duration = Duration::from_millis(500);
/// Pictures the time is taken from.
pub(crate) const TIMED: usize = 10;

/// Waits for the vectors a `feed` began.
#[cfg(test)]
pub(crate) fn finish(search: &mut dyn DriverSearch) -> Result<ID3D11ShaderResourceView, String> {
    let begun = Instant::now();
    loop {
        if let Some(found) = search.vectors()? {
            return Ok(found);
        }
        if begun.elapsed() > STUCK {
            return Err(format!("no vectors after {} ms", STUCK.as_millis()));
        }
        std::thread::yield_now();
    }
}

/// Uploads `bytes` as a luma picture.
///
/// # Safety
/// `device` is live on this thread.
pub(crate) unsafe fn upload(
    device: &ID3D11Device,
    size: (u32, u32),
    bytes: &[u8],
) -> Result<(ID3D11Texture2D, ID3D11ShaderResourceView), String> {
    // SAFETY: the caller's contract; the subresource holds `bytes`' rows.
    unsafe {
        let made = texture(
            device,
            size,
            DXGI_FORMAT_R8_UNORM,
            D3D11_BIND_SHADER_RESOURCE,
            D3D11_RESOURCE_MISC_FLAG(0),
        )?;
        let context = device
            .GetImmediateContext()
            .map_err(fail("GetImmediateContext"))?;
        context.UpdateSubresource(&made, 0, None, bytes.as_ptr().cast(), size.0, 0);
        let seen = view(device, &made)?;
        Ok((made, seen))
    }
}

/// Reads a texture of vectors back: `R16G16_FLOAT`, or `R16G16B16A16_FLOAT` with them in `xy`.
///
/// # Safety
/// `found` belongs to `device`; called on its thread.
pub(crate) unsafe fn read(
    device: &ID3D11Device,
    found: &ID3D11ShaderResourceView,
    size: (u32, u32),
) -> Result<Vec<Vector>, String> {
    // SAFETY: the caller's contract; the mapped rows hold `size.0` texels of
    // half floats.
    unsafe {
        let source = found.GetResource().map_err(fail("the vectors' texture"))?;
        let mut from = D3D11_TEXTURE2D_DESC::default();
        source
            .cast::<ID3D11Texture2D>()
            .map_err(fail("the vectors' texture"))?
            .GetDesc(&mut from);
        let halves = if from.Format == DXGI_FORMAT_R16G16B16A16_FLOAT {
            4
        } else {
            2
        };
        let desc = D3D11_TEXTURE2D_DESC {
            Width: size.0,
            Height: size.1,
            MipLevels: 1,
            ArraySize: 1,
            Format: from.Format,
            SampleDesc: DXGI_SAMPLE_DESC {
                Count: 1,
                Quality: 0,
            },
            Usage: D3D11_USAGE_STAGING,
            CPUAccessFlags: D3D11_CPU_ACCESS_READ.0 as u32,
            ..Default::default()
        };
        let mut staging = None;
        device
            .CreateTexture2D(&desc, None, Some(&mut staging))
            .map_err(fail("the vectors' read-back"))?;
        let staging = staging.ok_or("no read-back texture")?;
        let context = device
            .GetImmediateContext()
            .map_err(fail("GetImmediateContext"))?;
        context.CopyResource(&staging, &source);
        let mut mapped = D3D11_MAPPED_SUBRESOURCE::default();
        context
            .Map(&staging, 0, D3D11_MAP_READ, 0, Some(&mut mapped))
            .map_err(fail("reading the vectors"))?;
        let mut out = Vec::with_capacity((size.0 * size.1) as usize);
        for y in 0..size.1 {
            let row = std::slice::from_raw_parts(
                mapped
                    .pData
                    .cast::<u8>()
                    .add((y * mapped.RowPitch) as usize)
                    .cast::<u16>(),
                size.0 as usize * halves,
            );
            out.extend(row.chunks_exact(halves).map(|v| [half(v[0]), half(v[1])]));
        }
        context.Unmap(&staging, 0);
        Ok(out)
    }
}

/// An IEEE half as a float (no search answers with infinities, they become huge numbers).
pub(crate) fn half(bits: u16) -> f32 {
    let sign = if bits & 0x8000 == 0 { 1.0 } else { -1.0 };
    let (exponent, fraction) = (i32::from(bits >> 10 & 31), f32::from(bits & 0x3FF));
    sign * if exponent == 0 {
        fraction * 2f32.powi(-24)
    } else {
        (1.0 + fraction / 1024.0) * 2f32.powi(exponent - 15)
    }
}

#[cfg(test)]
/// How right a search's answer to the contract's test pictures is, from 0 to 1.
///
/// # Safety
/// `device` is the presenter's live device, used on this thread; `search` was made on it for
/// `frame_gen::TEST_WIDTH` x `TEST_HEIGHT`.
pub unsafe fn right(device: &ID3D11Device, search: &mut dyn DriverSearch) -> Result<f32, String> {
    let size = (frame_gen::TEST_WIDTH as u32, frame_gen::TEST_HEIGHT as u32);
    let (previous, newest) = frame_gen::test_pictures();
    // SAFETY: the caller's contract; every picture is made on `device` in the search's size.
    unsafe {
        for bytes in [&previous, &newest] {
            let (texture, view) = &upload(device, size, bytes)?;
            search.feed(Luma { texture, view })?;
        }
        let found = finish(search)?;
        let (across, down) = blocks(size);
        let vectors = read(device, &found, (across, down))?;
        Ok(frame_gen::score(
            &vectors,
            across as usize,
            frame_gen::BLOCK,
        ))
    }
}

#[cfg(test)]
/// The middle time of a search at `size`, from the picture's arrival to usable vectors, with the
/// test pictures tiled over it.
///
/// # Safety
/// As [`right`], with `search` made for `size`.
pub unsafe fn time(
    device: &ID3D11Device,
    size: (u32, u32),
    search: &mut dyn DriverSearch,
) -> Result<Duration, String> {
    let tiled = |bytes: &[u8]| -> Vec<u8> {
        let (w, h) = (frame_gen::TEST_WIDTH, frame_gen::TEST_HEIGHT);
        (0..size.1 as usize)
            .flat_map(|y| (0..size.0 as usize).map(move |x| (x, y)))
            .map(|(x, y)| bytes[(y % h) * w + x % w])
            .collect()
    };
    let (previous, newest) = frame_gen::test_pictures();
    let mut took = Vec::new();
    // SAFETY: the caller's contract; both pictures are made on `device` in the search's size.
    unsafe {
        let pictures = [
            upload(device, size, &tiled(&previous))?,
            upload(device, size, &tiled(&newest))?,
        ];
        for turn in 0..TIMED {
            let (texture, view) = &pictures[turn % 2];
            let begun = Instant::now();
            if search.feed(Luma { texture, view })? == Fed::Searching {
                finish(search)?;
                took.push(begun.elapsed());
            }
        }
    }
    took.sort();
    took.get(took.len() / 2)
        .copied()
        .ok_or_else(|| "nothing was searched".into())
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use windows::Win32::Foundation::HMODULE;
    use windows::Win32::Graphics::Direct3D::D3D_DRIVER_TYPE_UNKNOWN;
    use windows::Win32::Graphics::Dxgi::{
        CreateDXGIFactory1, DXGI_ADAPTER_FLAG_SOFTWARE, IDXGIFactory1,
    };

    /// The steps of a real run, each on disk before the next begins: a driver that takes the PC
    /// down leaves the last one it was given in `nightjar-motion-search-<run>.log` in the temp
    /// folder.
    pub struct Steps(std::fs::File);

    impl Steps {
        pub fn new(run: &str) -> Self {
            let path = std::env::temp_dir().join(format!("nightjar-motion-search-{run}.log"));
            println!("steps: {}", path.display());
            Self(std::fs::File::create(path).unwrap())
        }

        pub fn say(&mut self, line: std::fmt::Arguments<'_>) {
            use std::io::Write;
            println!("{line}");
            writeln!(self.0, "{line}").unwrap();
            self.0.sync_all().unwrap();
        }
    }

    /// Whether `make`'s search is right on each card that offers it. The first thing a card is
    /// asked: one small size, nothing else.
    pub fn known_motion<S: DriverSearch>(
        run: &str,
        make: impl Fn(&ID3D11Device, (u32, u32)) -> Result<S, String>,
    ) {
        let mut steps = Steps::new(&format!("{run}-right"));
        let size = (frame_gen::TEST_WIDTH as u32, frame_gen::TEST_HEIGHT as u32);
        on_hardware(|device, name| {
            steps.say(format_args!("{name}: making the search"));
            let mut search = match make(device, size) {
                Ok(search) => search,
                Err(reason) => return steps.say(format_args!("{name}: not offered: {reason}")),
            };
            steps.say(format_args!("{name}: searching"));
            // SAFETY: a live device, used on this thread.
            let found = unsafe { right(device, &mut search) };
            steps.say(format_args!("{name}: right: {found:?}"));
            drop(search);
            steps.say(format_args!("{name}: ended"));
            // SAFETY: as above.
            unsafe { device.GetDeviceRemovedReason() }.expect("the device is still there");
            found.expect("a search the driver offers runs");
        });
    }

    /// How long it takes at the sizes 1080p and 4K, 1440p, ultrawide and a phone are searched at.
    /// Only after [`known_motion`] ran clean on the PC.
    pub fn times<S: DriverSearch>(
        run: &str,
        make: impl Fn(&ID3D11Device, (u32, u32)) -> Result<S, String>,
    ) {
        let mut steps = Steps::new(&format!("{run}-times"));
        on_hardware(|device, name| {
            for size in [(1920, 1080), (1280, 720), (1280, 360), (540, 1200)] {
                steps.say(format_args!("{name}: {size:?}: making the search"));
                let mut search = match make(device, size) {
                    Ok(search) => search,
                    Err(reason) => {
                        steps.say(format_args!("{name}: {size:?}: not offered: {reason}"));
                        continue;
                    }
                };
                steps.say(format_args!("{name}: {size:?}: searching"));
                // SAFETY: a live device, used on this thread.
                let took = unsafe { time(device, size, &mut search) };
                steps.say(format_args!("{name}: {size:?}: {took:?}"));
                drop(search);
                // SAFETY: as above.
                unsafe { device.GetDeviceRemovedReason() }.expect("the device is still there");
                took.expect("a search the driver offers runs");
            }
            steps.say(format_args!("{name}: done"));
        });
    }

    /// Runs `test` with a device of each graphics card in this PC.
    pub fn on_hardware(mut test: impl FnMut(&ID3D11Device, &str)) {
        // SAFETY: plain DXGI and D3D11 calls; the devices are used on this thread only.
        unsafe {
            let factory: IDXGIFactory1 = CreateDXGIFactory1().unwrap();
            for index in 0.. {
                let Ok(adapter) = factory.EnumAdapters1(index) else {
                    break;
                };
                let about = adapter.GetDesc1().unwrap();
                if about.Flags & DXGI_ADAPTER_FLAG_SOFTWARE.0 as u32 != 0 {
                    continue;
                }
                let mut device = None;
                D3D11CreateDevice(
                    &adapter,
                    D3D_DRIVER_TYPE_UNKNOWN,
                    HMODULE::default(),
                    D3D11_CREATE_DEVICE_BGRA_SUPPORT,
                    None,
                    D3D11_SDK_VERSION,
                    Some(&mut device),
                    None,
                    None,
                )
                .unwrap();
                let name = String::from_utf16_lossy(&about.Description);
                test(&device.unwrap(), name.trim_end_matches('\0'));
            }
        }
    }

    #[test]
    fn halves() {
        for (bits, value) in [(0x0000, 0.0), (0x3C00, 1.0), (0xC100, -2.5), (0x4E00, 24.0)] {
            assert_eq!(half(bits), value);
        }
    }
}
