//! Reed-Solomon erasure coding over GF(2^8), bit-compatible with nanors as moonlight-common-c
//! uses it for video and audio FEC.
//!
//! Ported from nanors (MIT, Joseph Calderon) as vendored by moonlight-common-c (GPL-3.0,
//! Cameron Gutman and contributors). The field polynomial is 0x11d and the parity matrix is the
//! Cauchy matrix `p[j][i] = 1 / ((parity + i) ^ j)`; Moonlight audio replaces it with a fixed
//! OpenFEC matrix ([`ReedSolomon::with_parity_matrix`]).
//! Strip borrowing adapted on 2026-12-21 by RamazanKara's Rubylight
//! (<https://github.com/RamazanKara/Rubylight>).

mod simd;

pub use rubylight_wire::fec::FecError;
use std::mem::MaybeUninit;

use simd::{Kernel, axpy, axpy_n, scal};

/// nanors limit on data + parity shards.
pub const MAX_SHARDS: usize = 255;
/// Most erasures a decode solves for: no more than either the data or the parity shards.
const MAX_ERASURES: usize = MAX_SHARDS / 2;

/// The parity matrix GFE and Sunshine use for the 4+2 audio FEC blocks.
pub const AUDIO_PARITY_MATRIX: [u8; 8] = [0x77, 0x40, 0x38, 0x0e, 0xc7, 0xa7, 0x0d, 0x6c];

/// The GF(2^16) Leopard-RS code of a stream that negotiated it, past this code's 255 shards a
/// block and four blocks a frame.
pub use crate::fec_gf16::{Gf16Decoder, Gf16Frame, Gf16FrameAssembler};

/// The code that frames a stream's video.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum FecScheme {
    /// This module's GF(2^8) code, as every Moonlight host sends it.
    #[default]
    Gf8,
    /// GF(2^16) Leopard-RS ([`Gf16FrameAssembler`]).
    Gf16,
}

impl FecScheme {
    /// The scheme to ask for: GF(2^16) only when the host's DESCRIBE offered it
    /// (`rubylight_protocol::fec_gf16::DESCRIBE_ATTRIBUTE`) and this engine wants it. A host that
    /// offers nothing keeps GF(2^8), with no ANNOUNCE line.
    pub fn choose(offered: bool, wanted: bool) -> Self {
        if offered && wanted {
            Self::Gf16
        } else {
            Self::Gf8
        }
    }

    /// The ANNOUNCE line that asks for this scheme; none for GF(2^8).
    pub fn announce_line(self) -> Option<String> {
        use rubylight_protocol::fec_gf16::ANNOUNCE_ATTRIBUTE;
        (self == Self::Gf16).then(|| format!("a={ANNOUNCE_ATTRIBUTE}:1\r\n"))
    }

    /// The most data and parity shards one block of this scheme holds.
    pub fn max_block_shards(self) -> usize {
        use rubylight_protocol::fec_gf16::{MAX_BLOCK_DATA_SHARDS, MAX_BLOCK_PARITY_SHARDS};
        match self {
            Self::Gf8 => MAX_SHARDS,
            Self::Gf16 => MAX_BLOCK_DATA_SHARDS + MAX_BLOCK_PARITY_SHARDS,
        }
    }
}

const fn exp_log() -> ([u8; 512], [u8; 256]) {
    let mut exp = [0u8; 512];
    let mut log = [0u8; 256];
    let mut x: u16 = 1;
    let mut i = 0;
    while i < 255 {
        exp[i] = x as u8;
        exp[i + 255] = x as u8;
        log[x as usize] = i as u8;
        x <<= 1;
        if x & 0x100 != 0 {
            x ^= 0x11d;
        }
        i += 1;
    }
    exp[510] = exp[255];
    (exp, log)
}

const EXP_LOG: ([u8; 512], [u8; 256]) = exp_log();

const fn mul_table() -> [[u8; 256]; 256] {
    let (exp, log) = EXP_LOG;
    let mut table = [[0u8; 256]; 256];
    let mut a = 1;
    while a < 256 {
        let mut b = 1;
        while b < 256 {
            table[a][b] = exp[log[a] as usize + log[b] as usize];
            b += 1;
        }
        a += 1;
    }
    table
}

const fn inverse_table() -> [u8; 256] {
    let (exp, log) = EXP_LOG;
    let mut inv = [0u8; 256];
    let mut a = 1;
    while a < 256 {
        inv[a] = exp[255 - log[a] as usize];
        a += 1;
    }
    inv
}

static MUL: [[u8; 256]; 256] = mul_table();
/// `INV[0]` is 0, as in nanors.
static INV: [u8; 256] = inverse_table();

/// Multiplies two field elements.
pub fn gf_mul(a: u8, b: u8) -> u8 {
    MUL[a as usize][b as usize]
}

/// Mutable `shards[to]` and shared `shards[from]`; `to != from`.
fn pair<S: AsMut<[u8]> + AsRef<[u8]>>(
    shards: &mut [S],
    to: usize,
    from: usize,
) -> (&mut [u8], &[u8]) {
    debug_assert_ne!(to, from);
    if to < from {
        let (low, high) = shards.split_at_mut(from);
        (low[to].as_mut(), high[0].as_ref())
    } else {
        let (low, high) = shards.split_at_mut(to);
        (high[0].as_mut(), low[from].as_ref())
    }
}

/// `N` disjoint mutable output shards and one disjoint shared input shard (`N <= 4`).
fn strip_n<const N: usize, S: AsMut<[u8]> + AsRef<[u8]>>(
    shards: &mut [S],
    to: [usize; N],
    from: usize,
) -> ([&mut [u8]; N], &[u8]) {
    let mut order = [(0usize, 0usize); 5];
    let count = N + 1;
    debug_assert!(count <= 5);
    for i in 0..N {
        order[i] = (to[i], i);
    }
    order[N] = (from, N);
    for i in 1..count {
        let mut j = i;
        while j > 0 && order[j - 1].0 > order[j].0 {
            order.swap(j - 1, j);
            j -= 1;
        }
    }
    let mut out: [Option<&mut [u8]>; N] = [const { None }; N];
    let mut src: Option<&[u8]> = None;
    let mut rest = shards;
    let mut base = 0;
    for &(idx, slot) in &order[..count] {
        assert!(idx >= base, "duplicate shard index");
        let (_, tail) = rest.split_at_mut(idx - base);
        let (head, after) = tail.split_first_mut().expect("shard index in bounds");
        if slot == N {
            src = Some((*head).as_ref());
        } else {
            out[slot] = Some(head.as_mut());
        }
        rest = after;
        base = idx + 1;
    }
    (
        out.map(|shard| shard.expect("output shard")),
        src.expect("input shard"),
    )
}

/// [`pair`] with both slices checked to cover `len` bytes from this borrow.
fn pair_len<S: AsMut<[u8]> + AsRef<[u8]>>(
    shards: &mut [S],
    to: usize,
    from: usize,
    len: usize,
) -> Result<(&mut [u8], &[u8]), FecError> {
    let (to, from) = pair(shards, to, from);
    let to = to.get_mut(..len).ok_or(FecError::BadShards)?;
    let from = from.get(..len).ok_or(FecError::BadShards)?;
    Ok((to, from))
}

/// [`strip_n`] with every output and the input checked to cover `len` bytes from this borrow.
fn strip_n_len<const N: usize, S: AsMut<[u8]> + AsRef<[u8]>>(
    shards: &mut [S],
    to: [usize; N],
    from: usize,
    len: usize,
) -> Result<([&mut [u8]; N], &[u8]), FecError> {
    let (outs, src) = strip_n(shards, to, from);
    if outs.iter().any(|out| out.len() < len) {
        return Err(FecError::BadShards);
    }
    let src = src.get(..len).ok_or(FecError::BadShards)?;
    Ok((outs, src))
}

/// A code with fixed data and parity shard counts.
#[derive(Clone)]
pub struct ReedSolomon {
    data: usize,
    parity: usize,
    /// True when built with [`ReedSolomon::with_parity_matrix`] rather than the Cauchy matrix.
    custom: bool,
    /// `parity` rows of `data` coefficients.
    matrix: Vec<u8>,
}

impl ReedSolomon {
    /// The nanors code for `data` + `parity` shards; `None` outside nanors' limits
    /// (each count 1..=255, total at most 255).
    pub fn new(data: usize, parity: usize) -> Option<Self> {
        let mut code = Self {
            data: 0,
            parity: 0,
            custom: false,
            matrix: Vec::new(),
        };
        code.renew(data, parity).then_some(code)
    }

    /// Makes this the nanors code for `data` + `parity` shards, in the memory it has. False,
    /// and unchanged, outside nanors' limits.
    pub fn renew(&mut self, data: usize, parity: usize) -> bool {
        if data == 0 || parity == 0 || data + parity > MAX_SHARDS {
            return false;
        }
        if !self.custom && self.data == data && self.parity == parity {
            return true;
        }
        self.custom = false;
        self.data = data;
        self.parity = parity;
        let total = data * parity;
        self.matrix.clear();
        self.matrix.reserve(total);
        for j in 0..parity {
            self.matrix
                .extend((0..data).map(|i| INV[(parity + i) ^ j]));
        }
        true
    }

    /// A code with an explicit row-major parity matrix (`parity` rows of `data` entries).
    pub fn with_parity_matrix(data: usize, parity: usize, matrix: &[u8]) -> Option<Self> {
        let mut code = Self::new(data, parity)?;
        if matrix.len() != data * parity {
            return None;
        }
        code.matrix.copy_from_slice(matrix);
        code.custom = true;
        Some(code)
    }

    pub fn data_shards(&self) -> usize {
        self.data
    }

    pub fn parity_shards(&self) -> usize {
        self.parity
    }

    fn check<S: AsRef<[u8]>>(&self, shards: &[S], len: usize) -> Result<(), FecError> {
        if len == 0
            || shards.len() < self.data + self.parity
            || shards[..self.data + self.parity]
                .iter()
                .any(|s| s.as_ref().len() < len)
        {
            return Err(FecError::BadShards);
        }
        Ok(())
    }

    /// Computes the parity shards `shards[data..data + parity]` from the first `len` bytes of
    /// the data shards.
    pub fn encode(&self, shards: &mut [&mut [u8]], len: usize) -> Result<(), FecError> {
        self.check(shards, len)?;
        let kernel = Kernel::best();
        let (data, parity) = shards.split_at_mut(self.data);
        for out in parity.iter_mut() {
            out[..len].fill(0);
        }
        let mut row = 0;
        while row + 4 <= self.parity {
            let r0 = row * self.data;
            let (p0, rest) = parity[row..row + 4].split_first_mut().unwrap();
            let (p1, rest) = rest.split_first_mut().unwrap();
            let (p2, rest) = rest.split_first_mut().unwrap();
            let p3 = &mut rest[0];
            let mut outs = [
                &mut p0[..len],
                &mut p1[..len],
                &mut p2[..len],
                &mut p3[..len],
            ];
            for (col, input) in data.iter().enumerate() {
                axpy_n(
                    kernel,
                    &mut outs,
                    &input[..len],
                    [
                        self.matrix[r0 + col],
                        self.matrix[r0 + self.data + col],
                        self.matrix[r0 + 2 * self.data + col],
                        self.matrix[r0 + 3 * self.data + col],
                    ],
                );
            }
            row += 4;
        }
        for (r, out) in parity[row..self.parity].iter_mut().enumerate() {
            let coeffs = &self.matrix[(row + r) * self.data..(row + r + 1) * self.data];
            let out = &mut out[..len];
            for (input, &u) in data.iter().zip(coeffs) {
                axpy(kernel, out, &input[..len], u);
            }
        }
        Ok(())
    }

    /// Recovers the data shards marked missing in `missing` (one flag per shard, data first)
    /// from the received data and parity shards, like `reed_solomon_decode`. Missing parity
    /// shards are not rebuilt and need not be sized. Allocates nothing.
    pub fn decode<S: AsMut<[u8]> + AsRef<[u8]>>(
        &self,
        shards: &mut [S],
        missing: &[bool],
        len: usize,
    ) -> Result<(), FecError> {
        self.decode_with(Kernel::best(), shards, missing, len)
    }

    /// [`decode`](Self::decode) on the given unit, which the tests use to check every kernel
    /// against the scalar tables.
    fn decode_with<S: AsMut<[u8]> + AsRef<[u8]>>(
        &self,
        kernel: Kernel,
        shards: &mut [S],
        missing: &[bool],
        len: usize,
    ) -> Result<(), FecError> {
        let (ds, ts) = (self.data, self.data + self.parity);
        if len == 0
            || shards.len() < ts
            || missing.len() < ts
            || shards[..ts]
                .iter()
                .enumerate()
                .any(|(i, s)| (i < ds || !missing[i]) && s.as_ref().len() < len)
        {
            return Err(FecError::BadShards);
        }
        let mut erasures = [MaybeUninit::<u8>::uninit(); MAX_SHARDS];
        let mut colperm = [MaybeUninit::<u8>::uninit(); MAX_SHARDS];
        let mut rowperm = [MaybeUninit::<u8>::uninit(); MAX_SHARDS];
        let mut gaps = 0;
        for (i, _) in missing[..ds].iter().enumerate().filter(|(_, m)| **m) {
            erasures[gaps].write(i as u8);
            gaps += 1;
        }
        let mut j = 0;
        for slot in &mut colperm[..ds - gaps] {
            while missing[j] {
                j += 1;
            }
            slot.write(j as u8);
            j += 1;
        }
        for i in 0..gaps {
            // SAFETY: `erasures[i]` was initialized above for `i < gaps`.
            let erasure = unsafe { erasures[i].assume_init() };
            colperm[ds - gaps + i].write(erasure);
        }
        let mut j = ds;
        for i in 0..gaps {
            while j < ts && missing[j] {
                j += 1;
            }
            if j >= ts {
                return Err(FecError::TooFewShards);
            }
            rowperm[i].write((j - ds) as u8);
            // SAFETY: `erasures[i]` was initialized above for `i < gaps`.
            let erasure = unsafe { erasures[i].assume_init() } as usize;
            let (to, from) = pair_len(shards, erasure, j, len)?;
            to.copy_from_slice(from);
            j += 1;
        }
        // SAFETY: `colperm[..ds]` and `rowperm[..gaps]` were initialized above.
        let colperm = unsafe { std::slice::from_raw_parts(colperm.as_ptr().cast::<u8>(), ds) };
        let rowperm = unsafe { std::slice::from_raw_parts(rowperm.as_ptr().cast::<u8>(), gaps) };
        self.invert(kernel, shards, ds - gaps, len, colperm, rowperm)?;
        Ok(())
    }

    /// Eliminates the known columns `known` into the first `N` output erasures of `erased`/`rows`.
    fn eliminate_strip<const N: usize, S: AsMut<[u8]> + AsRef<[u8]>>(
        &self,
        kernel: Kernel,
        dst: &mut [S],
        len: usize,
        known: &[u8],
        erased: &[u8],
        rows: &[u8],
    ) -> Result<(), FecError> {
        let k = self.data;
        let src = &self.matrix;
        let to: [usize; N] = std::array::from_fn(|r| erased[r] as usize);
        let drs: [usize; N] = std::array::from_fn(|r| rows[r] as usize * k);
        #[cfg(target_arch = "x86_64")]
        if kernel.tiled_strip() {
            // The GFNI kernels keep the destination in registers across every known column.
            // Capture all output and source pointers from ONE `dst.iter_mut()` pass so
            // inline shard types (such as `[u8; 128]`) never reborrow the whole slice after
            // earlier pointers were taken, and check every borrowed slice against `len`.
            let mut coeffs = [[0u8; N]; MAX_SHARDS];
            let mut out_pos = [u8::MAX; MAX_SHARDS];
            for (r, &idx) in to.iter().enumerate() {
                if idx >= dst.len() || idx >= MAX_SHARDS || out_pos[idx] != u8::MAX {
                    return Err(FecError::BadShards);
                }
                out_pos[idx] = r as u8;
            }
            let mut known_pos = [u16::MAX; MAX_SHARDS];
            for (c, &col) in known.iter().enumerate() {
                let idx = col as usize;
                if idx >= dst.len()
                    || idx >= MAX_SHARDS
                    || out_pos[idx] != u8::MAX
                    || known_pos[idx] != u16::MAX
                {
                    return Err(FecError::BadShards);
                }
                known_pos[idx] = c as u16;
                for r in 0..N {
                    coeffs[c][r] = src[drs[r] + idx];
                }
            }
            let mut outs = [std::ptr::null_mut::<u8>(); N];
            let mut sources = [std::ptr::null::<u8>(); MAX_SHARDS];
            for (idx, shard) in dst.iter_mut().enumerate().take(MAX_SHARDS) {
                let r = out_pos[idx];
                if r != u8::MAX {
                    outs[r as usize] = shard
                        .as_mut()
                        .get_mut(..len)
                        .ok_or(FecError::BadShards)?
                        .as_mut_ptr();
                } else {
                    let c = known_pos[idx];
                    if c != u16::MAX {
                        sources[c as usize] = shard
                            .as_ref()
                            .get(..len)
                            .ok_or(FecError::BadShards)?
                            .as_ptr();
                    }
                }
            }
            // SAFETY: `to` and `known` were verified in-bounds and mutually disjoint above,
            // every pointer was taken from a distinct element of one `dst.iter_mut()` pass,
            // and every borrowed slice had at least `len` bytes.
            unsafe {
                simd::eliminate_strip(
                    kernel,
                    &sources[..known.len()],
                    &outs,
                    len,
                    &coeffs[..known.len()],
                );
            }
            return Ok(());
        }
        // Non-GFNI video strips (AVX2, SSSE3, NEON, scalar) amortize the disjoint output
        // borrows across all known columns instead of re-sorting and splitting `dst` per
        // column. Short strips and jumbo shards favor the direct loop.
        if N > 1 && known.len() >= 16 && len <= 2048 {
            let mut outs: [Option<&mut [u8]>; N] = [const { None }; N];
            let mut inputs: [Option<&S>; MAX_SHARDS] = [None; MAX_SHARDS];
            for (index, shard) in dst.iter_mut().take(MAX_SHARDS).enumerate() {
                if let Some(r) = to.iter().position(|&i| i == index) {
                    outs[r] = Some(shard.as_mut().get_mut(..len).ok_or(FecError::BadShards)?);
                } else {
                    inputs[index] = Some(shard);
                }
            }
            if outs.iter().any(Option::is_none) {
                return Err(FecError::BadShards);
            }
            let mut outs = outs.map(Option::unwrap);
            for &col in known {
                let col = col as usize;
                let from = inputs[col]
                    .ok_or(FecError::BadShards)?
                    .as_ref()
                    .get(..len)
                    .ok_or(FecError::BadShards)?;
                let coeffs: [u8; N] = std::array::from_fn(|r| src[drs[r] + col]);
                axpy_n(kernel, &mut outs, from, coeffs);
            }
            return Ok(());
        }
        for &col in known {
            let col = col as usize;
            let coeffs: [u8; N] = std::array::from_fn(|r| src[drs[r] + col]);
            let (mut outs, from) = strip_n_len(dst, to, col, len)?;
            axpy_n(kernel, &mut outs, from, coeffs);
        }
        Ok(())
    }

    /// nanors' `invert_mat`: eliminates the known columns from the copied parity rows, then
    /// solves the remaining `W x W` system in place.
    fn invert<S: AsMut<[u8]> + AsRef<[u8]>>(
        &self,
        kernel: Kernel,
        dst: &mut [S],
        v0: usize,
        len: usize,
        c: &[u8],
        d: &[u8],
    ) -> Result<(), FecError> {
        let k = self.data;
        let src = &self.matrix;
        let w = k - v0;
        if w == 0 {
            return Ok(());
        }
        // Each erasure took a parity shard, so `w` is at most the smaller shard count.
        debug_assert!(w <= MAX_ERASURES);
        let mut work = [MaybeUninit::<u8>::uninit(); MAX_ERASURES * MAX_ERASURES];
        for i in 0..w {
            let dr = d[i] as usize * k;
            for j in 0..w {
                work[i * w + j].write(src[dr + c[v0 + j] as usize]);
            }
        }
        // SAFETY: `work[..w * w]` was fully initialized above.
        let wrk = unsafe { std::slice::from_raw_parts_mut(work.as_mut_ptr().cast::<u8>(), w * w) };
        let (known, erased) = c.split_at(v0);
        let mut e = 0;
        while e + 4 <= w {
            self.eliminate_strip::<4, _>(kernel, dst, len, known, &erased[e..], &d[e..])?;
            e += 4;
        }
        match w - e {
            3 => self.eliminate_strip::<3, _>(kernel, dst, len, known, &erased[e..], &d[e..])?,
            2 => self.eliminate_strip::<2, _>(kernel, dst, len, known, &erased[e..], &d[e..])?,
            // The commonest case (one erasure): the tiled kernels load and store the single
            // destination once per tile across every known column, too.
            1 => self.eliminate_strip::<1, _>(kernel, dst, len, known, &erased[e..], &d[e..])?,
            _ => {}
        }
        // Four rows at a time share the pivot row: `axpy_n` then reads it once per strip, and
        // each strip's work-matrix and shard updates stay disjoint. Pivot order, the `w x w`
        // updates and the shard permutations are nanors' own.
        for x in 0..w {
            let u = INV[wrk[x * w + x] as usize];
            scal(kernel, &mut wrk[x * w + x..x * w + w], u);
            let pivot = c[v0 + x] as usize;
            let shard = dst
                .get_mut(pivot)
                .ok_or(FecError::BadShards)?
                .as_mut()
                .get_mut(..len)
                .ok_or(FecError::BadShards)?;
            scal(kernel, shard, u);
            let mut row = x + 1;
            while row + 4 <= w {
                let coeffs: [u8; 4] = std::array::from_fn(|i| wrk[(row + i) * w + x]);
                {
                    let (head, rest) = wrk.split_at_mut(row * w);
                    let source = &head[x * w..x * w + w];
                    let (r0, rest) = rest.split_at_mut(w);
                    let (r1, rest) = rest.split_at_mut(w);
                    let (r2, rest) = rest.split_at_mut(w);
                    axpy_n(kernel, &mut [r0, r1, r2, &mut rest[..w]], source, coeffs);
                }
                let (mut outs, from) = strip_n_len(
                    dst,
                    [
                        c[v0 + row] as usize,
                        c[v0 + row + 1] as usize,
                        c[v0 + row + 2] as usize,
                        c[v0 + row + 3] as usize,
                    ],
                    pivot,
                    len,
                )?;
                axpy_n(kernel, &mut outs, from, coeffs);
                row += 4;
            }
            for row in row..w {
                let u = wrk[row * w + x];
                let (pivot_row, rest) = wrk.split_at_mut(row * w);
                axpy(kernel, &mut rest[..w], &pivot_row[x * w..x * w + w], u);
                let (to, from) = pair_len(dst, c[v0 + row] as usize, pivot, len)?;
                axpy(kernel, to, from, u);
            }
        }
        for x in (0..w).rev() {
            let pivot = c[v0 + x] as usize;
            let mut row = 0;
            while row + 4 <= x {
                let coeffs: [u8; 4] = std::array::from_fn(|i| wrk[(row + i) * w + x]);
                let (mut outs, from) = strip_n_len(
                    dst,
                    [
                        c[v0 + row] as usize,
                        c[v0 + row + 1] as usize,
                        c[v0 + row + 2] as usize,
                        c[v0 + row + 3] as usize,
                    ],
                    pivot,
                    len,
                )?;
                axpy_n(kernel, &mut outs, from, coeffs);
                row += 4;
            }
            for row in row..x {
                let u = wrk[row * w + x];
                let (to, from) = pair_len(dst, c[v0 + row] as usize, pivot, len)?;
                axpy(kernel, to, from, u);
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::simd::NIBBLES;
    use super::*;

    fn shards(count: usize, len: usize, seed: u32) -> Vec<Vec<u8>> {
        let mut state = seed;
        (0..count)
            .map(|_| {
                (0..len)
                    .map(|_| {
                        state = state.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
                        (state >> 24) as u8
                    })
                    .collect()
            })
            .collect()
    }

    #[test]
    fn field_tables() {
        assert_eq!(EXP_LOG.0[8], 29);
        assert_eq!(INV[2], 142);
        for a in 1..=255u8 {
            assert_eq!(gf_mul(a, INV[a as usize]), 1);
        }
    }

    /// Every vector kernel this CPU runs.
    fn simd_kernels() -> Vec<Kernel> {
        #[cfg(target_arch = "x86_64")]
        {
            let mut kernels = Vec::new();
            if is_x86_feature_detected!("ssse3") {
                kernels.push(Kernel::Ssse3);
            }
            if is_x86_feature_detected!("avx2") {
                kernels.push(Kernel::Avx2);
                if is_x86_feature_detected!("gfni") {
                    kernels.push(Kernel::Avx2Gfni);
                }
            }
            if is_x86_feature_detected!("avx512f")
                && is_x86_feature_detected!("avx512bw")
                && is_x86_feature_detected!("avx512vl")
                && is_x86_feature_detected!("gfni")
            {
                kernels.push(Kernel::Avx512Gfni);
            }
            kernels
        }
        #[cfg(target_arch = "aarch64")]
        {
            vec![Kernel::Neon]
        }
        #[cfg(not(any(target_arch = "x86_64", target_arch = "aarch64")))]
        {
            Vec::new()
        }
    }

    /// Runs `axpy` and `scal` with `kernel` and with the scalar table loop on the same inputs.
    fn assert_matches_scalar(kernel: Kernel, a: &[u8], b: &[u8], u: u8) {
        let (mut want, mut got) = (a.to_vec(), a.to_vec());
        axpy(Kernel::Scalar, &mut want, b, u);
        axpy(kernel, &mut got, b, u);
        assert_eq!(got, want, "{kernel:?} axpy u {u} len {}", a.len());
        let (mut want, mut got) = (a.to_vec(), a.to_vec());
        scal(Kernel::Scalar, &mut want, u);
        scal(kernel, &mut got, u);
        assert_eq!(got, want, "{kernel:?} scal u {u} len {}", a.len());
    }

    #[test]
    fn nibble_tables_split_every_product() {
        for u in 0..=255usize {
            for b in 0..=255usize {
                let split = NIBBLES[u][0][b & 15] ^ NIBBLES[u][1][b >> 4];
                assert_eq!(split, MUL[u][b], "u {u} b {b}");
            }
        }
    }

    #[test]
    fn simd_matches_scalar_for_every_coefficient() {
        let kernels = simd_kernels();
        #[cfg(any(target_arch = "x86_64", target_arch = "aarch64"))]
        assert!(!kernels.is_empty());
        let set = shards(2, 1392 + 3, 11);
        for kernel in kernels {
            for u in 0..=255u8 {
                for len in [0, 1, 15, 16, 17, 31, 32, 33, 47, 48, 63, 64, 65, 1392] {
                    for offset in [0, 3] {
                        let a = &set[0][offset..offset + len];
                        let b = &set[1][3 - offset..3 - offset + len];
                        assert_matches_scalar(kernel, a, b, u);
                    }
                }
            }
        }
    }

    #[test]
    fn simd_matches_scalar_for_every_length() {
        let set = shards(2, 4100 + 3, 23);
        let mut state = 5u32;
        for kernel in simd_kernels() {
            for len in 0..=4100 {
                state = state.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
                let u = (state >> 24) as u8;
                let (offset_a, offset_b) = (len % 4, (len / 4) % 3);
                let a = &set[0][offset_a..offset_a + len];
                let b = &set[1][offset_b..offset_b + len];
                assert_matches_scalar(kernel, a, b, u);
            }
        }
    }

    #[test]
    fn recovers_any_erasures_up_to_parity() {
        for (data, parity) in [(1, 1), (4, 2), (10, 3), (40, 8), (200, 55)] {
            let code = ReedSolomon::new(data, parity).unwrap();
            let len = 37;
            let mut set = shards(data + parity, len, (data * 31 + parity) as u32);
            let original = set.clone();
            let mut refs: Vec<&mut [u8]> = set.iter_mut().map(|s| &mut s[..]).collect();
            code.encode(&mut refs, len).unwrap();
            let encoded = set.clone();
            let mut missing = vec![false; data + parity];
            for i in 0..parity {
                let lost = (i * 7 + 3) % (data + parity);
                missing[lost] = true;
                set[lost].fill(0xa5);
            }
            let mut refs: Vec<&mut [u8]> = set.iter_mut().map(|s| &mut s[..]).collect();
            code.decode(&mut refs, &missing, len).unwrap();
            assert_eq!(set[..data], original[..data]);
            assert_eq!(set[..data], encoded[..data]);
        }
    }

    #[test]
    fn rejects_too_many_erasures() {
        let code = ReedSolomon::new(4, 2).unwrap();
        let mut set = shards(6, 8, 1);
        let mut refs: Vec<&mut [u8]> = set.iter_mut().map(|s| &mut s[..]).collect();
        let missing = [true, true, false, false, true, false];
        assert_eq!(
            code.decode(&mut refs, &missing, 8),
            Err(FecError::TooFewShards)
        );
    }

    /// Microseconds per recovery of video-sized shards (1392 bytes, 20 % parity). Run in release:
    /// `cargo test --release -p nightjar-core --lib fec::tests::bench_recovery -- --ignored --nocapture`
    #[test]
    #[ignore = "benchmark; run in release with --ignored --nocapture"]
    fn bench_recovery() {
        // Small erasure counts are the common case and the one an inversion restructure could
        // regress without moving the large-count numbers; 8160 bytes is a jumbo shard.
        for (data, erasures, len) in [
            (100, 1, 1392),
            (100, 2, 1392),
            (100, 3, 1392),
            (100, 5, 1392),
            (100, 20, 1392),
            (200, 1, 1392),
            (200, 2, 1392),
            (200, 3, 1392),
            (200, 5, 1392),
            (200, 20, 1392),
            (200, 20, 8160),
        ] {
            let parity = data / 5;
            let code = ReedSolomon::new(data, parity).unwrap();
            let mut set = shards(data + parity, len, data as u32);
            let mut refs: Vec<&mut [u8]> = set.iter_mut().map(|s| &mut s[..]).collect();
            code.encode(&mut refs, len).unwrap();
            let encoded = set.clone();
            let mut missing = vec![false; data + parity];
            for i in 0..erasures {
                missing[i * data / erasures] = true;
            }
            let lost: Vec<usize> = (0..data).filter(|&i| missing[i]).collect();
            let iterations = (4_000_000 / (data * erasures)).max(1);
            let mut best = f64::MAX;
            for _ in 0..5 {
                let start = std::time::Instant::now();
                for _ in 0..iterations {
                    for &i in &lost {
                        set[i].fill(0);
                    }
                    code.decode(&mut set, &missing, len).unwrap();
                }
                let us = start.elapsed().as_secs_f64() * 1e6 / iterations as f64;
                best = best.min(us);
                assert_eq!(set, encoded);
            }
            println!(
                "data {data:3} erasures {erasures:2} shard {len:4}: {best:8.1} us per recovery"
            );
        }
    }

    #[test]
    fn limits_match_nanors() {
        assert!(ReedSolomon::new(0, 1).is_none());
        assert!(ReedSolomon::new(1, 0).is_none());
        assert!(ReedSolomon::new(200, 56).is_none());
        assert!(ReedSolomon::new(200, 55).is_some());
        assert!(ReedSolomon::with_parity_matrix(4, 2, &AUDIO_PARITY_MATRIX).is_some());
    }

    #[test]
    fn gf16_is_asked_for_only_when_offered_and_wanted() {
        assert_eq!(FecScheme::default(), FecScheme::Gf8);
        for (offered, wanted) in [(false, false), (false, true), (true, false)] {
            let scheme = FecScheme::choose(offered, wanted);
            assert_eq!(scheme, FecScheme::Gf8);
            assert_eq!(scheme.announce_line(), None);
            assert_eq!(scheme.max_block_shards(), MAX_SHARDS);
        }
        let gf16 = FecScheme::choose(true, true);
        assert_eq!(
            gf16.announce_line().as_deref(),
            Some("a=x-rl-video[0].fecGf16:1\r\n")
        );
        assert_eq!(gf16.max_block_shards(), 16_384);
    }

    #[test]
    fn tiled_axpy_matches_scalar_for_all_kernels_and_widths() {
        let set = shards(5, 1392 + 5, 41);
        for kernel in simd_kernels() {
            for len in [
                0, 1, 7, 8, 9, 15, 16, 17, 23, 24, 31, 32, 33, 48, 63, 64, 1392,
            ] {
                let src = &set[4][1..1 + len];
                for coeffs in [
                    [0u8, 1, 2, 255],
                    [1, 1, 1, 1],
                    [0, 0, 0, 0],
                    [13, 77, 142, 211],
                ] {
                    let mut want: [Vec<u8>; 4] = std::array::from_fn(|r| set[r][..len].to_vec());
                    let mut got = want.clone();
                    for r in 0..4 {
                        axpy(Kernel::Scalar, &mut want[r], src, coeffs[r]);
                    }
                    let [g0, g1, g2, g3] = &mut got;
                    axpy_n(
                        kernel,
                        &mut [
                            g0.as_mut_slice(),
                            g1.as_mut_slice(),
                            g2.as_mut_slice(),
                            g3.as_mut_slice(),
                        ],
                        src,
                        coeffs,
                    );
                    assert_eq!(got, want, "{kernel:?} axpy4 len {len} coeffs {coeffs:?}");
                }
            }
        }
    }

    /// Every coefficient of the field, as a 16 x 16 parity matrix: `matrix[i] == i`, so a strip
    /// over these rows and columns multiplies by every element `0..=255`, zero and one included.
    fn every_coefficient_code() -> ReedSolomon {
        let matrix: Vec<u8> = (0..=255).collect();
        ReedSolomon::with_parity_matrix(16, 16, &matrix).unwrap()
    }

    /// Runs [`ReedSolomon::eliminate_strip`] with `kernel` and with the scalar tables on the same
    /// shards, and compares every shard's bytes.
    fn assert_strip_matches_scalar<const N: usize>(
        code: &ReedSolomon,
        kernel: Kernel,
        shards: &[Vec<u8>],
        len: usize,
        known: &[u8],
        erased: [u8; N],
        rows: [u8; N],
    ) {
        let (mut want, mut got) = (shards.to_vec(), shards.to_vec());
        code.eliminate_strip::<N, _>(Kernel::Scalar, &mut want, len, known, &erased, &rows)
            .unwrap();
        code.eliminate_strip::<N, _>(kernel, &mut got, len, known, &erased, &rows)
            .unwrap();
        assert_eq!(
            got, want,
            "{kernel:?} strip N {N} len {len} known {known:?} erased {erased:?} rows {rows:?}"
        );
    }

    #[test]
    fn tiled_eliminate_strip_matches_scalar_for_every_kernel_coefficient_and_length() {
        let code = every_coefficient_code();
        let lengths = [
            0, 1, 2, 7, 8, 9, 15, 16, 17, 31, 32, 33, 47, 48, 49, 63, 64, 65, 127, 128, 129, 191,
            192, 193, 255, 256, 257, 1392, 8160,
        ];
        let set = shards(32, *lengths.last().unwrap(), 61);
        // Every data column of the matrix, and a sparse mix of them.
        let all: Vec<u8> = (0..16).collect();
        let sparse = [0u8, 5, 10, 15, 3, 7, 11];
        for kernel in simd_kernels() {
            for len in lengths {
                // Each parity row of the matrix in its turn, so every (row, column) pair of the
                // matrix multiplies once: its entries are 0..=255, zero and one included.
                for (erased, rows) in [
                    ([16u8, 17, 18, 19], [0u8, 1, 2, 3]),
                    ([20, 21, 22, 23], [4, 5, 6, 7]),
                    ([24, 25, 26, 27], [8, 9, 10, 11]),
                    ([31, 30, 29, 28], [15, 14, 13, 12]),
                ] {
                    assert_strip_matches_scalar::<4>(&code, kernel, &set, len, &all, erased, rows);
                    assert_strip_matches_scalar::<3>(
                        &code,
                        kernel,
                        &set,
                        len,
                        &all,
                        [erased[0], erased[1], erased[2]],
                        [rows[0], rows[1], rows[2]],
                    );
                    assert_strip_matches_scalar::<2>(
                        &code,
                        kernel,
                        &set,
                        len,
                        &all,
                        [erased[0], erased[1]],
                        [rows[0], rows[1]],
                    );
                    assert_strip_matches_scalar::<1>(
                        &code,
                        kernel,
                        &set,
                        len,
                        &all,
                        [erased[0]],
                        [rows[0]],
                    );
                }
                // A sparse strip, and no known column at all: the destinations keep their bytes.
                let erased = [16u8, 17, 18, 19];
                let rows = [0u8, 1, 2, 3];
                assert_strip_matches_scalar::<4>(&code, kernel, &set, len, &sparse, erased, rows);
                assert_strip_matches_scalar::<4>(&code, kernel, &set, len, &[], erased, rows);
            }
        }
    }

    #[test]
    fn batched_inversion_matches_scalar_for_every_kernel_and_erasure_count() {
        for (data, parity) in [(1, 1), (4, 2), (10, 3), (31, 4), (40, 8)] {
            let code = ReedSolomon::new(data, parity).unwrap();
            for len in [1, 7, 15, 17, 37, 1392] {
                for erasures in 1..=parity {
                    let mut set = shards(data + parity, len, (data * 131 + erasures) as u32);
                    let mut refs: Vec<&mut [u8]> = set.iter_mut().map(|s| &mut s[..]).collect();
                    code.encode(&mut refs, len).unwrap();
                    let encoded = set.clone();
                    let mut missing = vec![false; data + parity];
                    for i in 0..erasures {
                        missing[i * data / erasures] = true;
                    }
                    // Up to two parity shards lost as well, so the copied rows are not the
                    // first ones and missing parity needs no shard of its own.
                    for j in 0..(parity - erasures).min(2) {
                        missing[data + parity - 1 - j] = true;
                    }
                    let mut want = set.clone();
                    code.decode_with(Kernel::Scalar, &mut want, &missing, len)
                        .unwrap();
                    assert_eq!(want[..data], encoded[..data], "scalar recovery");
                    for kernel in simd_kernels() {
                        let mut got = set.clone();
                        code.decode_with(kernel, &mut got, &missing, len).unwrap();
                        assert_eq!(
                            got, want,
                            "{kernel:?} data {data} parity {parity} erasures {erasures} len {len}"
                        );
                    }
                }
            }
        }
    }

    /// A shard whose `AsRef`/`AsMut` returns its bytes on the first borrow and an empty slice
    /// on every later borrow, catching code that trusts a length from an earlier borrow.
    struct ShrinkingShard {
        bytes: Vec<u8>,
        borrowed: std::cell::Cell<bool>,
    }

    impl ShrinkingShard {
        fn new(bytes: Vec<u8>) -> Self {
            Self {
                bytes,
                borrowed: std::cell::Cell::new(false),
            }
        }

        fn first_borrow(&self) -> bool {
            !self.borrowed.replace(true)
        }
    }

    impl AsRef<[u8]> for ShrinkingShard {
        fn as_ref(&self) -> &[u8] {
            if self.first_borrow() {
                &self.bytes
            } else {
                &[]
            }
        }
    }

    impl AsMut<[u8]> for ShrinkingShard {
        fn as_mut(&mut self) -> &mut [u8] {
            if self.first_borrow() {
                &mut self.bytes
            } else {
                &mut []
            }
        }
    }

    #[test]
    fn decode_rejects_shards_that_shrink_after_their_first_borrow() {
        let code = ReedSolomon::new(4, 2).unwrap();
        let len = 8;
        let mut set = shards(6, len, 77);
        let mut refs: Vec<&mut [u8]> = set.iter_mut().map(|s| &mut s[..]).collect();
        code.encode(&mut refs, len).unwrap();
        let mut wrapped: Vec<ShrinkingShard> =
            set.into_iter().map(ShrinkingShard::new).collect();
        let missing = [true, false, false, false, false, false];
        assert_eq!(
            code.decode(&mut wrapped, &missing, len),
            Err(FecError::BadShards)
        );
    }

    #[test]
    fn elimination_rejects_shards_that_shrink_after_the_first_borrow() {
        let code = every_coefficient_code();
        let mut kernels = vec![Kernel::Scalar];
        kernels.extend(simd_kernels());
        for kernel in kernels {
            for len in [1usize, 8, 17, 1392] {
                let set = shards(32, len, 5);
                let mut wrapped: Vec<ShrinkingShard> = set
                    .into_iter()
                    .map(|bytes| {
                        let shard = ShrinkingShard::new(bytes);
                        // Spend the one full borrow so elimination's own borrow is empty.
                        let _ = shard.as_ref();
                        shard
                    })
                    .collect();
                let result = code.eliminate_strip::<1, _>(
                    kernel,
                    &mut wrapped,
                    len,
                    &[0, 1, 2, 3],
                    &[16],
                    &[0],
                );
                assert_eq!(result, Err(FecError::BadShards), "{kernel:?} len {len}");
            }
        }
    }

    #[test]
    fn inline_array_shards_recover_two_erasures_across_all_kernels() {
        let code = ReedSolomon::new(8, 4).unwrap();
        let len = 128;
        let mut expected = [[0u8; 128]; 12];
        for (i, shard) in expected.iter_mut().take(8).enumerate() {
            for (j, byte) in shard.iter_mut().enumerate() {
                *byte = ((i * 37 + j * 13 + 7) & 0xff) as u8;
            }
        }
        let mut refs: Vec<&mut [u8]> = expected.iter_mut().map(|s| s.as_mut_slice()).collect();
        code.encode(&mut refs, len).unwrap();

        let mut kernels = vec![Kernel::Scalar];
        kernels.extend(simd_kernels());
        for kernel in kernels {
            let mut inline_shards = expected;
            let mut missing = [false; 12];
            missing[1] = true;
            missing[5] = true;
            inline_shards[1].fill(0x55);
            inline_shards[5].fill(0xAA);
            code.decode_with(kernel, &mut inline_shards, &missing, len)
                .unwrap();
            assert_eq!(inline_shards[..8], expected[..8], "{kernel:?}");
        }
    }

    #[test]
    fn renew_reuses_same_shape_rebuilds_custom_and_decode_ignores_missing_parity_len() {
        let mut rs = ReedSolomon::with_parity_matrix(4, 2, &AUDIO_PARITY_MATRIX).unwrap();
        let custom = rs.matrix.clone();
        assert!(rs.renew(4, 2));
        assert_ne!(rs.matrix, custom, "custom matrix replaced by Cauchy");
        let cauchy = rs.matrix.clone();
        assert!(rs.renew(4, 2));
        assert_eq!(rs.matrix, cauchy);

        let len = 37;
        let mut set = shards(6, len, 99);
        let original = set.clone();
        let mut refs: Vec<&mut [u8]> = set.iter_mut().map(|s| &mut s[..]).collect();
        rs.encode(&mut refs, len).unwrap();
        // Drop data shard 1 and parity shard 5 (leaving parity shard 5 empty).
        let missing = [false, true, false, false, false, true];
        set[1].fill(0);
        set[5].clear();
        rs.decode(&mut set, &missing, len).unwrap();
        assert_eq!(set[..4], original[..4]);
    }
}
