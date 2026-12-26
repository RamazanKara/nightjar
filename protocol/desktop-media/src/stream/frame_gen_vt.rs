//! VideoToolbox's `VTMotionEstimationSession` as a search for frame generation
//! (`nightjar_core::frame_gen`, docs/designs/42-frame-generation.md): two pictures in, a small
//! picture of vectors out.
//!
//! Apple documents neither the vectors' pixel format nor their sign and unit. So nothing here
//! assumes them: [`numbers`] reads the formats that hold two numbers, and [`reading`] tries the
//! possible meanings on the pictures whose motion is known. A system that answers in none of them
//! is refused, as any search is that finds the wrong motion.
//!
//! Apple's other two do not fit. `VTOpticalFlowConfiguration` (macOS 15.4, iOS and tvOS 26) prepares
//! editing effects in both directions, by a model Apple itself calls expensive, and nothing promises
//! it keeps up with a stream. `VTLowLatencyFrameInterpolation` draws only between the last picture
//! and the newest one, so the newest would have to wait: the delay frame generation must not add.

use std::time::{Duration, Instant};

use nightjar_core::frame_gen::{BLOCK, MIN_RIGHT, Vector, score};

/// The search is asked for a vector for every so many pixels. For every 16 it answers in steps of 4
/// pixels only, too coarse to move a picture by; for every 4 to the pixel.
const FINE: usize = 4;

/// How long the system may take over a search before it counts as stuck. One takes a few milliseconds.
const STUCK: Duration = Duration::from_millis(500);
/// Between two looks no more than this counts: an app that was put to sleep did not wait.
const LOOK: Duration = Duration::from_millis(50);

/// The search the system was last asked for. Its answer may never come, or long after nobody waits for
/// it any more: then the pictures it was for are gone and other work uses its textures.
#[derive(Debug, Default)]
pub struct Asked {
    turn: u64,
    /// The last look at the one under way, and how long it was waited for until then.
    waits: Option<(Instant, Duration)>,
}

impl Asked {
    /// Another search begins: the number its answer has to give.
    pub fn begins(&mut self, now: Instant) -> u64 {
        self.turn += 1;
        self.waits = Some((now, Duration::ZERO));
        self.turn
    }

    /// The answer to search `turn` came: whether it is still waited for. Once.
    pub fn answered(&mut self, turn: u64) -> bool {
        turn == self.turn && self.give_up()
    }

    /// Nobody waits for the answer from here on. False when nobody did.
    pub fn give_up(&mut self) -> bool {
        self.waits.take().is_some()
    }

    /// A look at `now`. True once: when the search under way is stuck, and is given up.
    pub fn stuck(&mut self, now: Instant) -> bool {
        let Some((looked, waited)) = &mut self.waits else {
            return false;
        };
        *waited += now.saturating_duration_since(*looked).min(LOOK);
        *looked = now;
        *waited >= STUCK && self.give_up()
    }
}

/// The names of the formats CoreVideo has for two numbers a pixel.
const HALVES: u32 = u32::from_be_bytes(*b"2C0h");
const FLOATS: u32 = u32::from_be_bytes(*b"2C0f");
const SHORTS: u32 = u32::from_be_bytes(*b"2C16");
const BYTES: u32 = u32::from_be_bytes(*b"2C08");

/// A picture of vectors as the system hands it over.
#[derive(Clone, Copy, Debug)]
pub struct Raw<'a> {
    pub format: u32,
    pub bytes: &'a [u8],
    pub row_bytes: usize,
    pub width: usize,
    pub height: usize,
}

/// A format's four letters, for the log.
pub fn format_name(format: u32) -> String {
    format
        .to_be_bytes()
        .iter()
        .map(|b| match b {
            b' '..=b'~' => char::from(*b),
            _ => '?',
        })
        .collect()
}

/// An IEEE half as a float.
pub fn half(bits: u16) -> f32 {
    let sign = if bits & 0x8000 == 0 { 1.0 } else { -1.0 };
    let (exponent, fraction) = (i32::from(bits >> 10 & 0x1F), f32::from(bits & 0x3FF));
    sign * match exponent {
        0 => fraction * 2f32.powi(-24),
        31 if fraction == 0.0 => f32::INFINITY,
        31 => f32::NAN,
        // The same number with a float's places: there are a hundred thousand of them a picture.
        _ => f32::from_bits((exponent as u32 + 112) << 23 | u32::from(bits & 0x3FF) << 13),
    }
}

/// The two numbers of each block, in rows of `raw.width`. None for another format or a picture
/// that is shorter than it says.
pub fn numbers(raw: &Raw) -> Option<Vec<[f32; 2]>> {
    type Read = fn(&[u8]) -> f32;
    let (size, read): (usize, Read) = match raw.format {
        HALVES => (2, |b| half(u16::from_ne_bytes([b[0], b[1]]))),
        FLOATS => (4, |b| f32::from_ne_bytes([b[0], b[1], b[2], b[3]])),
        SHORTS => (2, |b| f32::from(i16::from_ne_bytes([b[0], b[1]]))),
        BYTES => (1, |b| f32::from(b[0] as i8)),
        _ => return None,
    };
    let row = raw.width * 2 * size;
    if row == 0 || raw.height == 0 || raw.row_bytes < row {
        return None;
    }
    let mut out = Vec::with_capacity(raw.width * raw.height);
    for y in 0..raw.height {
        let line = raw.bytes.get(y * raw.row_bytes..)?.get(..row)?;
        out.extend(line.chunks_exact(size * 2).map(|pair| {
            let at = [read(&pair[..size]), read(&pair[size..])];
            // Nothing was found there: the block stands still.
            if at.iter().all(|v| v.is_finite()) {
                at
            } else {
                [0.0; 2]
            }
        }));
    }
    Some(out)
}

/// The upper middle of sixteen finite components. Sort two halves with an eight-input
/// network. Paired in opposite order, the smallest of the eight maxima is number nine.
fn middle_of_16(mut v: [f32; 16]) -> f32 {
    for half in v.as_chunks_mut::<8>().0 {
        let mut order = |a: usize, b: usize| {
            let (x, y) = (half[a], half[b]);
            half[a] = x.min(y);
            half[b] = x.max(y);
        };
        order(0, 1);
        order(2, 3);
        order(4, 5);
        order(6, 7);
        order(0, 2);
        order(1, 3);
        order(4, 6);
        order(5, 7);
        order(1, 2);
        order(5, 6);
        order(0, 4);
        order(1, 5);
        order(2, 6);
        order(3, 7);
        order(2, 4);
        order(3, 5);
        order(1, 2);
        order(3, 4);
        order(5, 6);
    }
    (0..8)
        .map(|i| v[i].max(v[15 - i]))
        .fold(f32::INFINITY, f32::min)
}

/// One vector a block of [`BLOCK`] pixels from those for every [`FINE`], in rows of `columns`: the one
/// nearest to the middle each way, so a few that found something else do not count, and a block of two
/// motions gets one of them and no mixture.
pub fn by_block(fine: &[[f32; 2]], columns: usize) -> (Vec<[f32; 2]>, usize) {
    const EACH: usize = BLOCK / FINE;
    if columns == 0 {
        return (Vec::new(), 0);
    }
    let rows = fine.len() / columns;
    let middle = |bx: usize, by: usize| {
        let (mut all, mut count) = ([[0f32; 2]; EACH * EACH], 0);
        for y in by * EACH..rows.min((by + 1) * EACH) {
            for x in bx * EACH..columns.min((bx + 1) * EACH) {
                all[count] = fine[y * columns + x];
                count += 1;
            }
        }
        // Most blocks move as one.
        if all[..count].iter().all(|v| *v == all[0]) {
            return all[0];
        }
        let [x, y] = [0, 1].map(|axis| {
            let mut one = all.map(|v| v[axis]);
            if count == one.len() {
                return middle_of_16(one);
            }
            one[..count].sort_unstable_by(f32::total_cmp);
            one[count / 2]
        });
        // numbers() has already replaced non-finite vectors. Keep the first on a tie.
        let far = |v: [f32; 2]| (v[0] - x).abs() + (v[1] - y).abs();
        let mut nearest = all[0];
        for &v in &all[1..count] {
            if far(v) < far(nearest) {
                nearest = v;
            }
        }
        nearest
    };
    let wide = columns.div_ceil(EACH);
    let blocks = (0..rows.div_ceil(EACH))
        .flat_map(|by| (0..wide).map(move |bx| middle(bx, by)))
        .collect();
    (blocks, wide)
}

/// What one unit of the system's vectors means: pixels right and down, the contract's sign in it.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Reading {
    pub pixels: [f32; 2],
    name: &'static str,
}

impl std::fmt::Display for Reading {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let way = if self.pixels[0] > 0.0 {
            "from the picture before to the newest"
        } else {
            "from the newest picture back to the one before"
        };
        write!(f, "{}, {way}", self.name)
    }
}

impl Reading {
    pub fn vector(&self, number: [f32; 2]) -> Vector {
        [number[0] * self.pixels[0], number[1] * self.pixels[1]]
    }
}

/// The meanings a number can have in pictures of `width` x `height`.
fn readings(width: usize, height: usize) -> impl Iterator<Item = Reading> {
    let whole = [width as f32, height as f32];
    [
        ([1.0; 2], "pixels"),
        ([0.5; 2], "half pixels"),
        ([0.25; 2], "quarter pixels"),
        ([0.125; 2], "eighths of a pixel"),
        ([0.0625; 2], "sixteenths of a pixel"),
        (whole, "parts of the picture"),
    ]
    .into_iter()
    .flat_map(|(pixels, name)| {
        [1.0, -1.0].map(|way| Reading {
            pixels: [pixels[0] * way, pixels[1] * way],
            name,
        })
    })
}

/// What the numbers a search gave for the test pictures (in the top left of a picture of `width`
/// x `height`) mean, and the share of blocks it got right. The test pictures move in three ways, so
/// no two meanings pass. The best one that does not pass comes back as the error.
pub fn reading(
    found: &[[f32; 2]],
    columns: usize,
    width: usize,
    height: usize,
) -> Result<(Reading, f32), f32> {
    let best = readings(width, height)
        .map(|reading| {
            let vectors: Vec<Vector> = found.iter().map(|n| reading.vector(*n)).collect();
            (reading, score(&vectors, columns, BLOCK))
        })
        .max_by(|a, b| a.1.total_cmp(&b.1));
    match best {
        Some((reading, right)) if right >= MIN_RIGHT => Ok((reading, right)),
        other => Err(other.map_or(0.0, |(_, right)| right)),
    }
}

/// `found` (rows of `from.0`, `from.1` rows) on the shared passes' grid of `to` blocks: a system that
/// leaves out the part block at an edge gets its neighbour's vector there.
pub fn on_grid(
    found: &[[f32; 2]],
    from: (usize, usize),
    to: (usize, usize),
    reading: Reading,
) -> Vec<Vector> {
    if from.0 == 0 || from.1 == 0 || found.len() < from.0 * from.1 {
        return vec![[0.0; 2]; to.0 * to.1];
    }
    (0..to.1)
        .flat_map(|y| {
            let row = &found[y.min(from.1 - 1) * from.0..][..from.0];
            (0..to.0).map(move |x| reading.vector(row[x.min(from.0 - 1)]))
        })
        .collect()
}

#[cfg(any(target_os = "macos", target_os = "ios", target_os = "tvos"))]
pub mod native {
    //! The session itself, through `frame_gen_vt.m`.

    use std::ffi::c_void;
    use std::sync::{Mutex, MutexGuard, PoisonError};
    use std::time::{Duration, Instant};

    use super::{FINE, Raw, by_block, numbers};

    unsafe extern "C" {
        fn nj_fg_vt_available() -> bool;
        fn nj_fg_vt_new(
            width: u32,
            height: u32,
            block: i32,
            multi_pass: bool,
            status: *mut i32,
        ) -> *mut c_void;
        fn nj_fg_vt_formats(context: *mut c_void, out: *mut u32, most: usize) -> usize;
        fn nj_fg_vt_search(
            context: *mut c_void,
            previous: *mut c_void,
            newest: *mut c_void,
            found: Found,
            answer: *mut c_void,
        ) -> i32;
        fn nj_fg_vt_free(context: *mut c_void);
    }

    type Found = unsafe extern "C" fn(
        answer: *mut c_void,
        status: i32,
        format: u32,
        base: *const c_void,
        row_bytes: usize,
        width: usize,
        height: usize,
        took_ms: f64,
    );

    /// What a search answered, as the system's numbers, one pair a block.
    #[derive(Clone, Debug)]
    pub struct Answer {
        pub numbers: Vec<[f32; 2]>,
        pub columns: usize,
        pub rows: usize,
        pub format: u32,
        /// The columns and rows of the system's own picture.
        pub told: (usize, usize),
        /// Reading them included, which took `read_in`.
        pub took: Duration,
        pub read_in: Duration,
    }

    type Tell = Box<dyn FnOnce(Result<Answer, String>) + Send>;

    /// Whether this system has the search at all (macOS, iOS and tvOS 26).
    pub fn available() -> bool {
        // SAFETY: looks up symbols of a system library.
        unsafe { nj_fg_vt_available() }
    }

    /// A search for pictures of one size.
    pub struct Session {
        raw: Mutex<Handle>,
    }

    struct Handle(*mut c_void);

    // SAFETY: the session is a reference-counted CoreFoundation object, which no thread owns. Apple
    // does not say whether calls on it may overlap, so `Session`'s lock makes them take turns.
    unsafe impl Send for Handle {}

    impl Session {
        /// An answer never calls the session, so one that comes during a call does not wait for itself.
        fn handle(&self) -> MutexGuard<'_, Handle> {
            self.raw.lock().unwrap_or_else(PoisonError::into_inner)
        }
    }

    impl Session {
        pub fn new(width: u32, height: u32) -> Result<Self, String> {
            let mut status = 0;
            // SAFETY: `status` is a valid out-pointer.
            let raw = unsafe { nj_fg_vt_new(width, height, FINE as i32, false, &mut status) };
            if raw.is_null() {
                return Err(if available() {
                    format!("no session for {width}x{height} (status {status})")
                } else {
                    "this system does not have it".to_owned()
                });
            }
            Ok(Self {
                raw: Mutex::new(Handle(raw)),
            })
        }

        /// The pixel formats it reads as they are.
        pub fn formats(&self) -> Vec<u32> {
            let mut out = [0; 16];
            // SAFETY: `out` has room for as many as it says.
            let count = unsafe { nj_fg_vt_formats(self.handle().0, out.as_mut_ptr(), out.len()) };
            out[..count.min(out.len())].to_vec()
        }

        /// Looks for the motion from `previous` to `newest`; `tell` gets the answer on a thread of
        /// the system's.
        ///
        /// # Safety
        /// Both are live `CVPixelBufferRef`s of the session's size.
        pub unsafe fn search(
            &self,
            previous: *mut c_void,
            newest: *mut c_void,
            tell: impl FnOnce(Result<Answer, String>) + Send + 'static,
        ) -> Result<(), String> {
            let tell: Tell = Box::new(tell);
            let answer = Box::into_raw(Box::new(tell));
            // SAFETY: the caller's pictures are live; `answered` takes `answer` back exactly once.
            let status = unsafe {
                nj_fg_vt_search(self.handle().0, previous, newest, answered, answer.cast())
            };
            if status != 0 {
                // SAFETY: a refused search never calls `answered`.
                drop(unsafe { Box::from_raw(answer) });
                return Err(format!("the search was refused (status {status})"));
            }
            Ok(())
        }
    }

    impl Drop for Session {
        fn drop(&mut self) {
            // SAFETY: made by `nj_fg_vt_new`, freed once.
            unsafe { nj_fg_vt_free(self.handle().0) };
        }
    }

    unsafe extern "C" fn answered(
        answer: *mut c_void,
        status: i32,
        format: u32,
        base: *const c_void,
        row_bytes: usize,
        width: usize,
        height: usize,
        took_ms: f64,
    ) {
        // SAFETY: the box `search` handed over, taken back once.
        let tell = *unsafe { Box::from_raw(answer.cast::<Tell>()) };
        if status != 0 || base.is_null() {
            return tell(Err(format!("the search failed (status {status})")));
        }
        let begun = Instant::now();
        // SAFETY: the picture is locked for this call and as large as it says.
        let bytes = unsafe { std::slice::from_raw_parts(base.cast::<u8>(), row_bytes * height) };
        let raw = Raw {
            format,
            bytes,
            row_bytes,
            width,
            height,
        };
        tell(match numbers(&raw) {
            Some(fine) => {
                let (numbers, columns) = by_block(&fine, width);
                let read_in = begun.elapsed();
                Ok(Answer {
                    rows: numbers.len() / columns.max(1),
                    numbers,
                    columns,
                    format,
                    told: (width, height),
                    took: Duration::from_secs_f64((took_ms / 1000.0).max(0.0)) + read_in,
                    read_in,
                })
            }
            None => Err(format!(
                "it answers in a format Nightjar does not read ({}, {width}x{height}, {row_bytes} bytes a row)",
                super::format_name(format)
            )),
        });
    }
}

#[cfg(test)]
#[path = "frame_gen_vt_tests.rs"]
mod tests;
