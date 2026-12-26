//! Frame generation on Direct3D 11 (`docs/designs/42-frame-generation.md`): the shown picture's
//! luma, the motion since the one before, the check of it, and what a draw needs to move the
//! picture on.
//!
//! Everything here runs on the presenter's device and thread, after a real picture went out. The
//! own search and the check are compute passes on the same queue as the draws, so nothing waits for
//! them. A driver's search (`motion_search`) has its own part of the card: it is looked at later,
//! and as long as it has no answer there is nothing to draw.
//!
//! The passes record on a deferred context, as `direct.rs` does, so SDL's state holds.

use std::time::Duration;

use windows::Win32::Graphics::Direct3D11::*;
use windows::core::Interface;

use nightjar_core::frame_gen::{BLOCK, Search};

use crate::motion_search::Fed;
use crate::motion_search::d3d11::{DriverSearch, Luma, Waker, fail};

mod answers;
mod aside;
mod clock;
pub mod draw;
mod passes;
pub(in crate::stream) mod platform;
pub mod trial;

use answers::Answers;
use clock::Clock;
use passes::{Constants, Kept, LAST, LESS_CAMERA, Pass, Passes, Take};

/// Lumas kept: the HUD is what stood still in all of them.
const LUMAS: usize = 4;
/// The luma's mip levels, each half of the one before.
const LEVELS: u32 = 5;
/// The edge of the HUD's cells, in searched pixels.
const CELL: u32 = 8;

/// A shown picture as it lies on the presenter's device.
pub struct Source {
    pub view: ID3D11ShaderResourceView,
    /// The view is of a texture array's slice.
    pub array: bool,
    /// The picture, and the texture it lies in the top left of.
    pub picture: (u32, u32),
    pub texture: (u32, u32),
    /// What of a texel's channels makes the luma.
    pub pick: [f32; 4],
}

impl Source {
    /// # Safety
    /// `view` is of a live texture.
    pub unsafe fn new(
        view: ID3D11ShaderResourceView,
        array: bool,
        picture: (u32, u32),
        pick: [f32; 4],
    ) -> Result<Self, String> {
        let mut desc = D3D11_TEXTURE2D_DESC::default();
        // SAFETY: the caller's contract.
        unsafe {
            view.GetResource()
                .and_then(|texture| texture.cast::<ID3D11Texture2D>())
                .map_err(fail("the picture's luma"))?
                .GetDesc(&mut desc);
        }
        Ok(Self {
            view,
            array,
            picture,
            texture: (desc.Width, desc.Height),
            pick,
        })
    }

    fn take(&self, size: (u32, u32)) -> Take {
        let texture = [self.texture.0.max(1) as f32, self.texture.1.max(1) as f32];
        // Searched pixels are 1, 2 or 4 of the picture's wide: a sample between four of its texels
        // is their mean.
        let wide = self.picture.0.max(1).div_ceil(size.0.max(1));
        Take {
            pick: self.pick,
            part: [
                self.picture.0 as f32 / texture[0],
                self.picture.1 as f32 / texture[1],
            ],
            half_texel: [0.5 / texture[0], 0.5 / texture[1]],
            size: [size.0 as f32, size.1 as f32],
            taps: wide.div_ceil(2).max(1),
            unused: 0,
        }
    }
}

/// Runs a submission under the lock of the picture's other user, the decoder.
pub type Lock<'a> = &'a mut dyn FnMut(&mut dyn FnMut());

/// Where the vectors come from.
pub enum Finder {
    /// The own search, in the shared shader.
    Shader,
    Driver(Box<dyn DriverSearch>),
}

impl Finder {
    pub fn search(&self) -> Search {
        match self {
            Self::Shader => Search::Shader,
            Self::Driver(driver) => driver.search(),
        }
    }
}

/// Which pictures the passes have, and what is known of the newest.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct Row {
    /// Lumas of different pictures in a row, up to [`LUMAS`].
    lumas: usize,
    /// The newest luma's place in the ring.
    newest: usize,
    /// The newest picture, while it may still turn out to be the one before again, which gives its
    /// place to the next.
    picture: Option<u32>,
    /// The pictures whose motion, HUD and vectors are kept, in turns.
    kept: [Option<u32>; 2],
    /// Which of the two are the newest checked picture's.
    checked: usize,
    /// They belong to the picture before the one being checked: the passes may go on from them.
    last: bool,
    /// The newest picture was checked: it can be moved on.
    ready: bool,
}

impl Row {
    /// Picture `number` comes: into the next place, or into that of a repeat.
    fn next(&mut self, number: u32) {
        if self.picture.replace(number).is_some() || self.lumas == 0 {
            // Vectors that were never made cannot be gone on from.
            self.last = self.ready;
            self.newest = (self.newest + 1) % LUMAS;
            self.lumas = (self.lumas + 1).min(LUMAS);
        }
        self.ready = false;
    }

    /// Picture `number` showed the same as the one before. False when it is not the newest any more.
    fn again(&mut self, number: u32) -> bool {
        let newest = self.ready && self.picture == Some(number);
        if newest {
            self.picture = None;
            self.kept[self.checked] = None;
            self.checked ^= 1;
        }
        newest
    }

    /// Where the motion of picture `number` is kept.
    fn motion(&self, number: u32) -> Option<usize> {
        self.kept.iter().position(|kept| *kept == Some(number))
    }

    /// The luma `back` pictures ago, or the oldest there is.
    fn luma(&self, back: usize) -> usize {
        (self.newest + LUMAS - back.min(self.lumas.saturating_sub(1))) % LUMAS
    }

    fn check(&mut self) {
        self.checked ^= 1;
        self.kept[self.checked] = self.picture;
        self.ready = true;
    }
}

struct Textures {
    lumas: [Kept; LUMAS],
    coarse: [Kept; 2],
    found: Kept,
    cells: Kept,
    hud: [Kept; 2],
    middle: Kept,
    filled: [Kept; 2],
    errors: Kept,
    gate: Kept,
    /// What `compare` said, one texel.
    compared: Kept,
    /// In turns, like the HUD: the held picture's is drawn from while the next one may be a repeat.
    motion: [Kept; 2],
}

/// Frame generation for pictures searched at one size.
pub struct Engine {
    context: ID3D11DeviceContext,
    deferred: ID3D11DeviceContext,
    passes: Passes,
    textures: Textures,
    finder: Finder,
    row: Row,
    size: (u32, u32),
    /// The flags the newest picture's check runs with, kept while a driver searches.
    less_camera: bool,
    /// A driver's answer for the newest picture, in a texture of the driver's search.
    vectors: Option<ID3D11ShaderResourceView>,
    /// The driver's search calls the loop's waker at its end.
    wakes: bool,
    clock: Clock,
    answers: Answers,
}

fn blocks(size: (u32, u32), edge: u32) -> (u32, u32) {
    (size.0.div_ceil(edge), size.1.div_ceil(edge))
}

impl Engine {
    /// For pictures searched at `size` (`frame_gen::search_size`), with a `finder` made for it.
    /// Gives the device's context nothing to do, so a device that allows threads may be handed
    /// this on another one.
    ///
    /// # Safety
    /// `device` is live.
    pub unsafe fn new(
        device: &ID3D11Device,
        size: (u32, u32),
        finder: Finder,
    ) -> Result<Self, String> {
        let (b, c) = (blocks(size, BLOCK as u32), blocks(size, CELL));
        // SAFETY: the caller's contract and owned outputs.
        unsafe {
            let luma = || Kept::new(device, size, LEVELS);
            let block = || Kept::new(device, b, 1);
            let cell = || Kept::new(device, c, 1);
            let textures = Textures {
                lumas: [luma()?, luma()?, luma()?, luma()?],
                coarse: [block()?, block()?],
                found: block()?,
                cells: cell()?,
                hud: [cell()?, cell()?],
                middle: Kept::new(device, (1, 1), 1)?,
                filled: [block()?, block()?],
                errors: block()?,
                gate: block()?,
                compared: Kept::new(device, (1, 1), 1)?,
                motion: [block()?, block()?],
            };
            let mut deferred = None;
            device
                .CreateDeferredContext(0, Some(&mut deferred))
                .map_err(fail("CreateDeferredContext"))?;
            Ok(Self {
                context: device
                    .GetImmediateContext()
                    .map_err(fail("GetImmediateContext"))?,
                deferred: deferred.ok_or("no deferred context")?,
                passes: Passes::new(device)?,
                textures,
                finder,
                row: Row::default(),
                size,
                less_camera: false,
                vectors: None,
                wakes: false,
                clock: Clock::new(device)?,
                answers: Answers::new(device)?,
            })
        }
    }

    pub fn search(&self) -> Search {
        self.finder.search()
    }

    /// Has a driver's search call `waker` at its end, where it can.
    pub fn wake(&mut self, waker: Waker) -> Result<(), String> {
        if let Finder::Driver(driver) = &mut self.finder {
            self.wakes = driver.wake(waker)?;
        }
        Ok(())
    }

    /// Whether it was made on `device` for pictures searched at `size`.
    pub fn is_for(&self, device: &ID3D11Device, size: (u32, u32)) -> bool {
        // SAFETY: a live context.
        let own = unsafe { self.context.GetDevice() };
        self.size == size && own.is_ok_and(|own| own == *device)
    }

    /// The newest picture can be moved on.
    pub fn ready(&self) -> bool {
        self.row.ready
    }

    /// A driver still searches, and nobody is told when it is done.
    pub fn polls(&self) -> bool {
        self.row.lumas >= 2 && !self.row.ready && !self.wakes
    }

    /// Takes picture `number`, which just went out, and searches its motion since the last different
    /// one. With `less_camera` Frame Warp moves the camera, and only what moves differently is kept. The own
    /// search is done with it at once, for the draws that follow on this device.
    ///
    /// # Safety
    /// `source` belongs to this device; called on the presenter's thread.
    pub unsafe fn feed(
        &mut self,
        number: u32,
        source: &Source,
        less_camera: bool,
        lock: Lock<'_>,
    ) -> Result<Fed, String> {
        self.row.next(number);
        self.answers.forget();
        self.less_camera = less_camera;
        // SAFETY: the caller's contract; the passes' textures are this device's.
        unsafe {
            self.deferred.ClearState();
            let luma = &self.textures.lumas[self.row.newest];
            self.passes.record_luma(
                &self.deferred,
                source.take(self.size),
                source.array,
                &source.view,
                &luma.write,
            )?;
            // The levels are made from what is no longer bound for writing.
            self.deferred.ClearState();
            self.deferred.GenerateMips(&luma.read);
            if self.row.lumas >= 2 && matches!(self.finder, Finder::Shader) {
                self.record_search()?;
                self.record_check()?;
                self.submit(lock)?;
                self.row.check();
                return Ok(Fed::Searching);
            }
            self.submit(lock)?;
            if let Finder::Driver(driver) = &mut self.finder {
                let luma = &self.textures.lumas[self.row.newest];
                let fed = driver.feed(Luma {
                    texture: &luma.texture,
                    view: &luma.read,
                })?;
                if fed == Fed::Busy {
                    // It starts anew with the next picture, and so does the ring.
                    self.row = Row::default();
                }
                return Ok(fed);
            }
        }
        Ok(Fed::First)
    }

    /// Looks whether a driver's search has answered, and checks its vectors if so. True once the
    /// newest picture can be moved on.
    ///
    /// # Safety
    /// Called on the presenter's thread.
    pub unsafe fn poll(&mut self) -> Result<bool, String> {
        if self.row.ready || self.row.lumas < 2 {
            return Ok(self.row.ready);
        }
        let Finder::Driver(driver) = &mut self.finder else {
            return Ok(false);
        };
        let Some(vectors) = driver.vectors()? else {
            return Ok(false);
        };
        self.vectors = Some(vectors);
        // SAFETY: the caller's contract; the vectors are on this device.
        unsafe {
            self.deferred.ClearState();
            self.record_check()?;
            self.submit(&mut |submit| submit())?;
        }
        self.row.check();
        Ok(true)
    }

    /// What the comparison of a picture with the last different one said, once it is known: its
    /// number, and `compare`'s two shares.
    ///
    /// # Safety
    /// Called on the presenter's thread.
    pub unsafe fn compared(&mut self) -> Option<(u32, [f32; 2])> {
        // SAFETY: the caller's contract.
        unsafe { self.answers.take(&self.context) }
    }

    /// Picture `number`, the newest, was the one before again: the next is compared with that one.
    pub fn again(&mut self, number: u32) {
        if self.row.again(number)
            && let Finder::Driver(driver) = &mut self.finder
        {
            driver.again();
        }
    }

    /// The next picture does not follow the last one.
    pub fn forget(&mut self) {
        self.row = Row::default();
        self.answers.forget();
        if let Finder::Driver(driver) = &mut self.finder {
            driver.forget();
        }
    }

    /// What a draw needs to move picture `number` on by `phase` picture periods: the newest, or the
    /// one that is there again. None when its motion is not known, or not any more.
    pub fn moved(&self, number: u32, phase: f32) -> Option<draw::Moved> {
        let kept = self.row.motion(number).filter(|_| phase > 0.0)?;
        let part = |edge: u32| {
            let (across, down) = blocks(self.size, edge);
            [
                self.size.0 as f32 / (across * edge) as f32,
                self.size.1 as f32 / (down * edge) as f32,
            ]
        };
        let ([bx, by], [cx, cy]) = (part(BLOCK as u32), part(CELL));
        Some(draw::Moved {
            motion: self.textures.motion[kept].read.clone(),
            still: self.textures.hud[kept].read.clone(),
            phase,
            grid: [bx, by, cx, cy],
            drawn: Default::default(),
        })
    }

    /// The GPU time of the last picture's luma, search and check that finished since the last
    /// call. A driver's own part of the card is not in it.
    ///
    /// # Safety
    /// Called on the presenter's thread.
    pub unsafe fn took(&mut self) -> Option<Duration> {
        // SAFETY: the caller's contract.
        unsafe { self.clock.read(&self.context) }
    }

    /// The search's own answer for the newest picture.
    fn found(&self) -> &ID3D11ShaderResourceView {
        self.vectors.as_ref().unwrap_or(&self.textures.found.read)
    }

    fn constants(&self, level: u32) -> Constants {
        Constants {
            size: [self.size.0 as f32, self.size.1 as f32],
            level,
            flags: if self.row.last { LAST } else { 0 }
                | if self.less_camera { LESS_CAMERA } else { 0 }
                | if self.search() == Search::Direct3D12 {
                    passes::DRIVER_GRID
                } else {
                    0
                },
        }
    }

    /// The own search, from coarse to fine, into `found`.
    unsafe fn record_search(&self) -> Result<(), String> {
        let t = &self.textures;
        let (newest, before) = (
            &t.lumas[self.row.luma(0)].read,
            &t.lumas[self.row.luma(1)].read,
        );
        let last = &t.filled[self.row.checked].read;
        // (level, what it goes on from, what it writes, pixels a group)
        let steps = [
            (4, &t.coarse[1], &t.coarse[0], 1024),
            (3, &t.coarse[0], &t.coarse[1], 512),
            (2, &t.coarse[1], &t.coarse[0], 256),
            (1, &t.coarse[0], &t.coarse[1], 128),
            (0, &t.coarse[1], &t.found, 128),
        ];
        for (level, from, to, pixels) in steps {
            // SAFETY: this device's textures on the presenter's thread.
            unsafe {
                self.passes.record(
                    &self.deferred,
                    Pass::Search,
                    self.constants(level),
                    &[newest, before, &from.read, last],
                    &to.write,
                    blocks(self.size, pixels),
                )?;
            }
        }
        Ok(())
    }

    /// The check of what was found, into the newest HUD, vectors and motion.
    unsafe fn record_check(&mut self) -> Result<(), String> {
        let t = &self.textures;
        let luma = |back| &t.lumas[self.row.luma(back)].read;
        let found = self.found();
        let (was, is) = (self.row.checked, self.row.checked ^ 1);
        let cells = blocks(self.size, CELL);
        let by_cell = blocks(cells, 8);
        let by_block = blocks(blocks(self.size, BLOCK as u32), 8);
        let (hud, filled) = (&t.hud[is], &t.filled[is]);
        type Step<'a> = (
            Pass,
            Vec<&'a ID3D11ShaderResourceView>,
            &'a Kept,
            (u32, u32),
        );
        let steps: [Step<'_>; 8] = [
            (
                Pass::Cells,
                vec![luma(0), luma(1), luma(2), luma(3)],
                &t.cells,
                // A group writes 2 x 2 of them.
                blocks(cells, 2),
            ),
            (
                Pass::Hud,
                vec![&t.cells.read, &t.hud[was].read],
                hud,
                by_cell,
            ),
            (Pass::Middle, vec![found, &hud.read], &t.middle, (1, 1)),
            (
                Pass::Fill,
                vec![
                    found,
                    &hud.read,
                    &t.middle.read,
                    luma(1),
                    luma(0),
                    &t.filled[was].read,
                ],
                filled,
                by_block,
            ),
            (
                Pass::Errors,
                vec![luma(0), luma(1), &filled.read],
                &t.errors,
                by_block,
            ),
            (
                Pass::Gate,
                vec![&t.errors.read, &filled.read, &t.filled[was].read],
                &t.gate,
                by_block,
            ),
            (
                Pass::Compare,
                vec![&t.errors.read, &t.gate.read],
                &t.compared,
                (1, 1),
            ),
            (
                Pass::Finish,
                vec![&filled.read, &t.gate.read, &t.middle.read],
                &t.motion[is],
                by_block,
            ),
        ];
        for (pass, read, written, groups) in steps {
            // SAFETY: this device's textures on the presenter's thread.
            unsafe {
                self.passes.record(
                    &self.deferred,
                    pass,
                    self.constants(0),
                    &read,
                    &written.write,
                    groups,
                )?;
            }
        }
        // SAFETY: as above.
        unsafe {
            (self.answers).record(&self.deferred, &t.compared.texture, self.row.picture);
        }
        Ok(())
    }

    /// Hands what was recorded to the card, timed.
    unsafe fn submit(&mut self, lock: Lock<'_>) -> Result<(), String> {
        let mut commands = None;
        // SAFETY: both contexts are live on this thread.
        unsafe {
            if let Err(e) = self.deferred.FinishCommandList(false, Some(&mut commands)) {
                self.deferred.ClearState();
                return Err(format!("frame generation's FinishCommandList: {e}"));
            }
            let commands = commands.ok_or("no command list")?;
            let mut ran = false;
            lock(&mut || {
                self.clock.begin(&self.context);
                self.context.ExecuteCommandList(&commands, true);
                self.clock.end(&self.context);
                // Now, not with the next present: the card is idle until then.
                self.context.Flush();
                ran = true;
            });
            if ran {
                Ok(())
            } else {
                Err("the decoder kept its device".into())
            }
        }
    }
}

#[cfg(test)]
mod tests;
