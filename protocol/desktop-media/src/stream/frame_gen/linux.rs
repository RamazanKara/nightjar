//! Frame generation in the Linux presenter: SDL's GPU renderer with our own search or the
//! driver's ([`super::sdl_gpu`]). The other renderers have no compute shaders here, and pictures
//! that are not planes nothing to search in: both say so and leave it off.

use std::time::{Duration, Instant};

use nightjar_core::frame_gen::Search;
use nightjar_core::session;
use sdl3_sys::everything::*;

use super::platform::Platform;
use super::presenting::Shown;
use super::sdl_gpu::{Preparing, SdlGpu};
use super::{FrameGen, Off};
use crate::motion_search::vk_nv::Waker;
use crate::stream::Streaming;

/// How long a search of the driver may take before it counts as stuck.
const STUCK: Duration = Duration::from_millis(500);

/// A picture whose motion the driver searches.
#[derive(Clone, Copy)]
pub(in crate::stream) struct Asked {
    since: Instant,
}

/// The renderer's part, from the stream's first picture on.
#[derive(Default)]
pub(in crate::stream) enum Generator {
    #[default]
    Idle,
    /// The searches are tried on their thread.
    Trying(Preparing),
    Ready(Box<Ready>),
}

impl Generator {
    fn trying(&self) -> bool {
        matches!(self, Self::Trying(preparing) if !preparing.is_done())
    }
}

/// The search in use.
pub(in crate::stream) struct Ready {
    gpu: SdlGpu,
    /// Pictures were left out: the next one has nothing to be compared with.
    left_out: bool,
    /// The one the driver searches.
    asked: Option<Asked>,
}

impl Ready {
    fn new(gpu: SdlGpu) -> Box<Self> {
        Box::new(Self {
            gpu,
            left_out: false,
            asked: None,
        })
    }
}

impl Generator {
    /// Goes on with `search`, or with the next one when it cannot.
    fn go_on(
        &mut self,
        shared: &mut FrameGen,
        mut search: Option<Search>,
        refresh_us: u64,
        waker: &Waker,
    ) {
        let Self::Ready(ready) = self else {
            return;
        };
        ready.asked = None;
        while let Some(wanted) = search {
            match (ready.gpu).use_search(wanted, shared.edge(), waker.clone()) {
                Ok(()) => return,
                Err(why) => search = shared.search_failed(&why, refresh_us),
            }
        }
        *self = Self::Idle;
    }

    /// Takes the driver's answer, if it is there.
    fn answer(&mut self, shared: &mut FrameGen, now_us: u64, refresh_us: u64, waker: &Waker) {
        let Self::Ready(ready) = self else {
            return;
        };
        let Ready { gpu, asked, .. } = ready.as_mut();
        let Some(picture) = *asked else {
            return;
        };
        // SAFETY: the presenting thread, whose renderer is alive.
        let failed = match unsafe { gpu.poll() } {
            Ok(true) => {
                *asked = None;
                if let Some(took_us) = gpu.took_us() {
                    shared.cost(now_us, took_us, refresh_us);
                }
                return;
            }
            Ok(false) => match gpu.busy() {
                Ok(true) if picture.since.elapsed() > STUCK => {
                    format!("no vectors after {} ms", STUCK.as_millis())
                }
                Ok(busy) => {
                    // Over, but the picture was given up for a newer one.
                    if !busy && !gpu.searching() {
                        *asked = None;
                    }
                    return;
                }
                Err(why) => why,
            },
            Err(why) => why,
        };
        let next = shared.search_failed(&failed, refresh_us);
        self.go_on(shared, next, refresh_us, waker);
    }
}

/// Runs `draw`, which reads planes of the generator's, and hands it to the GPU at once. SDL keeps draws
/// until a present, and would still read those planes after the generator was let go: a picture that is
/// too late or meets a lost device is never presented.
///
/// # Safety
/// The presenting thread's live renderer.
pub(super) unsafe fn draw_now(renderer: *mut SDL_Renderer, draw: impl FnOnce()) {
    draw();
    // SAFETY: the caller's promise.
    if !unsafe { SDL_FlushRenderer(renderer) } {
        eprintln!("frame generation: {}", crate::sdl::error());
    }
}

impl Streaming {
    /// The search's shaders are ready, or were not to be had.
    fn frame_gen_tried(&mut self) {
        let waker = self.shared.waker();
        let Some(own) = self.frame_gen.as_mut() else {
            return;
        };
        let Generator::Trying(preparing) = &mut own.generator else {
            return;
        };
        // How long a search may take goes by the stream's pictures too: those have to be known.
        if !own.shared.knows_rate() {
            return;
        }
        let Some(tried) = preparing.take() else {
            return;
        };
        own.generator = Generator::Idle;
        match tried {
            Ok((gpu, trials)) => {
                for trial in trials {
                    own.shared.tried(trial);
                }
                let refresh_us = own.screen.refresh_us;
                own.shared.may_search_at(gpu.sizes.clone());
                own.shared.chip_needs_reconnect(gpu.needs_reconnect);
                let search = own.shared.choose(refresh_us);
                own.generator = Generator::Ready(Ready::new(gpu));
                own.generator
                    .go_on(&mut own.shared, search, refresh_us, &waker);
            }
            Err(error) => {
                eprintln!("frame generation: {error}");
                own.turn_off(Off::Search);
            }
        }
    }

    /// The predicted picture's planes in place of the picture's own. False when that motion is gone.
    ///
    /// # Safety
    /// The presenting thread's live renderer.
    unsafe fn frame_gen_move(&mut self, phase: f32) -> Result<bool, String> {
        let shown = self.texture.shown_planes().ok_or("no planes")?;
        let Some(own) = self.frame_gen.as_mut() else {
            return Ok(false);
        };
        let (Generator::Ready(ready), Some(moving)) = (&mut own.generator, own.shared.moving())
        else {
            return Ok(false);
        };
        // SAFETY: the planes the texture draws, of the caller's renderer; the generator keeps those
        // it returns until the next call, and `draw_moved` shows them no longer than its draw.
        unsafe {
            let moved =
                (ready.gpu).moved(moving, shown.textures, shown.shape, shown.visible, phase)?;
            moved.map_or(Ok(false), |planes| {
                self.texture.show_moved_planes(planes).map(|()| true)
            })
        }
    }

    /// What the GPU found out about the last picture: its motion is there, and it is new or the PC sent
    /// the same again. Draws read the motion from here on: one that waited for it on the graphics chip
    /// could miss its refresh.
    fn frame_gen_compared(&mut self) {
        let Some(own) = self.frame_gen.as_mut() else {
            return;
        };
        let Generator::Ready(ready) = &mut own.generator else {
            return;
        };
        let Some((number, [differ, moved])) = ready.gpu.compared() else {
            return;
        };
        let refresh_us = own.screen.refresh_us;
        (own.shared).motion_found(number, session::now_us(), refresh_us);
        if !own.shared.compared(number, differ, moved)
            && let Err(why) = ready.gpu.again(number)
        {
            eprintln!("frame generation: {why}");
        }
    }

    /// The search for the picture just presented, handed to the GPU at once: in parts, between which the
    /// desktop draws that picture onto the screen (`sdl_gpu::Parts`).
    fn frame_gen_search(&mut self, picture: Shown) {
        self.frame_gen_compared();
        let shown = self.texture.shown_planes();
        let less_camera = self.frame_warp.as_ref().is_some_and(|warp| warp.leads());
        let waker = self.shared.waker();
        let Some(own) = self.frame_gen.as_mut() else {
            return;
        };
        let (Generator::Ready(ready), Some(shown)) = (&mut own.generator, shown) else {
            return;
        };
        let refresh_us = own.screen.refresh_us;
        ready.gpu.low = shown.low;
        // SAFETY: the shown picture's planes, on the presenting thread.
        let asked = unsafe {
            (ready.gpu).picture(
                picture.number,
                shown.textures[0],
                shown.visible,
                less_camera,
            )
        };
        match asked {
            Ok(true) => {
                (own.shared).motion_begun(picture.number, session::now_us());
                if let Some(took_us) = ready.gpu.took_us() {
                    own.shared.cost(session::now_us(), took_us, refresh_us);
                }
            }
            // One that is stuck keeps its time: it leaves the next ones out.
            Ok(false) if ready.gpu.searching() || ready.asked.is_none() => {
                ready.asked = ready.gpu.searching().then(|| Asked {
                    since: Instant::now(),
                });
                if ready.asked.is_some() {
                    (own.shared).motion_begun(picture.number, session::now_us());
                }
            }
            Ok(false) => {}
            Err(error) => {
                let next = own.shared.search_failed(&error, refresh_us);
                own.generator
                    .go_on(&mut own.shared, next, refresh_us, &waker);
            }
        }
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
        self.frame_gen_tried();
        let waker = self.shared.waker();
        if let Some(own) = self.frame_gen.as_mut() {
            own.generator
                .answer(&mut own.shared, now_us, own.screen.refresh_us, &waker);
        }
        self.frame_gen_compared();
        if let Some(own) = self.frame_gen.as_mut()
            && let Some(search) = own.shared.take_smaller()
        {
            let refresh_us = own.screen.refresh_us;
            (own.generator).go_on(&mut own.shared, Some(search), refresh_us, &waker);
        }
        // What it held of the renderer goes with it.
        if let Some(own) = self.frame_gen.as_mut()
            && !own.wanted()
            && !own.generator.trying()
        {
            own.generator = Generator::Idle;
        }
    }

    /// Letting go of the trial waits for its thread, for off too. Nothing is generated before its end.
    fn busy(&self, _off: bool) -> bool {
        (self.frame_gen.as_ref()).is_some_and(|own| own.generator.trying())
    }

    fn feed(&mut self, renderer: *mut SDL_Renderer, picture: Shown) {
        let shown = self.texture.shown_planes();
        let Some(own) = self.frame_gen.as_mut() else {
            return;
        };
        let Some(shown) = shown else {
            own.turn_off(Off::Renderer);
            return;
        };
        match &mut own.generator {
            Generator::Idle => {
                let device =
                    crate::sdl::renderer_pointer(renderer, SDL_PROP_RENDERER_GPU_DEVICE_POINTER);
                if device.is_null() {
                    own.turn_off(Off::Renderer);
                    return;
                }
                // A display that takes the pictures strictly in order: a generated one that is a little
                // late would put the stream's next one, and those behind it, a refresh back.
                if !crate::sdl::shows_newest(renderer) {
                    eprintln!(
                        "frame generation: the display does not take the newest picture (no Mailbox)"
                    );
                    own.turn_off(Off::Refreshes);
                    return;
                }
                // SAFETY: the renderer outlives the stream's `frame_gen` (`Streaming::finish`).
                let refresh = Duration::from_micros(own.screen.refresh_us);
                let method = own.shared.method();
                match unsafe { Preparing::new(device.cast(), shown.visible, refresh, method) } {
                    Ok(preparing) => own.generator = Generator::Trying(preparing),
                    Err(error) => {
                        eprintln!("frame generation: {error}");
                        own.turn_off(Off::Search);
                    }
                }
            }
            Generator::Trying(_) => {}
            Generator::Ready(ready) => {
                if !own.shared.worth_searching(&own.screen) {
                    ready.left_out = true;
                    return;
                }
                if std::mem::take(&mut ready.left_out) {
                    ready.gpu.forget();
                    own.shared.unsearched();
                }
                self.frame_gen_search(picture);
            }
        }
    }

    unsafe fn draw_moved(&mut self, renderer: *mut SDL_Renderer, phase: f32, fresh: bool) -> bool {
        // SAFETY: the caller's promise.
        let moved = unsafe { self.frame_gen_move(phase) };
        if let Err(error) = &moved {
            eprintln!("frame generation: {error}");
            if let Some(own) = self.frame_gen.as_mut() {
                own.turn_off(Off::Renderer);
            }
        }
        // SAFETY: the caller's promise.
        unsafe { draw_now(renderer, || self.draw_picture(renderer, fresh, true)) };
        // Every other draw is of the picture as it came.
        self.texture.show_own_planes();
        moved == Ok(true)
    }
}

#[cfg(test)]
mod tests;
