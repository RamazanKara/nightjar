//! Frame generation's contract (`nightjar_core::frame_gen`) as a table of C functions for the
//! native renderers, which do the search and the drawing. Java hands its address over, as with
//! Frame Warp's (`frame_warp.rs`); `app/src/main/jni/frame_gen_api.h` declares the same layout.

use std::ffi::{CStr, c_char};
use std::time::Duration;

use nightjar_core::frame_gen::repeats::{self, Repeats};
use nightjar_core::frame_gen::{
    self, BLOCK, Method, Search, TEST_HEIGHT, TEST_WIDTH, Trial, Vector,
};

pub const API_VERSION: u32 = 4;

/// One search's answer to the test pictures (`FrameGenTrial`).
#[repr(C)]
#[derive(Clone, Copy)]
pub struct FrameGenTrial {
    pub search: i32,
    pub right: f32,
    pub took_ns: i64,
}

/// Every function is safe to call from any thread, those of one [`Repeats`] one at a time.
#[repr(C)]
pub struct FrameGenApi {
    pub version: u32,
    /// [`frame_gen::search_sizes`]: writes a width and a height for each, `room` of them at most, and
    /// returns how many it wrote.
    pub search_sizes:
        unsafe extern "C" fn(width: u32, height: u32, out: *mut u32, room: usize) -> usize,
    /// [`frame_gen::phase`].
    pub phase: extern "C" fn(since_ns: i64, period_ns: i64) -> f32,
    /// [`frame_gen::worth_it`]: 1 or 0.
    pub worth_it: extern "C" fn(stream_fps: f32, refresh_hz: f32) -> i32,
    /// [`frame_gen::test_pictures`]: writes `TEST_WIDTH * TEST_HEIGHT` bytes to each and returns
    /// 1, or 0 when `bytes` is another number.
    pub test_pictures:
        unsafe extern "C" fn(previous: *mut u8, newest: *mut u8, bytes: usize) -> i32,
    /// [`frame_gen::test_size`] for the size `width` x `height` out of `first`'s sizes: writes the
    /// width and the height.
    pub test_size: unsafe extern "C" fn(size: *const u32, first: *const u32, out: *mut u32),
    /// [`frame_gen::score_at`] of `count` vectors (two floats each) for test pictures of that size.
    pub score:
        unsafe extern "C" fn(vectors: *const f32, count: usize, width: u32, height: u32) -> f32,
    /// [`frame_gen::choose`] among trials at the same size, for the `method` asked for: the search to
    /// use, or -1 for none.
    pub choose: unsafe extern "C" fn(
        trials: *const FrameGenTrial,
        count: usize,
        refresh_ns: i64,
        method: i32,
    ) -> i32,
    /// [`Method::wants`]: 1, or 0 when `search` stands in for what was asked for.
    pub wants: extern "C" fn(method: i32, search: i32) -> i32,
    /// [`Search::name`], ended by a zero; "none" for an unknown one.
    pub search_name: extern "C" fn(search: i32) -> *const c_char,
    /// A new [`Repeats`], which `repeats_free` takes back.
    pub repeats_new: extern "C" fn() -> *mut Repeats,
    pub repeats_free: unsafe extern "C" fn(repeats: *mut Repeats),
    /// [`Repeats::expects`]: 1 or 0, as the other questions.
    pub repeats_expects: unsafe extern "C" fn(repeats: *const Repeats, bytes: u32) -> i32,
    /// [`Repeats::came`].
    pub repeats_came:
        unsafe extern "C" fn(repeats: *mut Repeats, number: u32, bytes: u32, again: i32),
    /// [`Repeats::told`].
    pub repeats_told: unsafe extern "C" fn(repeats: *mut Repeats, number: u32, again: i32),
    /// [`Repeats::goes_on`].
    pub repeats_go_on: unsafe extern "C" fn(repeats: *const Repeats) -> i32,
    /// [`Repeats::any`].
    pub repeats_any: unsafe extern "C" fn(repeats: *const Repeats) -> i32,
    /// [`repeats::is_new`].
    pub is_new: extern "C" fn(differ: f32, moved: f32) -> i32,
}

pub static API: FrameGenApi = FrameGenApi {
    version: API_VERSION,
    search_sizes: api_search_sizes,
    phase: api_phase,
    worth_it: api_worth_it,
    test_pictures: api_test_pictures,
    test_size: api_test_size,
    score: api_score,
    choose: api_choose,
    wants: api_wants,
    search_name: api_search_name,
    repeats_new: api_repeats_new,
    repeats_free: api_repeats_free,
    repeats_expects: api_repeats_expects,
    repeats_came: api_repeats_came,
    repeats_told: api_repeats_told,
    repeats_go_on: api_repeats_go_on,
    repeats_any: api_repeats_any,
    is_new: api_is_new,
};

/// The searches an Android renderer can have, with their codes (`FRAME_GEN_SEARCH_*`).
const SEARCHES: [(i32, Search, &CStr); 2] = [
    (0, Search::Shader, c"shader"),
    (1, Search::Qualcomm, c"Qualcomm motion estimation"),
];

/// How the motion is to be found, by its code (`FRAME_GEN_METHOD_*`): its place in [`Method::ALL`].
fn method(code: i32) -> Method {
    usize::try_from(code)
        .ok()
        .and_then(|code| Method::ALL.get(code).copied())
        .unwrap_or_default()
}

fn search(code: i32) -> Option<Search> {
    SEARCHES.iter().find(|s| s.0 == code).map(|s| s.1)
}

fn duration(ns: i64) -> Duration {
    Duration::from_nanos(u64::try_from(ns).unwrap_or(0))
}

/// # Safety
/// `out` is null or points at `room` pairs of writable numbers.
unsafe extern "C" fn api_search_sizes(
    width: u32,
    height: u32,
    out: *mut u32,
    room: usize,
) -> usize {
    if out.is_null() {
        return 0;
    }
    // SAFETY: `room` pairs, and a pair has a number's alignment.
    let out = unsafe { std::slice::from_raw_parts_mut(out.cast::<[u32; 2]>(), room) };
    let sizes = frame_gen::search_sizes(width, height);
    for (out, &(w, h)) in out.iter_mut().zip(&sizes) {
        *out = [w, h];
    }
    sizes.len().min(room)
}

/// # Safety
/// `size`, `first` and `out` are null or point at two numbers each, `out` at writable ones.
unsafe extern "C" fn api_test_size(size: *const u32, first: *const u32, out: *mut u32) {
    if size.is_null() || first.is_null() || out.is_null() {
        return;
    }
    // SAFETY: as this function's.
    unsafe {
        let pair = |p: *const u32| (*p, *p.add(1));
        let (w, h) = frame_gen::test_size(pair(size), pair(first));
        *out = w;
        *out.add(1) = h;
    }
}

extern "C" fn api_phase(since_ns: i64, period_ns: i64) -> f32 {
    frame_gen::phase(duration(since_ns), duration(period_ns))
}

extern "C" fn api_worth_it(stream_fps: f32, refresh_hz: f32) -> i32 {
    i32::from(frame_gen::worth_it(stream_fps, refresh_hz))
}

/// # Safety
/// `previous` and `newest` are null or have `bytes` writable bytes.
unsafe extern "C" fn api_test_pictures(previous: *mut u8, newest: *mut u8, bytes: usize) -> i32 {
    if previous.is_null() || newest.is_null() || bytes != TEST_WIDTH * TEST_HEIGHT {
        return 0;
    }
    let (before, now) = frame_gen::test_pictures();
    // SAFETY: both hold `bytes` bytes, and so do the pictures.
    unsafe {
        std::ptr::copy_nonoverlapping(before.as_ptr(), previous, before.len().min(bytes));
        std::ptr::copy_nonoverlapping(now.as_ptr(), newest, now.len().min(bytes));
    }
    1
}

/// # Safety
/// `vectors` is null or points at `count` pairs of floats.
unsafe extern "C" fn api_score(vectors: *const f32, count: usize, width: u32, height: u32) -> f32 {
    if vectors.is_null() || width.div_ceil(BLOCK as u32) as usize > count {
        return 0.0;
    }
    // SAFETY: `count` pairs, and a pair has a float's alignment.
    let vectors = unsafe { std::slice::from_raw_parts(vectors.cast::<Vector>(), count) };
    frame_gen::score_at(vectors, (width, height))
}

/// # Safety
/// `trials` is null or points at `count` trials.
unsafe extern "C" fn api_choose(
    trials: *const FrameGenTrial,
    count: usize,
    refresh_ns: i64,
    by: i32,
) -> i32 {
    if trials.is_null() {
        return -1;
    }
    // SAFETY: as this function's.
    let trials: Vec<Trial> = unsafe { std::slice::from_raw_parts(trials, count) }
        .iter()
        .filter_map(|t| {
            Some(Trial {
                search: search(t.search)?,
                size: (1, 1), // the same for all of them
                right: t.right,
                took: duration(t.took_ns),
            })
        })
        .collect();
    frame_gen::choose(&trials, duration(refresh_ns), method(by))
        .and_then(|chosen| SEARCHES.iter().find(|s| s.1 == chosen.search))
        .map_or(-1, |s| s.0)
}

extern "C" fn api_wants(by: i32, code: i32) -> i32 {
    i32::from(search(code).is_some_and(|search| method(by).wants(search)))
}

extern "C" fn api_search_name(search: i32) -> *const c_char {
    SEARCHES
        .iter()
        .find(|s| s.0 == search)
        .map_or(c"none", |s| s.2)
        .as_ptr()
}

extern "C" fn api_repeats_new() -> *mut Repeats {
    Box::into_raw(Box::default())
}

/// # Safety
/// `repeats` is null or from `api_repeats_new`, and not used again.
unsafe extern "C" fn api_repeats_free(repeats: *mut Repeats) {
    if !repeats.is_null() {
        // SAFETY: as this function's.
        drop(unsafe { Box::from_raw(repeats) });
    }
}

/// # Safety
/// `repeats` is null or from `api_repeats_new`; so for the four below.
unsafe extern "C" fn api_repeats_expects(repeats: *const Repeats, bytes: u32) -> i32 {
    // SAFETY: as this function's.
    unsafe { repeats.as_ref() }.map_or(0, |r| i32::from(r.expects(bytes)))
}

unsafe extern "C" fn api_repeats_came(repeats: *mut Repeats, number: u32, bytes: u32, again: i32) {
    // SAFETY: as `api_repeats_expects`, and nobody else uses it now.
    if let Some(repeats) = unsafe { repeats.as_mut() } {
        repeats.came(number, bytes, again != 0);
    }
}

unsafe extern "C" fn api_repeats_told(repeats: *mut Repeats, number: u32, again: i32) {
    // SAFETY: as `api_repeats_came`.
    if let Some(repeats) = unsafe { repeats.as_mut() } {
        repeats.told(number, again != 0);
    }
}

unsafe extern "C" fn api_repeats_go_on(repeats: *const Repeats) -> i32 {
    // SAFETY: as `api_repeats_expects`.
    unsafe { repeats.as_ref() }.map_or(1, |r| i32::from(r.goes_on()))
}

unsafe extern "C" fn api_repeats_any(repeats: *const Repeats) -> i32 {
    // SAFETY: as `api_repeats_expects`.
    unsafe { repeats.as_ref() }.map_or(0, |r| i32::from(r.any()))
}

extern "C" fn api_is_new(differ: f32, moved: f32) -> i32 {
    i32::from(repeats::is_new(differ, moved))
}

/// The address Java hands the native renderers.
pub fn api_address() -> i64 {
    &API as *const FrameGenApi as i64
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_names_are_the_contracts() {
        for (_, search, name) in SEARCHES {
            assert_eq!(name.to_str(), Ok(search.name()));
        }
    }

    #[test]
    fn the_table_answers_as_the_contract_does() {
        let mut sizes = [0u32; 8];
        let mut test = [0u32; 2];
        // SAFETY: room for four sizes, then for one, and two numbers for each of the test's.
        unsafe {
            assert_eq!((API.search_sizes)(3840, 2160, sizes.as_mut_ptr(), 4), 3);
            assert_eq!(sizes, [1920, 1080, 1280, 720, 960, 540, 0, 0]);
            assert_eq!(
                (API.search_sizes)(5120, 1440, sizes.as_mut_ptr(), 1),
                1,
                "no more than there is room for"
            );
            assert_eq!(sizes[..4], [1280, 360, 1280, 720]);
            (API.test_size)(
                [960, 540].as_ptr(),
                [1920, 1080].as_ptr(),
                test.as_mut_ptr(),
            );
        }
        assert_eq!(test, [320, 192]);
        assert!(((API.phase)(8_333_333, 16_666_667) - 0.5).abs() < 0.01);
        assert_eq!((API.phase)(-5, 16_666_667), 0.0, "before the picture");
        assert_eq!(
            ((API.worth_it)(60.0, 120.0), (API.worth_it)(60.0, 60.0)),
            (1, 0)
        );
    }

    #[test]
    fn the_test_pictures_need_their_exact_room() {
        let bytes = TEST_WIDTH * TEST_HEIGHT;
        let (mut previous, mut newest) = (vec![0u8; bytes], vec![0u8; bytes]);
        // SAFETY: both have at least the bytes named.
        unsafe {
            assert_eq!(
                (API.test_pictures)(previous.as_mut_ptr(), newest.as_mut_ptr(), bytes - 1),
                0
            );
            assert_eq!(
                (API.test_pictures)(previous.as_mut_ptr(), newest.as_mut_ptr(), bytes),
                1
            );
        }
        assert_eq!((previous, newest), frame_gen::test_pictures());
    }

    #[test]
    fn a_wrong_or_slow_search_is_not_chosen() {
        let trial = |search, right, took_ns| FrameGenTrial {
            search,
            right,
            took_ns,
        };
        let choose_by = |by, trials: &[FrameGenTrial]| {
            // SAFETY: a slice's own pointer and length.
            unsafe { (API.choose)(trials.as_ptr(), trials.len(), 8_333_333, by) }
        };
        let choose = |trials: &[FrameGenTrial]| choose_by(0, trials);
        let (shader, qualcomm) = (trial(0, 0.96, 1_600_000), trial(1, 1.0, 1_000_000));
        assert_eq!(choose(&[shader, qualcomm]), 1, "the faster of two");
        assert_eq!(choose(&[shader, trial(1, 0.0, 1_000_000)]), 0, "the other");
        assert_eq!(choose(&[trial(0, 0.96, 1_700_000)]), -1, "too slow");
        assert_eq!(choose(&[trial(9, 1.0, 1)]), -1, "no such search");

        // By hand: what was asked for first, up to a whole quarter of the refresh
        let slow = trial(0, 0.96, 2_000_000);
        assert_eq!(choose_by(1, &[slow, qualcomm]), 0, "ours, asked for");
        assert_eq!(choose_by(2, &[shader, qualcomm]), 1, "the chip's");
        assert_eq!(choose_by(2, &[shader]), 0, "ours stands in");
        assert_eq!(choose_by(2, &[slow]), -1, "but not when it is slow");
        let wants = |by| [0, 1, -1].map(|search| (API.wants)(by, search));
        assert_eq!([0, 1, 2].map(wants), [[1, 1, 0], [1, 0, 0], [0, 1, 0]]);
        assert_eq!(wants(9), wants(0), "an unknown one is automatic");
    }

    #[test]
    fn a_game_at_half_the_streams_rate_is_expected_to_go_on() {
        assert_eq!(((API.is_new)(0.2, 0.0), (API.is_new)(0.0, 0.0)), (1, 0));
        let repeats = (API.repeats_new)();
        // SAFETY: from `repeats_new` until `repeats_free`, on this thread.
        unsafe {
            assert_eq!((API.repeats_any)(repeats), 0);
            for number in 0..40 {
                let again = i32::from(number % 2 == 1);
                let expected = (API.repeats_expects)(repeats, 0);
                if number >= 20 {
                    assert_eq!(expected, again, "{number}");
                }
                (API.repeats_came)(repeats, number, 0, expected);
                (API.repeats_told)(repeats, number, again);
            }
            assert_eq!(
                ((API.repeats_any)(repeats), (API.repeats_go_on)(repeats)),
                (1, 1)
            );
            (API.repeats_came)(repeats, 40, 0, 0);
            (API.repeats_told)(repeats, 40, 1);
            assert_eq!((API.repeats_go_on)(repeats), 0, "the view stopped");
            (API.repeats_free)(repeats);
            (API.repeats_free)(std::ptr::null_mut());
        }
    }
}
