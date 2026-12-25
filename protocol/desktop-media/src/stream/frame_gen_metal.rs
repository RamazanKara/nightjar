//! Frame generation on macOS, iOS, iPadOS and tvOS (docs/designs/42-frame-generation.md): which
//! compute passes run on which textures. [`native`] runs them.
//!
//! After a real picture went out, its luma is taken, the motion since the one before is searched, by
//! our own shader or by VideoToolbox (`frame_gen_vt`), and the check decides what may move. All of it
//! runs on a queue of its own and nobody waits for it: a refresh that comes before it is done shows the
//! picture as it came. For a refresh to fill, two passes write the picture moved on, in the planes and
//! the format the decoder uses, and SDL draws it as it draws a decoded one. So colours, HDR, MetalFX
//! and Frame Warp treat both alike.

use nightjar_core::frame_gen::{
    BLOCK, TEST_HEIGHT, TEST_WIDTH, Vector, score, search_size, search_sizes,
};

#[cfg(any(target_os = "macos", target_os = "ios", target_os = "tvos"))]
pub mod native;

/// The shaders, in the order [`native`] compiles them. The first two are ours
/// (`frame_gen_planes.hlsl`), the others every platform's (`frame_gen/passes.hlsl`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(i32)]
pub enum Shader {
    Luma,
    Moved,
    Search,
    Cells,
    Hud,
    Middle,
    Fill,
    Errors,
    Gate,
    Finish,
    Compare,
}

/// Every shader with its Metal source, made by `metal/generate.py` and `frame_gen/generate.py`.
pub const SHADERS: [(Shader, &str); 11] = [
    (Shader::Luma, include_str!("../metal/frame_gen_luma.metal")),
    (
        Shader::Moved,
        include_str!("../metal/frame_gen_moved.metal"),
    ),
    (Shader::Search, include_str!("../frame_gen/search.metal")),
    (Shader::Cells, include_str!("../frame_gen/cells.metal")),
    (Shader::Hud, include_str!("../frame_gen/hud.metal")),
    (Shader::Middle, include_str!("../frame_gen/middle.metal")),
    (Shader::Fill, include_str!("../frame_gen/fill.metal")),
    (Shader::Errors, include_str!("../frame_gen/errors.metal")),
    (Shader::Gate, include_str!("../frame_gen/gate.metal")),
    (Shader::Finish, include_str!("../frame_gen/finish.metal")),
    (Shader::Compare, include_str!("../frame_gen/compare.metal")),
];

/// `NJ_FG_MIPS` and `NJ_FG_FETCH`: not a shader but a copy.
const MIPS: i32 = -2;
const FETCH: i32 = -3;

/// The shaders' flags.
const LAST: u32 = 1;
const LESS_CAMERA: u32 = 2;

/// Lumas kept: the HUD is what stood still in all of them.
pub const LUMAS: usize = 4;
/// Results kept: the held picture's, one a draw may still read and one being made, which may turn out to
/// be the held picture's again.
pub const RESULTS: usize = 3;
/// The luma's levels, each half of the one before.
pub const LEVELS: u32 = 5;

/// The table's entries (`frame_gen_metal.m`).
const LUMA: i32 = 0;
const COARSE: i32 = LUMA + LUMAS as i32;
const FOUND: i32 = COARSE + 2;
const CELLS: i32 = FOUND + 1;
const HUD: i32 = CELLS + 1;
const MIDDLE: i32 = HUD + RESULTS as i32;
const FILLED: i32 = MIDDLE + 1;
const ERRORS: i32 = FILLED + 2;
const GATE: i32 = ERRORS + 1;
const MOTION: i32 = GATE + 1;
/// What [`Shader::Compare`] said, one texel.
const COMPARED: i32 = MOTION + RESULTS as i32;
const READ: i32 = 48;
const WRITE: i32 = 50;

/// `NJFrameGenPass`. The textures read are the first `inputs` up to a -1, the one written is numbered
/// after them.
#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Pass {
    pub pipeline: i32,
    pub inputs: [i32; 4],
    pub output: i32,
    pub groups: [u32; 2],
    pub in_a_row: u32,
    pub constants: [u32; 8],
}

/// A texture to make: its table entry, bytes a texel, size, levels, and whether the CPU reads or fills it.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Texture {
    pub index: u32,
    pub bytes: u32,
    pub size: (u32, u32),
    pub levels: u32,
    pub readable: bool,
}

/// The passes for pictures searched at one size.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Plan {
    pub size: (u32, u32),
}

fn groups((width, height): (u32, u32)) -> [u32; 2] {
    [width.div_ceil(8), height.div_ceil(8)]
}

impl Plan {
    /// For a stream of `width` x `height`. Never smaller than the test pictures, which every search
    /// has to pass at this size.
    pub fn new(width: u32, height: u32) -> Self {
        let (w, h) = search_size(width, height);
        Self {
            size: (w.max(TEST_WIDTH as u32), h.max(TEST_HEIGHT as u32)),
        }
    }

    /// The sizes a stream of `width` x `height` may be searched at, [`Plan::new`]'s first, then the smaller
    /// ones every platform tries on a chip that is too slow for it. One that would come out smaller than
    /// the test pictures is left out: stretched to them it would save little and show another shape.
    pub fn sizes(width: u32, height: u32) -> Vec<Self> {
        let first = Self::new(width, height);
        let smaller = search_sizes(width, height).into_iter().skip(1);
        std::iter::once(first)
            .chain(
                smaller
                    .filter(|(w, h)| *w >= TEST_WIDTH as u32 && *h >= TEST_HEIGHT as u32)
                    .map(|size| Self { size }),
            )
            .collect()
    }

    /// The share of right vectors for test pictures of `first`'s size, which the luma pass made smaller
    /// for this one like a stream's own.
    pub fn score(&self, vectors: &[Vector], first: Self) -> f32 {
        let scale = [
            first.size.0 as f32 / self.size.0 as f32,
            first.size.1 as f32 / self.size.1 as f32,
        ];
        let vectors: Vec<Vector> = (vectors.iter())
            .map(|v| [v[0] * scale[0], v[1] * scale[1]])
            .collect();
        let block = (BLOCK as f32 * scale[0]).round() as usize;
        score(&vectors, self.blocks().0, block)
    }

    fn cells(&self, edge: u32) -> (u32, u32) {
        (self.size.0.div_ceil(edge), self.size.1.div_ceil(edge))
    }

    /// The vectors' columns and rows.
    pub fn blocks(&self) -> (usize, usize) {
        let (columns, rows) = self.cells(BLOCK as u32);
        (columns as usize, rows as usize)
    }

    pub fn textures(&self) -> Vec<Texture> {
        let blocks = self.cells(BLOCK as u32);
        let small = |index: i32, size| Texture {
            index: index as u32,
            bytes: 8,
            size,
            levels: 1,
            readable: false,
        };
        let mut all: Vec<_> = (0..LUMAS as i32)
            .map(|k| Texture {
                index: (LUMA + k) as u32,
                bytes: 1,
                size: self.size,
                levels: LEVELS,
                readable: false,
            })
            .collect();
        all.extend((0..2).map(|k| small(COARSE + k, blocks)));
        all.push(Texture {
            readable: true,
            ..small(FOUND, blocks)
        });
        all.push(small(CELLS, self.cells(8)));
        all.extend((0..RESULTS as i32).map(|k| small(HUD + k, self.cells(8))));
        all.push(small(MIDDLE, (1, 1)));
        all.extend([FILLED, FILLED + 1, ERRORS, GATE].map(|index| small(index, blocks)));
        all.extend((0..RESULTS as i32).map(|k| small(MOTION + k, blocks)));
        all.push(Texture {
            readable: true,
            ..small(COMPARED, (1, 1))
        });
        all
    }

    fn pass(&self, shader: Shader, inputs: [i32; 4], output: i32, size: (u32, u32)) -> Pass {
        Pass {
            pipeline: shader as i32,
            inputs,
            output,
            groups: groups(size),
            in_a_row: 0,
            constants: [
                (self.size.0 as f32).to_bits(),
                (self.size.1 as f32).to_bits(),
                0,
                0,
                0,
                0,
                0,
                0,
            ],
        }
    }

    /// The read picture's luma into `slot`, and into the written picture's too with `copy`, where
    /// VideoToolbox reads it.
    pub fn luma(&self, slot: usize, copy: bool) -> Vec<Pass> {
        let into = |output| self.pass(Shader::Luma, [READ, -1, -1, -1], output, self.size);
        let at = LUMA + slot as i32;
        let mut passes = vec![
            into(at),
            Pass {
                pipeline: MIPS,
                ..into(at)
            },
        ];
        if copy {
            passes.push(into(WRITE));
        }
        passes
    }

    /// Our own search, from coarse to fine. What a driver's search finds goes where its last pass writes
    /// ([`FOUND_AT`]).
    pub fn search(&self, pair: &Pair) -> Vec<Pass> {
        let [newest, before, ..] = pair.lumas.map(|slot| LUMA + slot as i32);
        let last = FILLED + (1 - pair.filled) as i32;
        (0..5)
            .map(|k| {
                let level = 4 - k;
                let output = if level == 0 { FOUND } else { COARSE + k % 2 };
                // The first pass has none before it: any texture will do.
                let coarser = COARSE + (k + 1) % 2;
                let edge = if level == 0 { 16 } else { 8 << level };
                let mut pass = self.pass(
                    Shader::Search,
                    [newest, before, coarser, last],
                    output,
                    self.cells(edge),
                );
                pass.constants[2] = level as u32;
                pass.constants[3] = pair.flags();
                pass
            })
            .collect()
    }

    /// What may move, and how far, into result `slot`, and whether the picture shows anything new, for the
    /// CPU to read. `last` is the result of the picture before; `less_camera` leaves the camera to Frame
    /// Warp.
    pub fn check(
        &self,
        pair: &Pair,
        slot: usize,
        last: Option<usize>,
        less_camera: bool,
    ) -> Vec<Pass> {
        let (cells, blocks) = (self.cells(8), self.cells(16));
        let lumas = pair.lumas.map(|slot| LUMA + slot as i32);
        let hud = HUD + slot as i32;
        let (filled, last_filled) = (
            FILLED + pair.filled as i32,
            FILLED + (1 - pair.filled) as i32,
        );
        let flags = if last.is_some() { pair.flags() } else { 0 };
        // Without a last one any texture will do, but never the one that is written.
        let last_hud = last.map_or(CELLS, |slot| HUD + slot as i32);
        let mut each_cell = self.pass(Shader::Cells, lumas, CELLS, cells);
        // A group for each 2 x 2 cells, not one texel a thread.
        each_cell.groups = [cells.0.div_ceil(2), cells.1.div_ceil(2)];
        let mut still = self.pass(Shader::Hud, [CELLS, last_hud, -1, -1], hud, cells);
        still.constants[3] = flags;
        let mut middle = self.pass(Shader::Middle, [FOUND, hud, -1, -1], MIDDLE, (1, 1));
        middle.in_a_row = 1;
        let mut gate = self.pass(
            Shader::Gate,
            [ERRORS, filled, last_filled, -1],
            GATE,
            blocks,
        );
        gate.constants[3] = flags;
        let mut finish = self.pass(
            Shader::Finish,
            [filled, GATE, MIDDLE, -1],
            MOTION + slot as i32,
            blocks,
        );
        finish.constants[3] = if less_camera { LESS_CAMERA } else { 0 };
        let mut compare = self.pass(Shader::Compare, [ERRORS, GATE, -1, -1], COMPARED, (1, 1));
        compare.in_a_row = 1;
        vec![
            each_cell,
            still,
            middle,
            self.pass(Shader::Fill, [FOUND, hud, MIDDLE, -1], filled, blocks),
            self.pass(
                Shader::Errors,
                [lumas[0], lumas[1], filled, -1],
                ERRORS,
                blocks,
            ),
            gate,
            finish,
            compare,
            self.fetch(COMPARED, (1, 1)),
        ]
    }

    /// Makes what a search found readable for the self-test.
    pub fn fetch_found(&self) -> Pass {
        self.fetch(FOUND, self.cells(16))
    }

    fn fetch(&self, what: i32, size: (u32, u32)) -> Pass {
        Pass {
            pipeline: FETCH,
            ..self.pass(Shader::Luma, [-1; 4], what, size)
        }
    }

    /// The read picture moved on by `phase` of result `slot`'s motion, into the written one. `planes`
    /// are the sizes of its two.
    pub fn moved(&self, slot: usize, phase: f32, planes: [(u32, u32); 2]) -> Vec<Pass> {
        let (blocks, cells) = (self.cells(16), self.cells(8));
        let part =
            |size: u32, cells: u32, edge: u32| (size as f32 / (cells * edge) as f32).to_bits();
        let constants = [
            phase.to_bits(),
            0,
            0,
            0,
            part(self.size.0, blocks.0, 16),
            part(self.size.1, blocks.1, 16),
            part(self.size.0, cells.0, 8),
            part(self.size.1, cells.1, 8),
        ];
        [0, 1]
            .map(|plane| Pass {
                constants,
                ..self.pass(
                    Shader::Moved,
                    [READ + plane, MOTION + slot as i32, HUD + slot as i32, -1],
                    WRITE + plane,
                    planes[plane as usize],
                )
            })
            .to_vec()
    }
}

/// The table entry of what a search found.
pub const FOUND_AT: u32 = FOUND as u32;
/// The one of what the comparison said.
pub const COMPARED_AT: u32 = COMPARED as u32;

/// More pictures apart than this, two pictures tell nothing about the next.
pub const MAX_SPAN: u32 = 3;

/// The pictures looked at so far: whose lumas are kept, and in which order.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct History {
    /// Slots of the last pictures, the newest first; the first `known` are there.
    slots: [usize; LUMAS],
    known: usize,
    number: u32,
    /// The filled vectors last written, and how many pictures they span, 0 for none.
    filled: usize,
    span: u32,
}

/// What to do with a picture.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Look {
    /// Where its luma goes.
    pub slot: usize,
    /// How to search, when there is a picture before it.
    pub search: Option<Pair>,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Pair {
    /// Every kept luma, the newest first; the oldest stands in for those not there yet.
    pub lumas: [usize; LUMAS],
    /// Which of the two filled vectors are written.
    pub filled: usize,
    /// The other ones are those of the picture before, over as many pictures.
    pub last: bool,
}

impl Pair {
    fn flags(&self) -> u32 {
        if self.last { LAST } else { 0 }
    }
}

impl History {
    /// The decoder's picture `number` goes on the screen.
    pub fn picture(&mut self, number: u32) -> Look {
        let span = number.wrapping_sub(self.number);
        if self.known > 0 && !(1..=MAX_SPAN).contains(&span) {
            *self = Self::default();
        }
        self.number = number;
        let slot = if self.known == 0 {
            0
        } else {
            (self.slots[0] + 1) % LUMAS
        };
        self.slots.copy_within(0..LUMAS - 1, 1);
        self.slots[0] = slot;
        self.known = (self.known + 1).min(LUMAS);
        let search = (self.known > 1).then(|| {
            let mut lumas = self.slots;
            let oldest = lumas[self.known - 1];
            lumas[self.known..].fill(oldest);
            self.filled = 1 - self.filled;
            Pair {
                lumas,
                filled: self.filled,
                last: std::mem::replace(&mut self.span, span) == span,
            }
        });
        Look { slot, search }
    }

    /// The newest picture showed the same as the one before it, when the history was `before`: its luma
    /// and vectors give their places to the next, which is compared with that one.
    pub fn again(&mut self, before: Self) {
        *self = Self {
            number: self.number,
            ..before
        };
    }
}

/// A result slot no draw reads and that is not the `held` picture's.
pub fn free_result(held: Option<usize>, drawing: &[u32; RESULTS]) -> Option<usize> {
    (0..RESULTS).find(|slot| Some(*slot) != held && drawing[*slot] == 0)
}

/// Vectors as the RGBA16F texels a search's shader writes.
pub fn texels(vectors: &[[f32; 2]]) -> Vec<u16> {
    vectors
        .iter()
        .flat_map(|v| [to_half(v[0]), to_half(v[1]), 0, 0])
        .collect()
}

/// An IEEE half, for a vector's size: up to 65504, cut off below 2^-14.
fn to_half(value: f32) -> u16 {
    let bits = value.to_bits();
    let sign = (bits >> 16 & 0x8000) as u16;
    let exponent = (bits >> 23 & 0xFF) as i32 - 112;
    match exponent {
        ..=0 => sign,
        31.. => sign | 0x7BFF,
        _ => {
            // Rounded to the nearest; a carry moves into the exponent, as it should.
            let half = ((exponent as u32) << 10 | (bits >> 13 & 0x3FF)) + (bits >> 12 & 1);
            sign | half.min(0x7BFF) as u16
        }
    }
}

#[cfg(test)]
mod tests;
