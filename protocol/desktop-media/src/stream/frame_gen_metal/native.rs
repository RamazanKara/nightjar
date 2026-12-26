//! The engine: runs [`super::Plan`]'s passes on the GPU, asks VideoToolbox where that is the search,
//! and proves each search on the test pictures. Made on a thread of its own, since compiling the
//! shaders takes a while; used on the presenting thread, which it never makes wait.

use std::ffi::{CString, c_char, c_void};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, OnceLock, PoisonError};
use std::task::Poll;
use std::time::{Duration, Instant};

use super::{
    COMPARED_AT, FOUND_AT, History, LUMAS, Pass, Plan, RESULTS, SHADERS, Shader, free_result,
    texels,
};
use crate::stream::frame_gen_vt::native::{Answer, Session};
use crate::stream::frame_gen_vt::{self as vt, Asked, Reading};
use nightjar_core::frame_gen::{
    Method, Search, TEST_HEIGHT, TEST_WIDTH, Trial, Vector, choose, test_pictures, try_sizes,
};

/// `420v`, which VideoToolbox's search and the test pictures use.
pub const NV12: u32 = u32::from_be_bytes(*b"420v");
/// Predicted pictures SDL may still be drawing, and the one being made.
const OUTPUTS: usize = 3;
/// How long the self-test and the end of an engine wait for the GPU.
const LONGEST: Duration = Duration::from_secs(2);

type Done = unsafe extern "C" fn(answer: *mut c_void, ok: bool, gpu_ms: f64);
type Tell = Box<dyn FnOnce(bool, Duration) + Send>;

unsafe extern "C" {
    fn nj_fg_new(layer: *mut c_void, shared_queue: *mut c_void) -> *mut c_void;
    fn nj_fg_pipeline(
        context: *mut c_void,
        source: *const u8,
        length: usize,
        entry: *const c_char,
        why: *mut u8,
        room: usize,
    ) -> i32;
    fn nj_fg_texture(
        context: *mut c_void,
        index: u32,
        bytes: u32,
        width: u32,
        height: u32,
        mips: u32,
        readable: bool,
    ) -> bool;
    fn nj_fg_bytes(
        context: *mut c_void,
        index: u32,
        bytes: *mut c_void,
        row: usize,
        write: bool,
    ) -> bool;
    fn nj_fg_run(
        context: *mut c_void,
        drawing: bool,
        passes: *const Pass,
        count: usize,
        read: *mut c_void,
        write: *mut c_void,
        done: Done,
        answer: *mut c_void,
    ) -> bool;
    fn nj_fg_free(context: *mut c_void);
    fn nj_fg_picture(format: u32, width: u32, height: u32) -> *mut c_void;
    fn nj_fg_describe(
        picture: *mut c_void,
        format: *mut u32,
        width: *mut u32,
        height: *mut u32,
    ) -> bool;
    fn nj_fg_plane(
        picture: *mut c_void,
        plane: u32,
        bytes: *mut u8,
        row: usize,
        rows: usize,
        write: bool,
    ) -> bool;
    fn nj_vt_release_pixel_buffer(picture: *mut c_void);
}

/// A `CVPixelBufferRef` of our own.
pub struct Picture(*mut c_void);

// SAFETY: CoreVideo's pictures are reference-counted and may be used and released on any thread; who
// writes one is settled by the engine.
unsafe impl Send for Picture {}
// SAFETY: as above.
unsafe impl Sync for Picture {}

impl Picture {
    pub fn new(format: u32, (width, height): (u32, u32)) -> Result<Self, String> {
        // SAFETY: plain values.
        let raw = unsafe { nj_fg_picture(format, width, height) };
        if raw.is_null() {
            Err(format!(
                "no {width}x{height} picture in {}",
                vt::format_name(format)
            ))
        } else {
            Ok(Self(raw))
        }
    }

    pub fn as_ptr(&self) -> *mut c_void {
        self.0
    }

    /// Fills a plane with rows of `row` bytes, while nothing else uses the picture.
    pub fn fill(&self, plane: u32, bytes: &mut [u8], row: usize) -> bool {
        // SAFETY: `bytes` has as many whole rows as it says.
        unsafe {
            nj_fg_plane(
                self.0,
                plane,
                bytes.as_mut_ptr(),
                row,
                bytes.len() / row.max(1),
                true,
            )
        }
    }

    /// Reads a plane's rows back.
    #[cfg(test)]
    pub fn read(&self, plane: u32, row: usize, rows: usize) -> Option<Vec<u8>> {
        let mut bytes = vec![0; row * rows];
        // SAFETY: `bytes` has room for `rows` rows.
        unsafe { nj_fg_plane(self.0, plane, bytes.as_mut_ptr(), row, rows, false) }.then_some(bytes)
    }
}

impl Drop for Picture {
    fn drop(&mut self) {
        // SAFETY: made by `nj_fg_picture`, released once.
        unsafe { nj_vt_release_pixel_buffer(self.0) };
    }
}

/// A picture's format and size as the passes see it. None for one they cannot use.
///
/// # Safety
/// `picture` is null or a live `CVPixelBufferRef`.
pub unsafe fn describe(picture: *mut c_void) -> Option<(u32, (u32, u32))> {
    let (mut format, mut width, mut height) = (0, 0, 0);
    // SAFETY: the caller's picture, and valid out-pointers.
    unsafe { nj_fg_describe(picture, &mut format, &mut width, &mut height) }
        .then_some((format, (width, height)))
}

/// The sizes of a picture's two planes.
fn planes(format: u32, (width, height): (u32, u32)) -> [(u32, u32); 2] {
    let full = matches!(&format.to_be_bytes(), b"444v" | b"444f" | b"x444" | b"xf44");
    let chroma = if full {
        (width, height)
    } else {
        (width.div_ceil(2), height.div_ceil(2))
    };
    [(width, height), chroma]
}

/// The Metal objects.
struct Context(*mut c_void);

// SAFETY: Metal's devices, queues and pipelines may be used on any thread. The table of textures is
// filled only while no list is in work, and lists are made one at a time a queue.
unsafe impl Send for Context {}
// SAFETY: as above.
unsafe impl Sync for Context {}

impl Context {
    /// `tell` hears on a thread of Metal's how the list went, or was not called when this fails.
    ///
    /// # Safety
    /// `read` and `write` are null or live `CVPixelBufferRef`s.
    unsafe fn run(
        &self,
        drawing: bool,
        passes: &[Pass],
        read: *mut c_void,
        write: *mut c_void,
        tell: impl FnOnce(bool, Duration) + Send + 'static,
    ) -> Result<(), String> {
        let tell: Tell = Box::new(tell);
        let answer = Box::into_raw(Box::new(tell));
        // SAFETY: a live context, the caller's pictures, and `answer` taken back once by `finished`.
        let runs = unsafe {
            nj_fg_run(
                self.0,
                drawing,
                passes.as_ptr(),
                passes.len(),
                read,
                write,
                finished,
                answer.cast(),
            )
        };
        if runs {
            return Ok(());
        }
        // SAFETY: a list that does not run never calls `finished`.
        drop(unsafe { Box::from_raw(answer) });
        Err("the GPU took no work".to_owned())
    }

    /// What the comparison of the last check said, once its list is done.
    fn compared(&self) -> Result<[f32; 2], String> {
        let mut texel = [0u16; 4];
        // SAFETY: a live context; `texel` holds the whole texture, which nothing writes before the next
        // check.
        let read = unsafe { nj_fg_bytes(self.0, COMPARED_AT, texel.as_mut_ptr().cast(), 8, false) };
        read.then(|| [vt::half(texel[0]), vt::half(texel[1])])
            .ok_or_else(|| "the comparison cannot be read".to_owned())
    }

    /// How a list that ended with the check for `found` went, for [`Shared::end`].
    fn checked(&self, ok: bool, found: Found) -> Result<Option<(Found, [f32; 2])>, String> {
        if !ok {
            return Err(gpu_failed());
        }
        Ok(Some((found, self.compared()?)))
    }
}

impl Drop for Context {
    fn drop(&mut self) {
        // SAFETY: made by `nj_fg_new`, freed once. Lists in work keep what they use.
        unsafe { nj_fg_free(self.0) };
    }
}

unsafe extern "C" fn finished(answer: *mut c_void, ok: bool, gpu_ms: f64) {
    // SAFETY: the box `Context::run` handed over, taken back once.
    let tell = *unsafe { Box::from_raw(answer.cast::<Tell>()) };
    tell(ok, Duration::from_secs_f64((gpu_ms / 1000.0).max(0.0)));
}

/// VideoToolbox's search with pictures it can read.
struct VideoToolbox {
    session: Session,
    pictures: [Picture; LUMAS],
    reading: Reading,
}

/// What is known to move: the picture it belongs to, and where.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Found {
    number: u32,
    slot: usize,
}

#[derive(Default)]
struct State {
    busy: bool,
    /// VideoToolbox's part of the search in work.
    asked: Asked,
    /// The motion of the last picture that showed something new.
    held: Option<Found>,
    /// That of the one after it, which may show the same: with the shares [`Shader::Compare`] counted.
    newest: Option<(Found, [f32; 2])>,
    drawing: [u32; RESULTS],
    /// Why the search in use stopped working.
    failed: Option<String>,
    /// What the last search and check, and the last draw, took.
    search_took: Duration,
    draw_took: Duration,
}

/// Wakes the render loop, from any thread.
pub type Wake = Arc<dyn Fn() + Send + Sync>;

#[derive(Default)]
struct Shared {
    state: Mutex<State>,
    done: Condvar,
    wake: OnceLock<Wake>,
}

impl State {
    /// The motion of picture `number`, where it is kept.
    fn found(&self, number: u32) -> Option<Found> {
        let newest = self.newest.map(|(found, _)| found);
        [self.held, newest]
            .into_iter()
            .flatten()
            .find(|found| found.number == number)
    }
}

impl Shared {
    fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// The search in work ended, with a result or a reason.
    fn end(&self, result: Result<Option<(Found, [f32; 2])>, String>, took: Duration) {
        let mut state = self.lock();
        state.busy = false;
        match result {
            Ok(None) => {}
            Ok(newest) => {
                state.newest = newest;
                state.search_took = took;
            }
            Err(why) => state.failed = Some(why),
        }
        drop(state);
        self.done.notify_all();
        if let Some(wake) = self.wake.get() {
            wake();
        }
    }

    /// VideoToolbox's answer to search `turn` came. False for one that comes after it was given up: its
    /// textures have other work.
    fn answered(&self, turn: u64) -> bool {
        self.lock().asked.answered(turn)
    }

    /// Waits no longer for an answer of VideoToolbox's: another search may begin. Work on the GPU is
    /// always waited for.
    fn give_up(&self) {
        let mut state = self.lock();
        if state.asked.give_up() {
            state.busy = false;
        }
    }

    fn wait_idle(&self) -> bool {
        let state = self.lock();
        let (state, _) = self
            .done
            .wait_timeout_while(state, LONGEST, |state| {
                state.busy || state.drawing.iter().any(|n| *n > 0)
            })
            .unwrap_or_else(PoisonError::into_inner);
        !state.busy
    }
}

/// How long the last work took on the GPU (and in VideoToolbox), for the cost guard.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Took {
    pub search: Duration,
    pub draw: Duration,
}

/// Frame generation for one stream size.
pub struct Engine {
    context: Arc<Context>,
    /// The size pictures are searched at, and the largest there is for this stream.
    plan: Plan,
    first: Plan,
    history: History,
    /// What it was before the newest picture.
    before: History,
    shared: Arc<Shared>,
    search: Search,
    video_toolbox: Option<Arc<VideoToolbox>>,
    outputs: Vec<Picture>,
    output_shape: Option<(u32, (u32, u32))>,
    next_output: usize,
    /// Frame Warp moves the camera.
    pub less_camera: bool,
}

/// The device and the queues an engine works with, for the thread that makes it.
pub struct Screen(Context);

impl Screen {
    /// The system's own device and a queue of its own, for the tests.
    #[cfg(test)]
    pub fn own() -> Result<Self, String> {
        // SAFETY: null is allowed for both.
        unsafe { Self::new(std::ptr::null_mut(), std::ptr::null_mut()) }
    }

    /// Keeps the layer's device and the queue alive by itself.
    ///
    /// # Safety
    /// Null or a live `CAMetalLayer` and `id<MTLCommandQueue>` during this call.
    pub unsafe fn new(layer: *mut c_void, queue: *mut c_void) -> Result<Self, String> {
        // SAFETY: the caller's promise.
        let raw = unsafe { nj_fg_new(layer, queue) };
        if raw.is_null() {
            return Err("no Metal device".to_owned());
        }
        Ok(Self(Context(raw)))
    }
}

impl Engine {
    /// Compiles the shaders and makes the textures: tens of milliseconds, not on the presenting thread.
    pub fn new(Screen(context): Screen, width: u32, height: u32) -> Result<Self, String> {
        for (at, (shader, source)) in SHADERS.iter().enumerate() {
            let entry = CString::new(entry(*shader)).unwrap_or_default();
            let mut why = [0u8; 400];
            // SAFETY: a live context; the source and `why` are as long as they say.
            let index = unsafe {
                nj_fg_pipeline(
                    context.0,
                    source.as_ptr(),
                    source.len(),
                    entry.as_ptr(),
                    why.as_mut_ptr(),
                    why.len(),
                )
            };
            if index != at as i32 {
                let end = why.iter().position(|b| *b == 0).unwrap_or(why.len());
                return Err(format!(
                    "the {shader:?} shader: {}",
                    String::from_utf8_lossy(&why[..end])
                ));
            }
        }
        let plan = Plan::new(width, height);
        let engine = Self {
            context: Arc::new(context),
            plan,
            first: plan,
            history: History::default(),
            before: History::default(),
            shared: Arc::default(),
            search: Search::Shader,
            video_toolbox: None,
            outputs: Vec::new(),
            output_shape: None,
            next_output: 0,
            less_camera: false,
        };
        engine.make_textures()?;
        Ok(engine)
    }

    /// Makes the plan's textures, in place of others, while nothing is in work.
    fn make_textures(&self) -> Result<(), String> {
        for t in self.plan.textures() {
            // SAFETY: a live context.
            let made = unsafe {
                nj_fg_texture(
                    self.context.0,
                    t.index,
                    t.bytes,
                    t.size.0,
                    t.size.1,
                    t.levels,
                    t.readable,
                )
            };
            if !made {
                return Err(format!("no {}x{} texture", t.size.0, t.size.1));
            }
        }
        Ok(())
    }

    /// Searches pictures at this size from here on, with our own shader until another search is tried
    /// at it. Waits for the GPU: for the thread that makes the engine.
    pub fn search_at(&mut self, plan: Plan) -> Result<(), String> {
        if plan != self.plan {
            if !self.shared.wait_idle() {
                return Err("no answer in time".to_owned());
            }
            self.video_toolbox = None;
            self.search = Search::Shader;
            self.plan = plan;
            self.make_textures()?;
        }
        self.restart();
        Ok(())
    }

    /// Calls `wake` from here on whenever a search ended, on the thread it ended on.
    pub fn wakes(&self, wake: Wake) {
        let _ = self.shared.wake.set(wake);
    }

    /// Proves `search` on the test pictures through the way real ones go and times it, or says why
    /// it cannot run here. Waits for the GPU.
    pub fn try_search(&mut self, search: Search) -> Result<Trial, String> {
        let result = self.tried(search);
        self.restart();
        result
    }

    /// [`Engine::try_search`] with a line in the log. None when it cannot run here.
    fn try_and_say(&mut self, search: Search) -> Option<Trial> {
        let ((w, h), name) = (self.plan.size, search.name());
        match self.try_search(search) {
            Ok(trial) => {
                eprintln!(
                    "nightjar: frame generation: {name} at {w}x{h}: {:.0} % right in {:.2} ms",
                    trial.right * 100.0,
                    trial.took.as_secs_f64() * 1e3
                );
                Some(trial)
            }
            Err(why) => {
                eprintln!("nightjar: frame generation: {name} at {w}x{h}: {why}");
                None
            }
        }
    }

    fn tried(&mut self, search: Search) -> Result<Trial, String> {
        /// An idle GPU needs a while to reach its clocks; then the least time does not fall any more.
        const MOST: Duration = Duration::from_millis(250);
        const SETTLED: Duration = Duration::from_millis(60);
        const LEAST_ROUNDS: u32 = 4;
        if search == Search::VideoToolbox && self.video_toolbox.is_none() {
            let (width, height) = self.plan.size;
            // What its numbers mean shows on pictures nothing made smaller.
            let pictures = test_pair(width, height)?;
            self.video_toolbox = Some(Arc::new(ask_video_toolbox(width, height, &pictures)?));
        }
        self.use_search(search)?;
        self.restart();
        // As large as the stream's: the luma pass makes them smaller like its pictures.
        let pictures = test_pair(self.first.size.0, self.first.size.1)?;
        let mut best: Option<Trial> = None;
        let begun = Instant::now();
        let (mut rounds, mut fell) = (0, begun);
        // Each looks at the test pictures anew.
        while rounds < LEAST_ROUNDS || (begun.elapsed() < MOST && fell.elapsed() < SETTLED) {
            rounds += 1;
            self.history = History::default();
            for (number, picture) in pictures.iter().enumerate() {
                // SAFETY: a live picture of ours.
                unsafe { self.picture_at(number as u32 + 1, picture.as_ptr()) };
                if !self.shared.wait_idle() {
                    self.shared.give_up();
                    return Err("no answer in time".to_owned());
                }
            }
            if let Some(why) = self.shared.lock().failed.take() {
                return Err(why);
            }
            let took = self.shared.lock().search_took;
            let vectors = self.vectors()?;
            let right = self.plan.score(&vectors, self.first);
            if best.is_none_or(|b| took < b.took) {
                fell = Instant::now();
            }
            best = Some(best.map_or(
                Trial {
                    search,
                    size: self.plan.size,
                    right,
                    took,
                },
                |b| Trial {
                    search,
                    size: b.size,
                    right: b.right.min(right),
                    took: b.took.min(took),
                },
            ));
        }
        best.ok_or_else(|| "nothing was tried".to_owned())
    }

    /// Searches this way from the next picture on.
    pub fn use_search(&mut self, search: Search) -> Result<(), String> {
        match search {
            Search::Shader => {}
            Search::VideoToolbox if self.video_toolbox.is_some() => {}
            other => return Err(format!("{} is not here", other.name())),
        }
        self.search = search;
        Ok(())
    }

    /// Forgets the pictures seen: another scene, or a gap.
    pub fn restart(&mut self) {
        self.history = History::default();
        let mut state = self.shared.lock();
        (state.held, state.newest) = (None, None);
    }

    /// The vectors last searched, while nothing is in work.
    fn vectors(&self) -> Result<Vec<Vector>, String> {
        let (columns, rows) = self.plan.blocks();
        let mut bytes = vec![0u16; columns * rows * 4];
        let fetch = [self.plan.fetch_found()];
        let shared = self.shared.clone();
        shared.lock().busy = true;
        // SAFETY: no pictures.
        let asked = unsafe {
            self.context.run(
                false,
                &fetch,
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                move |ok, _| shared.end(ok.then_some(None).ok_or_else(gpu_failed), Duration::ZERO),
            )
        };
        if let Err(why) = asked {
            self.shared.lock().busy = false;
            return Err(why);
        }
        if !self.shared.wait_idle() {
            return Err("no answer in time".to_owned());
        }
        // SAFETY: `bytes` holds the whole texture, which nothing writes now.
        let read = unsafe {
            nj_fg_bytes(
                self.context.0,
                FOUND_AT,
                bytes.as_mut_ptr().cast(),
                columns * 8,
                false,
            )
        };
        if !read {
            return Err("the vectors cannot be read".to_owned());
        }
        Ok(bytes
            .as_chunks::<4>()
            .0
            .iter()
            .map(|t| [vt::half(t[0]), vt::half(t[1])])
            .collect())
    }

    /// The decoder's picture `number` went to the screen: looks how it moved, in the background, since the
    /// last one looked at that was not [`Engine::again`]. False for one left out: the one before is still
    /// looked at.
    ///
    /// # Safety
    /// `picture` is a live `CVPixelBufferRef`; it is retained as long as the GPU reads it.
    pub unsafe fn picture_at(&mut self, number: u32, picture: *mut c_void) -> bool {
        let (slot, last) = {
            let mut state = self.shared.lock();
            if state.busy || state.failed.is_some() {
                return false;
            }
            if let Some((found, _)) = state.newest.take() {
                state.held = Some(found);
            }
            // Always one left: at most one is drawn from while another is held.
            let last = state.held.map(|found| found.slot);
            match free_result(last, &state.drawing) {
                Some(slot) => (slot, last),
                None => return false,
            }
        };
        self.before = self.history;
        let look = self.history.picture(number);
        let video_toolbox = self
            .video_toolbox
            .clone()
            .filter(|_| self.search == Search::VideoToolbox);
        let mut passes = self.plan.luma(look.slot, video_toolbox.is_some());
        let copy = video_toolbox
            .as_ref()
            .map_or(std::ptr::null_mut(), |v| v.pictures[look.slot].as_ptr());
        let found = Found { number, slot };
        let shared = self.shared.clone();
        shared.lock().busy = true;
        let asked = match (look.search, video_toolbox) {
            (None, _) => {
                let shared = shared.clone();
                // SAFETY: the caller's live picture and one of ours.
                unsafe {
                    self.context
                        .run(false, &passes, picture, copy, move |ok, took| {
                            shared.end(ok.then_some(None).ok_or_else(gpu_failed), took);
                        })
                }
            }
            (Some(pair), None) => {
                passes.extend(self.plan.search(&pair));
                passes.extend(self.plan.check(&pair, slot, last, self.less_camera));
                let (shared, context) = (shared.clone(), self.context.clone());
                // SAFETY: as above.
                unsafe {
                    self.context
                        .run(false, &passes, picture, copy, move |ok, took| {
                            shared.end(context.checked(ok, found), took);
                        })
                }
            }
            (Some(pair), Some(video_toolbox)) => {
                let after = AfterLuma {
                    context: self.context.clone(),
                    shared: shared.clone(),
                    video_toolbox,
                    check: self.plan.check(&pair, slot, last, self.less_camera),
                    pair,
                    blocks: self.plan.blocks(),
                    found,
                };
                // SAFETY: as above.
                unsafe {
                    self.context
                        .run(false, &passes, picture, copy, move |ok, took| {
                            after.go(ok, took);
                        })
                }
            }
        };
        if let Err(why) = asked {
            shared.end(Err(why), Duration::ZERO);
        }
        true
    }

    /// Whether the motion up to picture `number` is known.
    pub fn knows(&self, number: u32) -> bool {
        self.shared.lock().found(number).is_some()
    }

    /// The first picture has no comparison. Distinguish it from work still in flight under
    /// the same lock that publishes the result, so the next submission cannot replace it unread.
    pub fn compared(&self, number: u32) -> Poll<Option<[f32; 2]>> {
        let state = self.shared.lock();
        if state.busy {
            return Poll::Pending;
        }
        Poll::Ready(
            state
                .newest
                .and_then(|(found, shares)| (found.number == number).then_some(shares)),
        )
    }

    /// Picture `number` showed the same as the one before: that one's motion stays, and the next picture
    /// is compared with it. Nothing for one that is not the newest any more.
    pub fn again(&mut self, number: u32) {
        let repeat = (self.shared.lock().newest).take_if(|(found, _)| found.number == number);
        if repeat.is_some() {
            self.history.again(self.before);
        }
    }

    /// Why the search in use stopped working, once. Looked at once a loop.
    pub fn failure(&self) -> Option<String> {
        let mut state = self.shared.lock();
        if state.asked.stuck(Instant::now()) {
            state.busy = false;
            state.failed = Some("it does not answer any more".to_owned());
        }
        state.failed.take()
    }

    pub fn took(&self) -> Took {
        let state = self.shared.lock();
        Took {
            search: state.search_took,
            draw: state.draw_took,
        }
    }

    /// `picture` moved on by `phase` of the motion up to picture `number`, queued before whatever SDL draws
    /// next. None when that motion is not known: then it is shown as it came.
    ///
    /// # Safety
    /// `picture` is that picture or the same again, a live `CVPixelBufferRef`.
    pub unsafe fn draw(
        &mut self,
        number: u32,
        picture: *mut c_void,
        phase: f32,
    ) -> Result<Option<&Picture>, String> {
        // SAFETY: the caller's live picture.
        let Some(shape) = (unsafe { describe(picture) }) else {
            return Err("this kind of picture cannot be moved on".to_owned());
        };
        if self.output_shape != Some(shape) {
            // SDL keeps what it still draws from.
            self.outputs.clear();
            self.outputs = (0..OUTPUTS)
                .map(|_| Picture::new(shape.0, shape.1))
                .collect::<Result<_, _>>()?;
            self.output_shape = Some(shape);
            self.next_output = 0;
        }
        let ready = {
            let mut state = self.shared.lock();
            let Some(ready) = state.found(number) else {
                return Ok(None);
            };
            state.drawing[ready.slot] += 1;
            ready
        };
        let planes = planes(shape.0, shape.1);
        let passes = self.plan.moved(ready.slot, phase, planes);
        let output = self.next_output;
        self.next_output = (output + 1) % OUTPUTS;
        let shared = self.shared.clone();
        // SAFETY: the caller's live picture and one of ours, which nothing on SDL's queue reads after
        // this list was put behind it.
        let asked = unsafe {
            self.context.run(
                true,
                &passes,
                picture,
                self.outputs[output].as_ptr(),
                move |ok, took| {
                    let mut state = shared.lock();
                    state.drawing[ready.slot] -= 1;
                    state.draw_took = took;
                    if !ok {
                        state.failed = Some(gpu_failed());
                    }
                    drop(state);
                    shared.done.notify_all();
                },
            )
        };
        if let Err(why) = asked {
            self.shared.lock().drawing[ready.slot] -= 1;
            return Err(why);
        }
        Ok(Some(&self.outputs[output]))
    }

    /// Waits until nothing is in work: for the self-test and tests.
    #[cfg(test)]
    pub fn settle(&self) -> bool {
        self.shared.wait_idle()
    }
}

fn gpu_failed() -> String {
    "the GPU gave up".to_owned()
}

/// The name of a shader's function in its Metal source.
fn entry(shader: Shader) -> String {
    format!(
        "nightjar_frame_gen_{}",
        format!("{shader:?}").to_lowercase()
    )
}

/// What follows once the GPU wrote the luma where VideoToolbox reads it.
struct AfterLuma {
    context: Arc<Context>,
    shared: Arc<Shared>,
    video_toolbox: Arc<VideoToolbox>,
    check: Vec<Pass>,
    pair: super::Pair,
    blocks: (usize, usize),
    found: Found,
}

impl AfterLuma {
    fn go(self, ok: bool, luma_took: Duration) {
        let shared = self.shared.clone();
        if !ok {
            return shared.end(Err(gpu_failed()), luma_took);
        }
        let video_toolbox = self.video_toolbox.clone();
        let [newest, before] = [self.pair.lumas[0], self.pair.lumas[1]]
            .map(|slot| video_toolbox.pictures[slot].as_ptr());
        let turn = shared.lock().asked.begins(Instant::now());
        // SAFETY: pictures of ours in the session's size, which nothing writes until this ends.
        let asked = unsafe {
            video_toolbox.session.search(before, newest, move |answer| {
                if !self.shared.answered(turn) {
                    return;
                }
                match answer {
                    Ok(answer) => self.check(answer, luma_took),
                    Err(why) => self.shared.end(Err(why), luma_took),
                }
            })
        };
        if let Err(why) = asked
            && shared.answered(turn)
        {
            shared.end(Err(why), luma_took);
        }
    }

    fn check(self, answer: Answer, luma_took: Duration) {
        let vectors = vt::on_grid(
            &answer.numbers,
            (answer.columns, answer.rows),
            self.blocks,
            self.video_toolbox.reading,
        );
        let mut bytes = texels(&vectors);
        // SAFETY: a whole texture's worth, which no list in work uses.
        let written = unsafe {
            nj_fg_bytes(
                self.context.0,
                FOUND_AT,
                bytes.as_mut_ptr().cast(),
                self.blocks.0 * 8,
                true,
            )
        };
        if !written {
            return self
                .shared
                .end(Err("its vectors cannot be passed on".to_owned()), luma_took);
        }
        let (shared, found, before) = (self.shared.clone(), self.found, luma_took + answer.took);
        let context = self.context.clone();
        // SAFETY: no pictures.
        let asked = unsafe {
            self.context.run(
                false,
                &self.check,
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                move |ok, took| {
                    shared.end(context.checked(ok, found), before + took);
                },
            )
        };
        if let Err(why) = asked {
            self.shared.end(Err(why), before);
        }
    }
}

/// The two test pictures over and over, in a size.
pub fn test_pair(width: u32, height: u32) -> Result<[Picture; 2], String> {
    let (previous, newest) = test_pictures();
    let make = |luma: &[u8]| {
        let picture = Picture::new(NV12, (width, height))?;
        let mut bytes: Vec<u8> = (0..height as usize)
            .flat_map(|y| {
                let row = &luma[y % TEST_HEIGHT * TEST_WIDTH..][..TEST_WIDTH];
                (0..width as usize).map(move |x| row[x % TEST_WIDTH])
            })
            .collect();
        let grey = [
            (width as usize).div_ceil(2) * 2,
            (height as usize).div_ceil(2),
        ];
        if picture.fill(0, &mut bytes, width as usize)
            && picture.fill(1, &mut vec![128; grey[0] * grey[1]], grey[0])
        {
            Ok(picture)
        } else {
            Err("a test picture cannot be filled".to_owned())
        }
    };
    Ok([make(&previous)?, make(&newest)?])
}

/// Makes VideoToolbox's search and finds out from the test pictures what its numbers mean.
fn ask_video_toolbox(
    width: u32,
    height: u32,
    pictures: &[Picture; 2],
) -> Result<VideoToolbox, String> {
    let session = Session::new(width, height)?;
    let answer = ask(&session, pictures)?;
    let (reading, _) = vt::reading(
        &answer.numbers,
        answer.columns,
        width as usize,
        height as usize,
    )
    .map_err(|right| {
        format!(
            "its vectors make no sense here ({}, {}x{}, {:.0} % right at best)",
            vt::format_name(answer.format),
            answer.told.0,
            answer.told.1,
            right * 100.0
        )
    })?;
    let formats: Vec<_> = session.formats().into_iter().map(vt::format_name).collect();
    eprintln!(
        "nightjar: frame generation: VideoToolbox reads {}, answers in {} ({}x{} for {width}x{height}, read in {:.2} ms): {reading}",
        if formats.is_empty() {
            "what it is given".to_owned()
        } else {
            formats.join(" ")
        },
        vt::format_name(answer.format),
        answer.told.0,
        answer.told.1,
        answer.read_in.as_secs_f64() * 1e3,
    );
    let mut own = Vec::with_capacity(LUMAS);
    for _ in 0..LUMAS {
        let picture = Picture::new(NV12, (width, height))?;
        let row = (width as usize).div_ceil(2) * 2;
        picture.fill(1, &mut vec![128; row * (height as usize).div_ceil(2)], row);
        own.push(picture);
    }
    Ok(VideoToolbox {
        session,
        pictures: own.try_into().map_err(|_| "too few pictures".to_owned())?,
        reading,
    })
}

/// One search of a pair of pictures, waited for, but not for ever.
pub fn ask(session: &Session, [previous, newest]: &[Picture; 2]) -> Result<Answer, String> {
    let (tell, hear) = std::sync::mpsc::channel();
    // SAFETY: live pictures of ours in the session's size.
    unsafe {
        session.search(previous.as_ptr(), newest.as_ptr(), move |answer| {
            let _ = tell.send(answer);
        })
    }?;
    hear.recv_timeout(LONGEST)
        .map_err(|_| "no answer in time".to_owned())?
}

/// An engine for a stream, with what its searches answered for `FrameGen::choose`: tried at the sizes
/// there are for it until one is right and fast enough for a screen with this `refresh` and for `method`
/// (`frame_gen::try_sizes`), and left at the size of the one to use. Takes a few hundred milliseconds.
pub fn prepare(
    screen: Screen,
    (width, height): (u32, u32),
    refresh: Duration,
    method: Method,
) -> Result<(Engine, Vec<Trial>), String> {
    let begun = Instant::now();
    let mut engine = Engine::new(screen, width, height)?;
    let sizes: Vec<_> = (Plan::sizes(width, height).iter())
        .map(|plan| plan.size)
        .collect();
    let trials = try_sizes(&sizes, refresh, method, |size| {
        engine.search_at(Plan { size })?;
        let all = [Search::VideoToolbox, Search::Shader];
        Ok::<_, String>(
            all.into_iter()
                .filter(|search| method.tries(*search))
                .filter_map(|search| engine.try_and_say(search))
                .collect(),
        )
    })?;
    // Another size than the last where a search that was not asked for stands in.
    if let Some(chosen) = choose(&trials, refresh, method)
        && chosen.size != engine.plan.size
    {
        engine.search_at(Plan { size: chosen.size })?;
        engine.try_and_say(chosen.search);
    }
    eprintln!(
        "nightjar: frame generation: ready after {} ms",
        begun.elapsed().as_millis()
    );
    Ok((engine, trials))
}

#[cfg(test)]
#[path = "native_tests.rs"]
mod tests;
