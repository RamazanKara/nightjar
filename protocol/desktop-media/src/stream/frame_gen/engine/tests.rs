//! A stand-in for a driver's search on a real device: it writes known vectors into its picture when
//! the test lets it end. What the real one asks of its driver is tested in
//! `motion_search::vk_nv::tests`.

use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use super::*;

/// The driver's unit and direction, as optical flow has them.
const SCALE: f32 = -1.0 / 32.0;
const GRID: u32 = 4;

/// The test's hand on the stand-in.
#[derive(Default)]
pub struct Hand {
    over: AtomicBool,
    pub fails: AtomicBool,
    /// So many repeats it was told of.
    pub again: AtomicU32,
    waker: Mutex<Option<Waker>>,
}

impl Hand {
    /// The search under way ends.
    pub fn ends(&self) {
        self.over.store(true, Ordering::Release);
        if let Some(waker) = &*self.waker.lock().unwrap() {
            waker();
        }
    }
}

struct StandIn {
    device: Device,
    found: Texture,
    size: (u32, u32),
    vector: [i16; 2],
    hand: Arc<Hand>,
    /// Pictures in a row.
    held: u32,
    running: bool,
    wanted: bool,
    /// So long its copies take, and a search, which then ends without the test's hand.
    copies: Option<Duration>,
    copied: Instant,
}
// SAFETY: as `Device`.
unsafe impl Send for StandIn {}

impl StandIn {
    fn copying(&self) -> bool {
        self.copies.is_some() && Instant::now() < self.copied
    }

    fn over(&self) -> bool {
        match self.copies {
            Some(_) => !self.copying(),
            None => self.hand.over.load(Ordering::Acquire),
        }
    }

    fn end(&mut self) {
        if self.over() {
            self.running = false;
        }
    }

    /// The vector everywhere, but for five of each block's sixteen, as at a thing's edge.
    unsafe fn write(&self) {
        let (across, down) = self.size;
        let vectors: Vec<[i16; 2]> = (0..across * down)
            .map(|at| match (at % across % 4, at / across % 4) {
                (3, _) | (0, 0) => [900, -700 + (at % 7) as i16 * 90],
                _ => self.vector,
            })
            .collect();
        // SAFETY: a live device and texture; the buffer holds what is copied.
        unsafe {
            let bytes = vectors.len() * 4;
            let buffer = SDL_CreateGPUTransferBuffer(
                self.device.0,
                &SDL_GPUTransferBufferCreateInfo {
                    usage: SDL_GPU_TRANSFERBUFFERUSAGE_UPLOAD,
                    size: bytes as u32,
                    ..Default::default()
                },
            );
            let mapped = SDL_MapGPUTransferBuffer(self.device.0, buffer, false);
            ptr::copy_nonoverlapping(vectors.as_ptr().cast::<u8>(), mapped.cast(), bytes);
            SDL_UnmapGPUTransferBuffer(self.device.0, buffer);
            let commands = self.device.commands().unwrap();
            let copy = SDL_BeginGPUCopyPass(commands);
            SDL_UploadToGPUTexture(
                copy,
                &SDL_GPUTextureTransferInfo {
                    transfer_buffer: buffer,
                    pixels_per_row: across,
                    rows_per_layer: down,
                    ..Default::default()
                },
                &SDL_GPUTextureRegion {
                    texture: self.found,
                    w: across,
                    h: down,
                    d: 1,
                    ..Default::default()
                },
                false,
            );
            SDL_EndGPUCopyPass(copy);
            assert!(SDL_SubmitGPUCommandBuffer(commands));
            SDL_ReleaseGPUTransferBuffer(self.device.0, buffer);
        }
    }
}

impl Engine for StandIn {
    unsafe fn feed(&mut self) -> Result<Fed, String> {
        self.end();
        if !self.takes()? {
            self.forget();
            return Ok(Fed::Busy);
        }
        self.copied = Instant::now() + self.copies.unwrap_or_default();
        self.held += 1;
        self.hand.over.store(false, Ordering::Release);
        self.running = self.held > 1;
        self.wanted = self.running;
        Ok(if self.running {
            Fed::Searching
        } else {
            Fed::First
        })
    }

    fn takes(&self) -> Result<bool, String> {
        Ok(!self.busy()? && !self.copying())
    }

    fn vectors(&mut self) -> Result<bool, String> {
        if self.hand.fails.load(Ordering::Acquire) {
            return Err("the stand-in fails".into());
        }
        self.end();
        if self.running || !std::mem::take(&mut self.wanted) {
            return Ok(false);
        }
        // SAFETY: this device's own texture.
        unsafe { self.write() };
        Ok(true)
    }

    fn busy(&self) -> Result<bool, String> {
        Ok(self.running && !self.over())
    }

    fn again(&mut self) {
        self.hand.again.fetch_add(1, Ordering::Relaxed);
    }

    fn forget(&mut self) {
        self.held = 0;
        self.wanted = false;
    }

    fn wake(&mut self, waker: Waker) -> Result<(), String> {
        *self.hand.waker.lock().unwrap() = Some(waker);
        Ok(())
    }
}

/// A search that finds `vector` all over pictures of `size`, and the hand on it.
pub fn stand_in(device: Device, size: (u32, u32), vector: [f32; 2]) -> (Driver, Arc<Hand>) {
    stand_in_with(device, size, vector, None)
}

/// As [`stand_in`], on a card whose copies take so long, those that ready its images too.
pub fn slow_stand_in(device: Device, size: (u32, u32), copies: Duration) -> Driver {
    stand_in_with(device, size, [6.0, -2.0], Some(copies)).0
}

fn stand_in_with(
    device: Device,
    size: (u32, u32),
    vector: [f32; 2],
    copies: Option<Duration>,
) -> (Driver, Arc<Hand>) {
    let reduce = Reduce::new(size, GRID, SCALE);
    let found_size = (reduce.found[0], reduce.found[1]);
    let texture = |format, usage, size| device.texture(format, usage, size, 1).unwrap();
    let found = texture(
        SDL_GPU_TEXTUREFORMAT_R16G16_INT,
        SDL_GPU_TEXTUREUSAGE_SAMPLER,
        found_size,
    );
    let hand = Arc::new(Hand::default());
    let engine = StandIn {
        device,
        found,
        size: found_size,
        vector: vector.map(|part| (part / SCALE) as i16),
        hand: hand.clone(),
        held: 0,
        running: false,
        wanted: false,
        copies,
        copied: Instant::now() + copies.unwrap_or_default(),
    };
    // SAFETY: the live device of the test.
    let mut driver = unsafe { Driver::with(device, Box::new(engine), reduce, size) }.unwrap();
    driver.found = found;
    driver.luma = texture(
        SDL_GPU_TEXTUREFORMAT_R8_UNORM,
        SDL_GPU_TEXTUREUSAGE_SAMPLER | SDL_GPU_TEXTUREUSAGE_COLOR_TARGET,
        size,
    );
    (driver, hand)
}
