//! Frame generation on Direct3D 11 behind the render loop's hooks (`frame_gen::platform`): which
//! search the stream uses, the picture it was given last, and what becomes of a failure.

use std::time::{Duration, Instant};

use sdl3_sys::everything::SDL_Renderer;
use windows::Win32::Graphics::Direct3D11::ID3D11Device;

use nightjar_core::frame_gen::{Search, search_size_within};

use super::aside::{Coming, let_go};
use super::trial::{self, Answer};
use super::{Engine, Lock, Source};
use crate::motion_search::Fed;
use crate::motion_search::d3d11::{STUCK, Waker};
use crate::stream::Streaming;
use crate::stream::frame_gen::platform::Platform;
use crate::stream::frame_gen::presenting::Shown;
use crate::stream::frame_gen::timing::Screen;
use crate::stream::frame_gen::{FrameGen, Off};

/// So many predicted draws in a row that nothing moved on end it. A window dragged to another size
/// draws a few that way.
const UNMOVED: u32 = 60;

/// Where the pictures are: the presenter's device, and their size.
#[derive(Clone, PartialEq)]
struct Place {
    device: ID3D11Device,
    picture: (u32, u32),
}

impl Place {
    /// What its pictures are searched at with the search in use.
    fn size(&self, shared: &FrameGen) -> (u32, u32) {
        search_size_within(self.picture.0, self.picture.1, shared.edge())
    }
}

#[derive(Default)]
enum Stage {
    #[default]
    Idle,
    /// The searches are tried on a thread of their own.
    Trying(Coming<Answer>),
    /// The one in use is made there, for another size or because the last one failed.
    Making(Search, Coming<Engine>),
    Ready(Box<Engine>),
}

/// A picture whose motion is searched for.
#[derive(Clone, Copy)]
struct Asked {
    number: u32,
    since: Instant,
}

/// The renderer's own state for a stream with the setting on.
#[derive(Default)]
pub(in crate::stream) struct Generator {
    stage: Stage,
    place: Option<Place>,
    asked: Option<Asked>,
    /// The last picture was not searched ([`Generator::searches`]).
    left_out: bool,
    unmoved: u32,
}

impl std::fmt::Debug for Generator {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let stage = match &self.stage {
            Stage::Idle => "idle",
            Stage::Trying(_) => "trying",
            Stage::Making(search, _) => search.name(),
            Stage::Ready(engine) => engine.search().name(),
        };
        f.debug_tuple("Generator").field(&stage).finish()
    }
}

impl Drop for Generator {
    /// Its search may hang, and the stream or its end must not hang with it.
    fn drop(&mut self) {
        self.clear();
    }
}

impl Generator {
    /// Nothing is in use or under way any more.
    fn clear(&mut self) {
        self.asked = None;
        match std::mem::take(&mut self.stage) {
            Stage::Idle => {}
            stage => let_go(stage),
        }
    }

    /// The pictures come from `place` now. True when their luma can be used.
    ///
    /// # Safety
    /// The place's device is the presenter's, on this thread.
    unsafe fn settle(&mut self, shared: &mut FrameGen, place: Place, refresh_us: u64) -> bool {
        if self.place.as_ref() != Some(&place) {
            self.place = Some(place.clone());
            shared.forget();
            let search = match &self.stage {
                Stage::Ready(engine) => Some(engine.search()),
                Stage::Making(search, _) => Some(*search),
                Stage::Idle | Stage::Trying(_) => None,
            };
            if search.is_some() {
                // SAFETY: the caller's contract.
                unsafe { self.make(shared, search) };
            }
        }
        if matches!(self.stage, Stage::Idle)
            && let Ok(Some(search)) = shared.state()
        {
            // It goes on after a rest.
            // SAFETY: the caller's contract.
            unsafe { self.make(shared, Some(search)) };
        } else if matches!(self.stage, Stage::Idle) && shared.state() == Ok(None) {
            // SAFETY: the caller's contract.
            let begun = unsafe {
                trial::begin(
                    &place.device,
                    place.picture,
                    Duration::from_micros(refresh_us),
                    shared.method(),
                )
            };
            match begun {
                Ok(trials) => self.stage = Stage::Trying(trials),
                Err(why) => self.end(shared, &why),
            }
        }
        matches!(self.stage, Stage::Ready(_))
    }

    /// Has `search` made for the place, on a thread of its own. The pictures go by without motion until
    /// it is there.
    ///
    /// # Safety
    /// Called on the presenting thread.
    unsafe fn make(&mut self, shared: &mut FrameGen, search: Option<Search>) {
        self.clear();
        let (Some(search), Some(place)) = (search, &self.place) else {
            return;
        };
        // SAFETY: the place holds its device.
        match unsafe { trial::begin_one(search, &place.device, place.size(shared)) } {
            Ok(coming) => self.stage = Stage::Making(search, coming),
            Err(why) => self.end(shared, &why),
        }
    }

    /// `made` takes the pictures from here on, or the next search that passed.
    ///
    /// # Safety
    /// As [`Self::make`].
    unsafe fn made(
        &mut self,
        shared: &mut FrameGen,
        made: Result<Engine, String>,
        refresh_us: u64,
        waker: &Waker,
    ) {
        self.clear();
        let woken = made.and_then(|mut engine| match engine.wake(waker.clone()) {
            Ok(()) => Ok(engine),
            Err(why) => {
                let_go(engine);
                Err(why)
            }
        });
        match woken {
            Ok(engine) => self.stage = Stage::Ready(Box::new(engine)),
            Err(why) => {
                let next = shared.search_failed(&why, refresh_us);
                // SAFETY: the caller's contract.
                unsafe { self.make(shared, next) };
            }
        }
    }

    /// Another choice tries the searches again. Beside trials under way both would measure each other. Off
    /// tries nothing, and letting go of the trials waits for nobody.
    fn busy(&self, off: bool) -> bool {
        !off && matches!(self.stage, Stage::Trying(_))
    }

    /// Frame generation cannot go on with this renderer.
    fn end(&mut self, shared: &mut FrameGen, why: &str) {
        eprintln!("frame generation: {why}");
        shared.turn_off(Off::Renderer);
        *self = Self::default();
    }

    /// Takes what the trials or the search found since the last pass.
    ///
    /// # Safety
    /// Called on the presenting thread.
    unsafe fn look(&mut self, shared: &mut FrameGen, now_us: u64, refresh_us: u64, waker: &Waker) {
        if let Err(off) = shared.state() {
            // Off, or it rests: nothing of it stays on the card. A rest leaves the trials their answer, for
            // when it goes on ([`Self::settle`]).
            match &self.stage {
                Stage::Idle => {}
                Stage::Trying(trials) if off == Off::Pacing => {
                    if let Some(answer) = trials.poll() {
                        self.stage = Stage::Idle;
                        if let Some((_, Some(engine))) = self.answered(shared, answer, refresh_us) {
                            let_go(engine);
                        }
                    }
                }
                _ => *self = Self::default(),
            }
            return;
        }
        let failed = match &mut self.stage {
            Stage::Idle => return,
            Stage::Trying(trials) => {
                let Some(answer) = trials.poll() else {
                    return;
                };
                self.stage = Stage::Idle;
                if let Some((search, made)) = self.answered(shared, answer, refresh_us) {
                    // SAFETY: the caller's contract.
                    unsafe {
                        match made {
                            Some(engine) => self.made(shared, Ok(engine), refresh_us, waker),
                            None => self.make(shared, Some(search)),
                        }
                    }
                }
                return;
            }
            Stage::Making(_, coming) => {
                if let Some(made) = coming.poll() {
                    self.stage = Stage::Idle;
                    // SAFETY: the caller's contract.
                    unsafe { self.made(shared, made, refresh_us, waker) };
                }
                return;
            }
            Stage::Ready(engine) => {
                // SAFETY: the caller's contract.
                if let Some(took) = unsafe { engine.took() } {
                    shared.cost(now_us, took.as_micros() as u64, refresh_us);
                }
                // SAFETY: the caller's contract.
                unsafe { compared(engine, shared) };
                let Some(asked) = self.asked else {
                    return;
                };
                // SAFETY: the caller's contract.
                match unsafe { engine.poll() } {
                    Ok(true) => {
                        shared.motion_asked(asked.number);
                        self.asked = None;
                        return;
                    }
                    Ok(false) if asked.since.elapsed() <= STUCK => return,
                    Ok(false) => format!("no vectors after {} ms", STUCK.as_millis()),
                    Err(why) => why,
                }
            }
        };
        let next = shared.search_failed(&failed, refresh_us);
        // SAFETY: the caller's contract.
        unsafe { self.make(shared, next) };
    }

    /// What the trials found: the search to use, made already if it is for the stream's present size.
    fn answered(
        &mut self,
        shared: &mut FrameGen,
        answer: Result<Answer, String>,
        refresh_us: u64,
    ) -> Option<(Search, Option<Engine>)> {
        let answer = match answer {
            Ok(answer) => answer,
            Err(why) => {
                self.end(shared, &why);
                return None;
            }
        };
        for trial in answer.trials {
            shared.tried(trial);
        }
        let search = shared.choose(refresh_us);
        let place = self.place.as_ref();
        let fits = |made: &Engine| {
            place.is_some_and(|place| {
                search == Some(made.search()) && made.is_for(&place.device, place.size(shared))
            })
        };
        let (made, other): (Vec<_>, Vec<_>) = answer.made.into_iter().partition(fits);
        if !other.is_empty() {
            let_go(other);
        }
        Some((search?, made.into_iter().next()))
    }

    /// Whether the picture on the screen is searched: not for a screen without refreshes to fill, which
    /// costs power for nothing. The first one searched after such a time has none to compare with.
    fn searches(&mut self, shared: &mut FrameGen, screen: &Screen) -> bool {
        let searches = shared.worth_searching(screen);
        let left_out = std::mem::replace(&mut self.left_out, !searches);
        if searches && left_out {
            if let Stage::Ready(engine) = &mut self.stage {
                engine.forget();
            }
            shared.unsearched();
        }
        searches
    }

    /// Picture `number` went to the display.
    ///
    /// # Safety
    /// `source` belongs to the place's device; called on the presenting thread.
    unsafe fn take(
        &mut self,
        shared: &mut FrameGen,
        number: u32,
        source: &Source,
        less_camera: bool,
        lock: Lock<'_>,
    ) -> Result<(), String> {
        let Stage::Ready(engine) = &mut self.stage else {
            return Ok(());
        };
        let now = Instant::now();
        // SAFETY: the caller's contract.
        unsafe { compared(engine, shared) };
        // SAFETY: as above.
        match unsafe { engine.feed(number, source, less_camera, lock) }? {
            Fed::First => self.asked = None,
            // The draws come after it on the same queue.
            Fed::Searching if engine.ready() => {
                self.asked = None;
                shared.motion_asked(number);
            }
            Fed::Searching => self.asked = Some(Asked { number, since: now }),
            // The older search still runs, and may be stuck.
            Fed::Busy => {}
        }
        Ok(())
    }
}

/// What the card found out about the last picture: new, or the PC sent the same again.
///
/// # Safety
/// Called on the presenting thread.
unsafe fn compared(engine: &mut Engine, shared: &mut FrameGen) {
    // SAFETY: the caller's contract.
    if let Some((number, [differ, moved])) = unsafe { engine.compared() }
        && !shared.compared(number, differ, moved)
    {
        engine.again(number);
    }
}

impl Platform for Streaming {
    fn refresh_times(
        &mut self,
        renderer: *mut SDL_Renderer,
        now_us: u64,
        refresh_hz: f32,
    ) -> Option<(i64, i64)> {
        self.display_timing(renderer, now_us, refresh_hz, 1, false)
    }

    fn look(&mut self, _renderer: *mut SDL_Renderer, now_us: u64) {
        if let Some(own) = self.frame_gen.as_mut() {
            let refresh_us = own.screen.refresh_us;
            let waker = self.shared.waker();
            // SAFETY: the presenting thread.
            unsafe {
                own.generator
                    .look(&mut own.shared, now_us, refresh_us, &waker);
            }
        }
    }

    fn busy(&self, off: bool) -> bool {
        (self.frame_gen.as_ref()).is_some_and(|own| own.generator.busy(off))
    }

    fn polls(&self) -> bool {
        self.frame_gen.as_ref().is_some_and(
            |own| matches!(&own.generator.stage, Stage::Ready(engine) if engine.polls()),
        )
    }

    fn feed(&mut self, renderer: *mut SDL_Renderer, picture: Shown) {
        let less_camera = self.frame_warp.as_ref().is_some_and(|warp| warp.leads());
        let Some(own) = self.frame_gen.as_mut() else {
            return;
        };
        let (generator, shared) = (&mut own.generator, &mut own.shared);
        let refresh_us = own.screen.refresh_us;
        let Some((device, picture_size)) = self.texture.movable(renderer) else {
            return generator.end(
                shared,
                "the stream's pictures are not drawn by Direct3D 11 passes",
            );
        };
        let place = Place {
            device,
            picture: picture_size,
        };
        // SAFETY: the renderer's device on the presenting thread.
        if !unsafe { generator.settle(shared, place, refresh_us) }
            || !generator.searches(shared, &own.screen)
        {
            return;
        }
        let taken = self.texture.read_luma(renderer, |source, lock| {
            // SAFETY: as above; the source is a view on that device.
            Ok(unsafe { generator.take(shared, picture.number, source, less_camera, lock) })
        });
        match taken {
            Ok(Ok(())) => {}
            Ok(Err(why)) => {
                let next = shared.search_failed(&why, refresh_us);
                // SAFETY: as above.
                unsafe { generator.make(shared, next) };
            }
            Err(why) => generator.end(shared, &why),
        }
    }

    unsafe fn draw_moved(&mut self, renderer: *mut SDL_Renderer, phase: f32, fresh: bool) -> bool {
        let moved = self
            .frame_gen
            .as_ref()
            .and_then(|own| match &own.generator.stage {
                Stage::Ready(engine) => engine.moved(own.shared.moving()?, phase),
                _ => None,
            });
        let asked = moved.is_some();
        self.texture.set_moved(moved);
        // SAFETY: the caller's promise.
        unsafe { self.draw_picture(renderer, fresh, true) };
        let drawn = self.texture.take_moved();
        // The lens reads the planes through the texture, only while it is open.
        let lens = self.lens.is_open();
        if let Some(own) = self.frame_gen.as_mut() {
            let generator = &mut own.generator;
            generator.unmoved = match drawn {
                true => 0,
                false => generator.unmoved + u32::from(asked && !lens),
            };
            if generator.unmoved > UNMOVED {
                generator.end(
                    &mut own.shared,
                    "the way the stream is drawn cannot move its pictures on (scaling or enhancement)",
                );
            }
        }
        drawn
    }
}

#[cfg(test)]
mod tests;
