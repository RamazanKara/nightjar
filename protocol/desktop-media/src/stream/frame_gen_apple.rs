//! Frame generation in the Metal presenter: makes the engine (`frame_gen_metal`) beside the stream,
//! looks at each picture after its present, and draws one moved on. What is said about it, how far a
//! picture is moved and which search is used is `frame_gen`'s; which refresh is free on a display whose
//! refreshes are known is `macos_metal_present::Filling`'s.

use std::ffi::c_void;
use std::sync::mpsc::{Receiver, TryRecvError, sync_channel};
use std::task::Poll;
use std::time::Duration;

use nightjar_core::frame_gen::{Method, Trial};
use nightjar_policy::power::{Heat, HeatRest};

use sdl3_sys::everything::*;

use super::Streaming;
use super::frame_gen::platform::Platform;
use super::frame_gen::presenting::{Next, Shown};
use super::frame_gen::timing::Screen as DisplayScreen;
use super::frame_gen::{FrameGen, Off};
use super::frame_gen_metal::native::{Engine, Screen, Wake, prepare};
use super::macos_metal_present::{Fill, Filling};
use super::present::PacingMode;
use super::render::refresh_period_us;
use crate::strings::tr;

/// What the engine was made for: another of either needs a new one.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Place {
    /// SDL's Metal queue, compared and never used after the renderer is gone.
    queue: usize,
    size: (u32, u32),
}

type Prepared = Result<(Engine, Vec<Trial>), String>;

enum Stage {
    /// Compiles its shaders and tries the searches on a thread of its own.
    Making(Receiver<Prepared>),
    Ready(Box<Engine>),
    /// `FrameGen` says why.
    Gone,
}

/// The engine for one renderer and size of picture.
pub struct Generator {
    stage: Stage,
    place: Place,
    rest: HeatRest,
    /// The last picture the engine was shown, and whether its motion was reported found.
    looked_at: Option<(u32, bool)>,
    /// The picture after that one came while the engine was busy.
    left_out: bool,
}

impl Generator {
    /// Starts making the engine; the presenting thread waits for none of it. Called after the first
    /// picture is on the screen, which it would otherwise delay. The searches are tried for a screen with
    /// this refresh and for `method`. `wake` is called when a motion is found.
    ///
    /// # Safety
    /// `layer` and `queue` are SDL's live `CAMetalLayer` and `id<MTLCommandQueue>`.
    pub unsafe fn start(
        layer: *mut c_void,
        queue: *mut c_void,
        size: (u32, u32),
        (refresh_us, method): (u64, Method),
        wake: Wake,
    ) -> Result<Self, String> {
        // SAFETY: the caller's promise. The screen keeps both alive from here on.
        let screen = unsafe { Screen::new(layer, queue) }?;
        let (tell, hear) = sync_channel(1);
        std::thread::Builder::new()
            .name("nightjar-frame-gen".into())
            .spawn(move || {
                // Without a listener the stream is over: the engine goes as it came.
                let made = prepare(screen, size, Duration::from_micros(refresh_us), method);
                if let Ok((engine, _)) = &made {
                    engine.wakes(wake);
                }
                let _ = tell.send(made);
            })
            .map_err(|e| format!("no thread to prepare it ({e})"))?;
        Ok(Self {
            stage: Stage::Making(hear),
            place: Place {
                queue: queue as usize,
                size,
            },
            rest: HeatRest::default(),
            looked_at: None,
            left_out: false,
        })
    }

    pub fn is_for(&self, queue: *mut c_void, size: (u32, u32)) -> bool {
        self.place
            == Place {
                queue: queue as usize,
                size,
            }
    }

    /// Takes the engine once it is made, passes on what it found out since, and moves to the next
    /// search when the one in use gave up. Called once a loop.
    pub fn poll(&mut self, shared: &mut FrameGen, now_us: u64, refresh_us: u64) {
        match &mut self.stage {
            Stage::Gone => {}
            Stage::Making(hear) => {
                let made = match hear.try_recv() {
                    Ok(made) => made,
                    Err(TryRecvError::Empty) => return,
                    Err(TryRecvError::Disconnected) => Err("its thread ended".to_owned()),
                };
                match made {
                    Ok((engine, trials)) => {
                        self.stage = Stage::Ready(Box::new(engine));
                        trials.into_iter().for_each(|trial| shared.tried(trial));
                        let chosen = shared.choose(refresh_us);
                        self.search_with(shared, chosen, refresh_us);
                    }
                    Err(why) => {
                        eprintln!("nightjar: frame generation: {why}");
                        self.stage = Stage::Gone;
                        shared.turn_off(Off::Renderer);
                    }
                }
            }
            Stage::Ready(engine) => {
                if let Some(why) = engine.failure() {
                    engine.restart();
                    self.looked_at = None;
                    let next = shared.search_failed(&why, refresh_us);
                    self.search_with(shared, next, refresh_us);
                    return;
                }
                self.compared(shared, now_us, refresh_us);
            }
        }
        if shared.state().is_err() {
            self.stage = Stage::Gone;
        }
    }

    /// Report the motion and its cost together, whichever of poll and the next picture sees it
    /// first. False while a submission could overwrite an unread result.
    fn compared(&mut self, shared: &mut FrameGen, now_us: u64, refresh_us: u64) -> bool {
        let (Stage::Ready(engine), Some((number, false))) = (&mut self.stage, self.looked_at)
        else {
            return true;
        };
        let [differ, moved] = match engine.compared(number) {
            Poll::Pending => return false,
            Poll::Ready(None) => return true,
            Poll::Ready(Some(shares)) => shares,
        };
        self.looked_at = Some((number, true));
        if !shared.compared(number, differ, moved) {
            engine.again(number);
        }
        let took = engine.took();
        shared.cost(
            now_us,
            (took.search + took.draw).as_micros() as u64,
            refresh_us,
        );
        true
    }

    fn search_with(
        &mut self,
        shared: &mut FrameGen,
        mut search: Option<nightjar_core::frame_gen::Search>,
        refresh_us: u64,
    ) {
        while let (Stage::Ready(engine), Some(wanted)) = (&mut self.stage, search) {
            match engine.use_search(wanted) {
                Ok(()) => return,
                Err(why) => search = shared.search_failed(&why, refresh_us),
            }
        }
        self.stage = Stage::Gone;
    }

    /// Picture `number` went to `screen`: looks how it moved, in the background. Not where the screen has no
    /// refreshes to fill: that would cost power for nothing.
    ///
    /// # Safety
    /// `buffer` is that picture, a live `CVPixelBufferRef`.
    pub unsafe fn went_out(
        &mut self,
        shared: &mut FrameGen,
        screen: &DisplayScreen,
        now_us: u64,
        number: u32,
        buffer: *mut c_void,
        camera_is_warped: bool,
    ) {
        // The engine has to know which picture this one is compared with.
        let ready = self.compared(shared, now_us, screen.refresh_us);
        if shared.state().is_err() {
            self.stage = Stage::Gone;
        }
        let Stage::Ready(engine) = &mut self.stage else {
            return;
        };
        if self.rest.resting() || self.looked_at.is_some_and(|(last, _)| last == number) {
            return;
        }
        if !ready || !shared.worth_searching(screen) {
            self.left_out = true;
            return;
        }
        engine.less_camera = camera_is_warped;
        // SAFETY: the caller's promise.
        let taken = unsafe { engine.picture_at(number, buffer) };
        if !taken {
            self.left_out = true;
            return;
        }
        self.looked_at = Some((number, false));
        if std::mem::take(&mut self.left_out) {
            // Its motion is from a picture before the last one, over more time than the schedule knows of.
            shared.unsearched();
        }
    }

    /// Whether the motion of the picture on the screen is still looked for.
    fn awaits(&self) -> bool {
        matches!(self.looked_at, Some((_, false)))
    }

    /// Whether picture `number` can be drawn moved on.
    pub fn knows(&self, number: u32) -> bool {
        !self.rest.resting() && matches!(&self.stage, Stage::Ready(engine) if engine.knows(number))
    }

    /// What one generated picture takes on the GPU, for the time to begin it.
    pub fn draw_cost_us(&self) -> u64 {
        match &self.stage {
            Stage::Ready(engine) => engine.took().draw.as_micros() as u64,
            _ => 0,
        }
    }

    /// The picture in `buffer` moved on by `phase` of the motion up to picture `number`, a buffer that is
    /// live until two more were drawn. None where it has to be shown as it came.
    ///
    /// # Safety
    /// `buffer` is picture `number` or the same again, a live `CVPixelBufferRef`.
    pub unsafe fn moved(
        &mut self,
        shared: &mut FrameGen,
        number: u32,
        buffer: *mut c_void,
        phase: f32,
    ) -> Option<*mut c_void> {
        if phase <= 0.0 || self.rest.resting() {
            return None;
        }
        let Stage::Ready(engine) = &mut self.stage else {
            return None;
        };
        // SAFETY: the caller's promise.
        match unsafe { engine.draw(number, buffer, phase) } {
            Ok(picture) => picture.map(|p| p.as_ptr()),
            Err(why) => {
                eprintln!("nightjar: frame generation: {why}");
                self.stage = Stage::Gone;
                shared.turn_off(Off::Renderer);
                None
            }
        }
    }

    /// One look at the device's heat; Some when the pictures rest from now on, or go on.
    pub fn heat(&mut self, now_ms: u64, heat: Heat) -> Option<bool> {
        let changed = self.rest.tick(now_ms, heat)?;
        eprintln!(
            "nightjar: frame generation {}",
            if changed {
                "rests while this device is hot"
            } else {
                "goes on, this device has cooled down"
            }
        );
        if let (true, Stage::Ready(engine)) = (changed, &mut self.stage) {
            engine.restart();
            self.looked_at = None;
        }
        Some(changed)
    }

    pub fn resting(&self) -> bool {
        self.rest.resting()
    }
}

/// The Metal presenter's part of frame generation (`frame_gen::platform`).
#[derive(Default)]
pub struct Metal {
    /// Made for the first picture that went out, anew for another renderer or size.
    generator: Option<Generator>,
    /// The refreshes behind the picture on the screen.
    filling: Filling,
}

/// Times counted to a refresh are given this much before it, however refresh times are rounded.
const BEFORE_US: i64 = 1_000;
/// SDL's Metal queue (`vendor/sdl3-src/patches/metal-command-queue.patch`).
const METAL_QUEUE: &std::ffi::CStr = c"SDL.renderer.metal.command_queue";
/// What this thread needs to send a picture to the GPU, after it was drawn.
const FLUSH_US: u64 = 1_000;

/// A time that is counted to the refresh at `shown_at_us` however the refresh times are rounded.
fn counted_to(shown_at_us: i64) -> u64 {
    (shown_at_us - BEFORE_US).max(0) as u64
}

impl Metal {
    fn resting(&self) -> bool {
        self.generator.as_ref().is_some_and(Generator::resting)
    }

    /// Whether the picture `moving` ([`FrameGen::moving`]) can be moved on.
    fn known_motion(&self, moving: Option<u32>) -> bool {
        (self.generator.as_ref().zip(moving)).is_some_and(|(g, number)| g.knows(number))
    }
}

impl Streaming {
    /// Whether the stream's own knowledge of the refreshes decides, or `FrameGen`'s for any display.
    fn fills_known_refreshes(&self) -> bool {
        self.pacer.mode == PacingMode::Vsync && self.one_waiting.shown_at_us().is_some()
    }

    /// The next refresh for a generated picture, where the display link tells the refreshes.
    fn free_refresh(&self, now_us: u64) -> Option<Fill> {
        let own = self.frame_gen.as_ref().filter(|own| own.shared.on())?;
        let generator = own.generator.generator.as_ref().filter(|g| !g.resting())?;
        let fill = own.generator.filling.next(
            &self.one_waiting,
            now_us,
            own.draw_us()? + FLUSH_US + generator.draw_cost_us(),
            self.next_picture_us(),
        )?;
        // Nothing moves any more: the next picture will. The motion may be found until the fill begins.
        (generator.awaits() || own.shared.moves(counted_to(fill.shown_at_us), &own.screen))
            .then_some(fill)
    }

    /// The refresh the generated picture under way was drawn for. None for any other present.
    pub(super) fn refresh_to_fill(&self) -> Option<Fill> {
        let own = self.frame_gen.as_ref().filter(|own| own.filling())?;
        own.generator.filling.now
    }

    /// The display's refresh times at a present, as `OneWaiting::presented` got them.
    pub(super) fn refreshed(&mut self, refresh: (i64, i64)) {
        if let Some(own) = self.frame_gen.as_mut() {
            own.generator.filling.refresh = Some(refresh);
        }
    }

    /// One look at the device's heat, about once a second.
    pub(super) fn generated_heat(&mut self, now_ms: u64, heat: Heat) {
        let generator = (self.frame_gen.as_mut()).and_then(|own| own.generator.generator.as_mut());
        if generator.and_then(|g| g.heat(now_ms, heat)) == Some(true) {
            self.add_toast(tr(
                "Frame generation rests until this device has cooled down.",
            ));
        }
    }
}

impl Platform for Streaming {
    /// Those of the present that was just made.
    fn refresh_times(
        &mut self,
        _renderer: *mut SDL_Renderer,
        _now_us: u64,
        _refresh_hz: f32,
    ) -> Option<(i64, i64)> {
        self.frame_gen
            .as_ref()
            .filter(|_| self.fills_known_refreshes())?
            .generator
            .filling
            .refresh
    }

    fn next_fill(&self, now_us: u64) -> Next {
        let resting = (self.frame_gen.as_ref()).is_some_and(|own| own.generator.resting());
        if resting {
            Next::At(None)
        } else if self.fills_known_refreshes() {
            Next::At(self.free_refresh(now_us).map(|fill| fill.begin_us))
        } else {
            Next::ByScreen
        }
    }

    fn fills_now(&mut self, now_us: u64) -> Option<bool> {
        if (self.frame_gen.as_ref()).is_some_and(|own| own.generator.resting()) {
            return Some(false);
        }
        if !self.fills_known_refreshes() {
            return None;
        }
        let Some(fill) = self.free_refresh(now_us) else {
            return Some(false);
        };
        let own = self.frame_gen.as_mut()?;
        // Looked at once, whether its motion is known by now or not.
        let fills = own.generator.filling.begins(fill, now_us)
            && own.generator.known_motion(own.shared.moving())
            && own.shared.moves(counted_to(fill.shown_at_us), &own.screen);
        own.generator.filling.now = fills.then_some(fill);
        Some(fills)
    }

    fn will_be_seen_us(&self, now_us: u64) -> u64 {
        self.refresh_to_fill()
            .map_or(now_us, |fill| counted_to(fill.shown_at_us))
    }

    /// The refresh that shows it, which behind another picture is not the next one.
    fn is_seen_us(&self, issued_us: u64) -> u64 {
        match self.one_waiting.shown_at_us() {
            Some(shown_at_us) if self.fills_known_refreshes() => counted_to(shown_at_us),
            _ => issued_us,
        }
    }

    fn look(&mut self, _renderer: *mut SDL_Renderer, now_us: u64) {
        let refresh_us = refresh_period_us(self.active_refresh_hz());
        let Some(own) = self.frame_gen.as_mut() else {
            return;
        };
        own.generator.filling.now = None;
        if let Some(generator) = own.generator.generator.as_mut() {
            generator.poll(&mut own.shared, now_us, refresh_us);
        }
        // Made again if it goes on, after a pacing it rested with.
        if !own.wanted() {
            own.generator.generator = None;
        }
    }

    fn feed(&mut self, renderer: *mut SDL_Renderer, picture: Shown) {
        let leads = self.frame_warp.as_ref().is_some_and(|warp| warp.leads());
        let refresh_us = refresh_period_us(self.active_refresh_hz());
        let Some(own) = self.frame_gen.as_mut() else {
            return;
        };
        (own.generator.filling).picture(picture.ready_us, picture.rtp);
        // SAFETY: the live renderer of this thread.
        let (layer, queue) = unsafe {
            (
                SDL_GetRenderMetalLayer(renderer),
                SDL_GetPointerProperty(
                    SDL_GetRendererProperties(renderer),
                    METAL_QUEUE.as_ptr(),
                    std::ptr::null_mut(),
                ),
            )
        };
        // Pictures decoded in software, 4:4:4 and PyroWave are not in a buffer SDL's Metal renderer draws.
        let buffer = self.texture.decoded_buffer();
        let (Some(buffer), false) = (buffer, queue.is_null()) else {
            own.turn_off(Off::Renderer);
            return;
        };
        let (width, height) = self.texture.size();
        let size = (width.max(0) as u32, height.max(0) as u32);
        let made = &mut own.generator.generator;
        if !made.as_ref().is_some_and(|g| g.is_for(queue, size)) {
            own.shared.forget();
            // SAFETY: SDL's live layer and queue.
            let wanted = (refresh_us, own.shared.method());
            match unsafe { Generator::start(layer, queue, size, wanted, self.shared.waker()) } {
                Ok(started) => *made = Some(started),
                Err(why) => {
                    eprintln!("nightjar: frame generation: {why}");
                    own.shared.turn_off(Off::Renderer);
                    return;
                }
            }
        }
        if let Some(generator) = made {
            // SAFETY: the picture the texture holds.
            unsafe {
                generator.went_out(
                    &mut own.shared,
                    &own.screen,
                    nightjar_core::session::now_us(),
                    picture.number,
                    buffer,
                    leads,
                )
            };
            own.shared.sleeps(generator.resting());
        }
    }

    unsafe fn draw_moved(&mut self, renderer: *mut SDL_Renderer, phase: f32, fresh: bool) -> bool {
        let decoded = self.texture.decoded_buffer();
        let moved = self.frame_gen.as_mut().and_then(|own| {
            let generator = own.generator.generator.as_mut()?;
            let number = own.shared.moving()?;
            // SAFETY: the texture holds the picture that is held, or one taken for the same again.
            unsafe { generator.moved(&mut own.shared, number, decoded?, phase) }
        });
        // SAFETY: the caller's live renderer; a buffer of the engine's, in the held picture's own
        // shape, which outlives the draw.
        unsafe {
            let shown = moved.is_some_and(|buffer| self.texture.show_moved(renderer, buffer));
            self.draw_picture(renderer, fresh || shown, true);
            self.texture.show_decoded(renderer);
            shown
        }
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::time::Instant;

    use super::super::frame_gen::Arrival;
    use super::super::frame_gen::timing::Shows;
    use super::super::frame_gen_metal::native::test_pair;
    use super::*;

    const REFRESH_US: u64 = 8_333;

    /// Polls until `done`, as the loop does.
    fn until(
        generator: &mut Generator,
        shared: &mut FrameGen,
        done: impl Fn(&Generator, &FrameGen) -> bool,
    ) -> bool {
        let begun = Instant::now();
        while begun.elapsed() < Duration::from_secs(30) {
            generator.poll(shared, 0, REFRESH_US);
            if done(generator, shared) {
                return true;
            }
            std::thread::sleep(Duration::from_millis(1));
        }
        false
    }

    #[test]
    fn searches_finished_before_the_next_picture_count_once_towards_the_limit() {
        use nightjar_core::frame_gen::Search;
        let size = (1280, 720);
        let engine = Engine::new(Screen::own().unwrap(), size.0, size.1).unwrap();
        let mut generator = Generator {
            stage: Stage::Ready(Box::new(engine)),
            place: Place { queue: 0, size },
            rest: HeatRest::default(),
            looked_at: None,
            left_out: false,
        };
        let mut shared = FrameGen::default();
        shared.tried(Trial {
            search: Search::Shader,
            size,
            right: 1.0,
            took: Duration::from_micros(500),
        });
        assert_eq!(shared.choose(REFRESH_US), Some(Search::Shader));
        let screen = DisplayScreen {
            refresh_us: REFRESH_US,
            shows: Shows::AtRefresh,
            refreshed_us: None,
        };
        let pictures = test_pair(size.0, size.1).unwrap();
        // Keep the average above budget regardless of the test GPU's speed.
        shared.cost(0, 100_000, REFRESH_US);
        let feed = |generator: &mut Generator, shared: &mut FrameGen, now_us, number: u32| {
            let picture = pictures[(number as usize - 1) % 2].as_ptr();
            // SAFETY: our pictures stay alive throughout the test.
            unsafe { generator.went_out(shared, &screen, now_us, number, picture, false) };
            let Stage::Ready(engine) = &generator.stage else {
                return None;
            };
            assert!(engine.settle());
            assert_eq!(engine.failure(), None);
            let took = engine.took();
            Some((took.search + took.draw).as_micros() as u64)
        };
        feed(&mut generator, &mut shared, 1, 1).unwrap();
        let second = feed(&mut generator, &mut shared, 2, 2).unwrap();
        // A second present consumes the comparison. Counting it again at poll would stop generation.
        feed(&mut generator, &mut shared, 3_999_999, 2).unwrap();
        let average = (7 * 100_000 + second) / 8;
        assert!(
            shared
                .summary()
                .contains(&format!("{average} us GPU a picture"))
        );
        generator.poll(&mut shared, 4_000_000, REFRESH_US);
        assert!(shared.on());

        // The next completion must stop generation before another search starts.
        let third = feed(&mut generator, &mut shared, 4_000_001, 3).unwrap();
        assert_eq!(feed(&mut generator, &mut shared, 4_000_002, 4), None);
        assert_eq!(shared.state(), Err(Off::Slow));
        let average = (7 * average + third) / 8;
        assert!(
            shared
                .summary()
                .contains(&format!("{average} us GPU a picture"))
        );
        assert!(!generator.awaits());
    }

    /// From its thread to a picture moved on, the way a stream uses it. Without a layer and a queue it
    /// takes the system's device.
    #[test]
    fn a_stream_gets_its_pictures_moved_on_once_the_engine_is_made() {
        let size = (1280, 720);
        let null = std::ptr::null_mut();
        let mut shared = FrameGen::default();
        let wakes = Arc::new(AtomicUsize::new(0));
        let counted = wakes.clone();
        let wake: Wake = Arc::new(move || {
            counted.fetch_add(1, Ordering::SeqCst);
        });
        // SAFETY: null for both is allowed.
        let mut generator =
            unsafe { Generator::start(null, null, size, (REFRESH_US, Method::Automatic), wake) }
                .unwrap();
        assert!(generator.is_for(null, size) && !generator.is_for(null, (1920, 1080)));
        assert!(until(&mut generator, &mut shared, |g, s| {
            s.on() || matches!(g.stage, Stage::Gone)
        }));
        if let Err(off) = shared.state() {
            // A virtual Mac's graphics may be too slow for a quarter of a refresh, never wrong.
            eprintln!("frame generation is off here: {off:?}");
            assert_eq!(off, Off::Slow);
            return;
        }
        eprintln!("frame generation searches with {:?}", shared.state());
        let mut screen = DisplayScreen {
            refresh_us: REFRESH_US,
            shows: Shows::AtRefresh,
            refreshed_us: None,
        };
        let pictures = test_pair(size.0, size.1).unwrap();
        for (number, picture) in (1..).zip(&pictures) {
            // SAFETY: live pictures of ours.
            unsafe { generator.went_out(&mut shared, &screen, 0, number, picture.as_ptr(), false) };
            assert!(generator.awaits());
            std::thread::sleep(Duration::from_millis(200));
        }
        assert!(until(&mut generator, &mut shared, |g, _| g.knows(2)));
        assert!(!generator.awaits());
        // It is told a moment after the motion can be read.
        assert!(until(&mut generator, &mut shared, |_, _| {
            wakes.load(Ordering::SeqCst) > 0
        }));
        // The PC sends the second again: its motion stays, and the third has none of its own.
        let newest = pictures[1].as_ptr();
        // SAFETY: as above.
        unsafe { generator.went_out(&mut shared, &screen, 0, 3, newest, false) };
        assert!(until(&mut generator, &mut shared, |g, _| !g.awaits()));
        assert!(generator.knows(2) && !generator.knows(3));
        // SAFETY: as above.
        let mut draw = |generator: &mut Generator, number, phase| unsafe {
            generator.moved(&mut shared, number, newest, phase)
        };
        assert!(draw(&mut generator, 2, 0.5).is_some_and(|moved| moved != newest));
        assert_eq!(draw(&mut generator, 2, 0.0), None);
        assert_eq!(draw(&mut generator, 3, 0.5), None, "it is the second again");
        // Heat stops it, and it goes on later.
        assert_eq!(generator.heat(0, Heat::Hot), None);
        assert_eq!(generator.heat(10_000, Heat::Hot), Some(true));
        assert_eq!(draw(&mut generator, 2, 0.5), None);
        assert_eq!(generator.heat(11_000, Heat::Normal), None);
        assert_eq!(generator.heat(71_000, Heat::Normal), Some(false));
        // A screen with a refresh for each picture and no more has nothing searched.
        screen.refresh_us = 16_667;
        for number in 4..12 {
            let at = u64::from(number) * 16_667;
            let new = Arrival {
                number,
                host_us: at,
                ..Arrival::default()
            };
            shared.picture(new, at, &screen);
        }
        // SAFETY: as above.
        unsafe { generator.went_out(&mut shared, &screen, 0, 11, newest, false) };
        assert!(generator.left_out && !generator.awaits());
        screen.refresh_us = REFRESH_US;
        screen.refreshed_us = Some(4_000);
        // SAFETY: as above.
        unsafe { generator.went_out(&mut shared, &screen, 0, 12, newest, false) };
        assert!(!generator.left_out && generator.awaits());
    }
}
