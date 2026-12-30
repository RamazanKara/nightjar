//! The magnifier's part of a frame (nightjar #309, `docs/designs/38-magnifier.md`): the picture
//! drawn once more, enlarged about one point and cut to the lens. `nightjar_policy::magnifier` says
//! where, the app draws the frame around it. Closed it costs one test a frame.

use nightjar_policy::magnifier::Draw;

use super::super::*;

/// Without a new picture for this long, a lens that moved is drawn again on the last one. Before
/// that the next picture carries the change, so dragging adds no presents to a running stream.
const IDLE_REDRAW: Duration = Duration::from_millis(50);

/// The longest side of an enlarged picture, in pixels: Direct3D 11 draws into no viewport past
/// 32767. The zoom stops short of that instead of drawing something wrong.
const LONGEST_SIDE: f32 = 32_000.0;

/// The way the picture itself went into this frame, which its enlarged part follows.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Way {
    /// SDL drew the texture.
    Sdl,
    /// Windows' own pass drew the decoder's picture into the back buffer (`direct`).
    Direct,
    /// The 3D LUT's pass.
    Lut,
}

/// Whether this stream's picture can be magnified now.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LensSupport {
    Available,
    /// No picture yet.
    Starting,
    /// Nothing draws the picture in this window: a display plane shows the decoder's (Linux without
    /// a desktop), or it is on a connected monitor and this screen is its touchpad.
    Planes,
}

/// `elsewhere`: the picture is on a display plane or a connected monitor. `drawn`: one was shown here.
fn support(elsewhere: bool, drawn: bool) -> LensSupport {
    match (elsewhere, drawn) {
        (true, _) => LensSupport::Planes,
        (false, true) => LensSupport::Available,
        (false, false) => LensSupport::Starting,
    }
}

/// The lens of one stream as it is drawn.
#[derive(Debug, Default)]
pub(in crate::stream) struct Lens {
    draw: Option<Draw>,
    /// When a moved lens is drawn without waiting for a picture any longer.
    redraw_at: Option<Instant>,
    /// When the last new picture was drawn with the lens open.
    picture_at: Option<Instant>,
}

impl Lens {
    pub(in crate::stream) fn is_open(&self) -> bool {
        self.draw.is_some()
    }

    /// Takes the lens as it is now. True when it has to be drawn right away.
    fn set(&mut self, draw: Option<Draw>, now: Instant) -> bool {
        if self.draw == draw {
            return false;
        }
        let shown_or_hidden = self.draw.is_some() != draw.is_some();
        self.draw = draw;
        if shown_or_hidden {
            self.redraw_at = None;
            self.picture_at = None;
            return true;
        }
        let due = self.picture_at.map_or(now, |at| at + IDLE_REDRAW);
        if now >= due {
            return true;
        }
        self.redraw_at = Some(due);
        false
    }

    /// A frame is drawn: it shows the lens as it is. `fresh`: with a new picture.
    fn drawn(&mut self, fresh: bool, now: Instant) {
        self.redraw_at = None;
        if fresh {
            self.picture_at = Some(now);
        }
    }

    /// Whether the wait for a picture is over.
    pub(super) fn take_due(&mut self, now: Instant) -> bool {
        let due = self.redraw_at.is_some_and(|at| now >= at);
        if due {
            self.redraw_at = None;
        }
        due
    }

    /// How long that wait still lasts.
    pub(super) fn due_in(&self, now: Instant) -> Option<Duration> {
        Some(self.redraw_at?.saturating_duration_since(now))
    }
}

/// The lens's pixels of an `output`, and the whole picture enlarged about the lens's spot, for a
/// picture drawn at `picture`. None where no pixel of the output is the lens's.
fn cut(lens: &Draw, output: (i32, i32), picture: &SDL_FRect) -> Option<(SDL_Rect, SDL_FRect)> {
    let numbers = [
        lens.lens.x,
        lens.lens.y,
        lens.lens.w,
        lens.lens.h,
        lens.spot.0,
        lens.spot.1,
        lens.zoom,
    ];
    if !numbers.into_iter().all(f32::is_finite) {
        return None;
    }
    let (width, height) = (output.0 as f32, output.1 as f32);
    let (left, top) = (
        (lens.lens.x * width).round().max(0.0),
        (lens.lens.y * height).round().max(0.0),
    );
    let (right, bottom) = (
        (lens.lens.right() * width).round().min(width),
        (lens.lens.bottom() * height).round().min(height),
    );
    if right - left < 1.0 || bottom - top < 1.0 || picture.w < 1.0 || picture.h < 1.0 {
        return None;
    }
    let zoom = lens
        .zoom
        .min(LONGEST_SIDE / picture.w.max(picture.h))
        .max(1.0);
    let spot = (lens.spot.0 * width, lens.spot.1 * height);
    Some((
        SDL_Rect {
            x: left as i32,
            y: top as i32,
            w: (right - left) as i32,
            h: (bottom - top) as i32,
        },
        SDL_FRect {
            x: spot.0 + (picture.x - spot.0) * zoom,
            y: spot.1 + (picture.y - spot.1) * zoom,
            w: picture.w * zoom,
            h: picture.h * zoom,
        },
    ))
}

impl Streaming {
    /// Whether the picture can be magnified, for the Control Center's tile.
    pub fn lens_support(&self) -> LensSupport {
        support(
            self.kms_usable() || self.on_monitor(),
            self.first_frame && self.mobile.last_video_rect.is_some(),
        )
    }

    /// Shows, moves or, with None, takes away the lens.
    pub fn set_lens(&mut self, draw: Option<Draw>) {
        if self.lens.set(draw, Instant::now()) {
            self.needs_redraw = true;
        }
    }

    /// Whether the lens is open, which needs a picture that can be drawn at another size: the
    /// passes that write a decoder's planes into the window draw one texel to one pixel and
    /// nothing else, so those pictures go through the video texture while it is.
    pub(in crate::stream) fn lens_reads_texture(&self) -> bool {
        self.lens.is_open()
    }

    /// Draws the enlarged part over the picture, which went into this frame by `way` at `picture`
    /// from `texture`. A screenshot leaves the lens out.
    ///
    /// # Safety
    /// `renderer` and `texture` are live, on the presenting thread, with the picture drawn.
    pub(super) unsafe fn draw_lens(
        &mut self,
        renderer: *mut SDL_Renderer,
        picture: &SDL_FRect,
        output: (i32, i32),
        mut texture: *mut SDL_Texture,
        way: Way,
        fresh: bool,
    ) {
        let Some(lens) = self.lens.draw else {
            return;
        };
        self.lens.drawn(fresh, Instant::now());
        if self.capture_wanted {
            return;
        }
        let Some((clip, enlarged)) = cut(&lens, output, picture) else {
            return;
        };
        #[cfg(windows)]
        if way == Way::Direct
            && self
                .texture
                .draw_direct_cut(renderer, &enlarged, texture, clip)
        {
            return;
        }
        // SAFETY: the caller's renderer and texture; the clip is taken off again on every path.
        unsafe {
            SDL_SetRenderClipRect(renderer, &clip);
            if way != Way::Lut || !self.draw_lut_again(renderer, &enlarged, texture) {
                if texture == self.texture.texture {
                    texture = self.texture.sdl_texture(renderer);
                }
                let source = self.texture.source_rect(texture, &enlarged);
                if self.settings.flip_screen && cfg!(target_os = "ios") {
                    frame_warp::render_flipped(
                        renderer,
                        texture,
                        source.as_ref(),
                        &enlarged,
                        &mut self.texture.warp_mesh,
                    );
                } else {
                    frame_warp::render_texture(
                        renderer,
                        texture,
                        source.as_ref(),
                        &enlarged,
                        &self.texture.warp,
                        &mut self.texture.warp_mesh,
                    );
                }
            }
            SDL_SetRenderClipRect(renderer, std::ptr::null());
        }
    }

    /// The picture through the 3D LUT once more, at `enlarged`.
    ///
    /// # Safety
    /// As `draw_lens`, after the LUT drew this frame's picture.
    unsafe fn draw_lut_again(
        &mut self,
        renderer: *mut SDL_Renderer,
        enlarged: &SDL_FRect,
        mut texture: *mut SDL_Texture,
    ) -> bool {
        let flip = self.settings.flip_screen && cfg!(target_os = "ios");
        // SAFETY: the caller's contract.
        unsafe {
            // Direct3D 11's pass left its result in a texture of its own.
            #[cfg(windows)]
            if self.lut.draw_finished(renderer, enlarged, flip) {
                return true;
            }
            if texture == self.texture.texture {
                texture = self.texture.sdl_texture(renderer);
            }
            let source = self.texture.source_rect(texture, enlarged);
            let ten_bit = self.texture.is_ten_bit_source();
            self.lut.draw_video(
                renderer,
                texture,
                source.as_ref(),
                enlarged,
                flip,
                &self.texture.warp,
                &mut self.texture.warp_mesh,
                ten_bit,
                #[cfg(windows)]
                None,
            )
        }
    }
}

#[cfg(test)]
mod tests {
    use nightjar_policy::magnifier::{Magnifier, Rect, Saved, View};

    use super::*;

    fn draw(lens: Rect, spot: (f32, f32), zoom: f32) -> Draw {
        Draw { lens, spot, zoom }
    }

    #[test]
    fn a_picture_on_a_monitor_or_a_display_plane_has_no_lens_here() {
        assert_eq!(support(true, true), LensSupport::Planes);
        assert_eq!(support(true, false), LensSupport::Planes);
        assert_eq!(support(false, true), LensSupport::Available);
        assert_eq!(support(false, false), LensSupport::Starting);
    }

    #[test]
    fn the_spot_stays_where_it_is_and_the_rest_moves_away_from_it() {
        let picture = SDL_FRect {
            x: 0.0,
            y: 60.0,
            w: 1920.0,
            h: 1080.0,
        };
        let lens = draw(Rect::new(0.5, 0.25, 0.25, 0.25), (0.625, 0.375), 3.0);
        let (clip, enlarged) = cut(&lens, (1920, 1200), &picture).unwrap();
        assert_eq!((clip.x, clip.y, clip.w, clip.h), (960, 300, 480, 300));
        let spot = (0.625 * 1920.0, 0.375 * 1200.0);
        let at = |rect: &SDL_FRect| ((spot.0 - rect.x) / rect.w, (spot.1 - rect.y) / rect.h);
        let (before, after) = (at(&picture), at(&enlarged));
        assert!((before.0 - after.0).abs() < 1e-5 && (before.1 - after.1).abs() < 1e-5);
        assert_eq!((enlarged.w, enlarged.h), (5760.0, 3240.0));
    }

    /// Wherever the player drags it, the enlarged picture covers the whole lens: no edge of the
    /// window or of a black bar shows in it.
    #[test]
    fn the_enlarged_picture_fills_the_lens_everywhere() {
        let output = (2560, 1440);
        let rect = SDL_FRect {
            x: 0.0,
            y: 180.0,
            w: 2560.0,
            h: 1080.0,
        };
        for spot in [(0.0, 0.0), (1.0, 1.0), (0.5, 0.0), (0.2, 0.9)] {
            for zoom in [1.25, 2.0, 6.0] {
                let mut magnifier = Magnifier::new(Saved {
                    spot,
                    zoom,
                    ..Saved::default()
                });
                magnifier.set_open(true);
                magnifier.set_view(View {
                    picture: Rect::new(rect.x, rect.y, rect.w, rect.h),
                    screen: Rect::new(0.0, 0.0, 2560.0, 1440.0),
                    density: 1.0,
                });
                let lens = magnifier
                    .placement()
                    .unwrap()
                    .draw(Rect::new(0.0, 0.0, 2560.0, 1440.0))
                    .unwrap();
                let (clip, big) = cut(&lens, output, &rect).unwrap();
                // One pixel of rounding.
                assert!(big.x <= clip.x as f32 + 1.0 && big.y <= clip.y as f32 + 1.0);
                assert!(big.x + big.w >= (clip.x + clip.w) as f32 - 1.0);
                assert!(big.y + big.h >= (clip.y + clip.h) as f32 - 1.0);
            }
        }
    }

    #[test]
    fn a_lens_without_a_pixel_and_a_side_past_the_gpus_limit() {
        let picture = SDL_FRect {
            x: 0.0,
            y: 0.0,
            w: 7680.0,
            h: 4320.0,
        };
        let output = (7680, 4320);
        assert!(
            cut(
                &draw(Rect::new(1.0, 0.0, 0.2, 0.2), (1.0, 0.0), 2.0),
                output,
                &picture
            )
            .is_none()
        );
        assert!(
            cut(
                &draw(Rect::new(f32::NAN, 0.0, 0.2, 0.2), (0.0, 0.0), 2.0),
                output,
                &picture
            )
            .is_none()
        );
        let (_, enlarged) = cut(
            &draw(Rect::new(0.0, 0.0, 0.2, 0.2), (0.0, 0.0), 6.0),
            output,
            &picture,
        )
        .unwrap();
        assert!(enlarged.w < 32_767.0);
    }

    /// While pictures arrive a drag adds no frame of its own; on a still picture it does.
    #[test]
    fn a_moved_lens_rides_the_next_picture_and_waits_only_without_one() {
        let now = Instant::now();
        let at = |x: f32| Some(draw(Rect::new(x, 0.1, 0.2, 0.2), (x, 0.1), 2.0));
        let mut lens = Lens::default();
        assert!(!lens.set(None, now), "closed and staying so");
        assert!(lens.set(at(0.1), now), "opened");
        lens.drawn(true, now);
        let soon = now + Duration::from_millis(5);
        assert!(!lens.set(at(0.2), soon));
        assert!(!lens.take_due(soon));
        assert_eq!(lens.due_in(soon), Some(Duration::from_millis(45)));
        // The next picture takes it along.
        lens.drawn(true, now + Duration::from_millis(8));
        assert!(!lens.take_due(now + Duration::from_secs(1)));
        // Then none comes: this move is drawn when the wait is over, the ones after it at once.
        assert!(!lens.set(at(0.3), now + Duration::from_millis(20)));
        assert!(lens.take_due(now + Duration::from_millis(58)));
        assert!(!lens.take_due(now + Duration::from_millis(58)), "once");
        lens.drawn(false, now + Duration::from_millis(58));
        assert!(lens.set(at(0.4), now + Duration::from_millis(60)));
        assert!(!lens.set(at(0.4), now + Duration::from_millis(61)));
        assert!(lens.set(None, now + Duration::from_millis(62)), "closed");
        assert!(!lens.is_open());
    }
}
