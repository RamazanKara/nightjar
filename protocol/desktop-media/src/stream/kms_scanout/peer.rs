//! Split screen on display planes (`nightjar_policy::split_screen`, `stream::split`): the side
//! that presents keeps the planes, and the other side's pictures go on a second picture plane of
//! the same CRTC (`plan::split_candidates`), put out in the same atomic commit as its own. Both
//! sides' pictures are the decoder's own DMA-BUFs, so neither is copied or drawn.
//!
//! The second plane takes pictures of the format the planes were chosen for; a picture of
//! another one gives the planes up, and both sides are drawn by the renderer. A commit that
//! changes the second plane waits for the refresh (no async flip), so the framebuffer and picture
//! it replaces are off the screen once it returns.

use nightjar_policy::split_screen::{self as policy, Side};

use super::*;

/// What split screen asks of the planes: how the screen is cut, and the side whose stream holds
/// them (the one that presents).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SplitWish {
    pub layout: policy::Layout,
    pub side: Side,
}

impl SplitWish {
    /// A side's half of a CRTC of `size`, as a plane rect for a picture of `picture`.
    pub(super) fn half(
        &self,
        side: Side,
        size: (u32, u32),
        picture: (u32, u32),
    ) -> plan::PlaneRect {
        let r = policy::side_rects((size.0 as i32, size.1 as i32), self.layout)[side.index()];
        plan::PlaneRect {
            src_x: 0,
            src_y: 0,
            src_w: picture.0,
            src_h: picture.1,
            crtc_x: r.x,
            crtc_y: r.y,
            crtc_w: r.w.max(1) as u32,
            crtc_h: r.h.max(1) as u32,
        }
    }
}

/// The other side's picture plane.
pub(super) struct PeerPlane {
    /// Framebuffers by VA surface, as the stream's own (`Engaged::fbs`).
    fbs: FbCache<(Framebuffer, plan::FbLayout)>,
    generation: Option<crate::dmabuf::Generation>,
    /// The other side's pool, kept alive while its surfaces' framebuffers are (`Engaged::pool`).
    pool: Option<crate::dmabuf::FramesRef>,
    retired: Vec<Framebuffer>,
    pub(super) next_fb: u32,
    pub(super) shown_fb: u32,
    pub(super) rect: plan::PlaneRect,
    pub(super) shown_rect: Option<plan::PlaneRect>,
    /// The picture the next commit shows, and the one on the screen: both out of the other side's
    /// decoder pool until replaced.
    pending: Option<Pending>,
    on_screen: Option<Pending>,
    color: (i32, i32),
    hdr: bool,
    pub(super) props_dirty: bool,
}

impl PeerPlane {
    pub(super) fn new() -> Self {
        Self {
            fbs: FbCache::new(FB_CACHE_CAPACITY),
            generation: None,
            pool: None,
            retired: Vec::new(),
            next_fb: 0,
            shown_fb: 0,
            rect: plan::PlaneRect {
                src_x: 0,
                src_y: 0,
                src_w: 1,
                src_h: 1,
                crtc_x: 0,
                crtc_y: 0,
                crtc_w: 1,
                crtc_h: 1,
            },
            shown_rect: None,
            pending: None,
            on_screen: None,
            color: (1, 0),
            hdr: false,
            props_dirty: true,
        }
    }

    /// Every framebuffer it holds, for the planes' release.
    pub(super) fn release(mut self, card: &Card) {
        self.pending = None;
        self.on_screen = None;
        for (fb, _) in self.fbs.take_all() {
            card.remove_fb(fb);
        }
        for fb in self.retired {
            card.remove_fb(fb);
        }
    }

    /// Whether the next commit changes the plane.
    pub(super) fn changed(&self) -> bool {
        self.next_fb != 0 && (self.next_fb != self.shown_fb || self.shown_rect != Some(self.rect))
    }

    /// Whether the next commit changes the second plane at all: its picture, place or colour
    /// properties, which `peer_sets` puts in the same commit as this side's.
    pub(super) fn will_change(&self) -> bool {
        self.changed() || (self.props_dirty && self.next_fb != 0)
    }

    /// After a commit that showed `next_fb`: the picture it shows is kept, the one it replaced goes
    /// back to its pool, and framebuffers put out of the cache since are removed (the commit
    /// waited for the refresh).
    pub(super) fn committed(&mut self, card: &Card) {
        self.shown_fb = self.next_fb;
        self.shown_rect = Some(self.rect);
        self.props_dirty = false;
        if let Some(picture) = self.pending.take() {
            self.on_screen = Some(picture);
        }
        for fb in std::mem::take(&mut self.retired) {
            card.remove_fb(fb);
        }
    }
}

impl Scanout {
    /// Split screen: the planes take the stream's half and a second plane for the other side, or
    /// (None) the whole screen. Planes taken for the other arrangement let the display go, and
    /// the next picture takes them again for this one.
    pub fn set_split(&mut self, split: Option<SplitWish>) {
        if self.split == split {
            return;
        }
        self.split = split;
        if self.engaged.is_some() {
            eprintln!(
                "nightjar: kms: split screen {}; the planes are taken again with the next picture",
                if split.is_some() { "began" } else { "ended" }
            );
            self.disengage();
        }
    }

    /// Lets the display go, as at the stream's end, while the planes stay usable: the next
    /// picture takes them again (`prepare`).
    pub fn disengage(&mut self) {
        if self.engaged.is_some() {
            self.restore();
        }
    }

    /// Whether the planes hold a second picture plane for split screen's other side.
    pub fn takes_peer(&self) -> bool {
        self.engaged()
            && self
                .engaged
                .as_ref()
                .is_some_and(|e| e.layout.peer.is_some() && e.peer.is_some())
    }

    /// Readies the other side's `decoded` picture for the second plane's next commit, in its half
    /// (`viewport`, as `prepare`'s). A picture the plane cannot take gives the planes up.
    pub fn prepare_peer(
        &mut self,
        picture: Pending,
        hdr: bool,
        viewport: impl Fn((i32, i32), (i32, i32)) -> (f32, f32, f32, f32),
    ) -> Result<(), String> {
        let result = self.prepare_peer_inner(picture, hdr, &viewport);
        if let Err(why) = &result {
            self.give_up(why);
        }
        result
    }

    fn prepare_peer_inner(
        &mut self,
        picture: Pending,
        hdr: bool,
        viewport: &Viewport<'_>,
    ) -> Result<(), String> {
        let decoded = &picture.decoded;
        if let Some(why) = &self.off {
            return Err(why.clone());
        }
        let card = &self.card;
        let engaged = self
            .engaged
            .as_mut()
            .ok_or("the planes are not up for split screen yet")?;
        let mode = engaged.snapshot.mode;
        let format = engaged.format;
        let peer = engaged
            .peer
            .as_mut()
            .ok_or("no plane for split screen's other side")?;
        let frame = decoded
            .picture
            .frame()
            .ok_or("the other side's picture is not a decoded frame")?;
        let export = frame
            .dmabuf()
            .ok_or("the other side's picture has no DMA-BUF export")?;
        let info = frame.info();
        let visible = decoded.visible.unwrap_or((info.width, info.height));
        // As `prepare_inner`'s.
        let key = match export.prime_inodes {
            Some(pair) => FbKey::Prime(pair, export.descriptor()?.objects[0].drm_format_modifier),
            None => FbKey::Vaapi(export.surface()),
        };
        let generation = export.generation();
        if peer.generation != Some(generation) {
            peer.retired
                .extend(peer.fbs.take_all().into_iter().map(|(fb, _)| fb));
            peer.generation = Some(generation);
            // SAFETY: the frames context of the live picture.
            peer.pool = Some(unsafe { crate::dmabuf::FramesRef::of(export.frames()) });
        }
        let (fb, rect) = if let Some((fb, layout)) = peer.fbs.get(key) {
            (fb.id, picture_rect(&mode, layout, visible, viewport))
        } else {
            let (layout, fds, n) = Self::export_layout(export)?;
            if (layout.format, layout.modifier) != format {
                return Err(format!(
                    "the other side's pictures are {} with modifier {:#x}, which its plane was not chosen for",
                    plan::fourcc_name(layout.format),
                    layout.modifier
                ));
            }
            let fb = card
                .add_dmabuf_fb(&layout, &fds[..n])
                .map_err(|e| format!("the other side's framebuffer cannot be made: {e}"))?;
            let (id, rect) = (fb.id, picture_rect(&mode, &layout, visible, viewport));
            let (shown, next) = (peer.shown_fb, peer.next_fb);
            let out = peer
                .fbs
                .insert(key, (fb, layout), |(fb, _)| fb.id == shown || fb.id == next);
            peer.retired.extend(out.into_iter().map(|(fb, _)| fb));
            (id, rect)
        };
        let color = (decoded.setup.color_space, decoded.setup.color_range);
        peer.next_fb = fb;
        peer.rect = rect;
        // A picture readied and not yet shown is replaced: it goes back to its pool.
        peer.pending = Some(picture);
        if (peer.color, peer.hdr) != (color, hdr) {
            (peer.color, peer.hdr) = (color, hdr);
            peer.props_dirty = true;
        }
        Ok(())
    }

    /// The second plane's sets for the next commit: its picture where it changed, and its YCbCr
    /// encoding and range where they changed. Returns whether it put anything.
    pub(super) fn peer_sets(
        engaged: &mut Engaged,
        output: &plan::Output,
        sets: &mut Vec<(u32, u32, u64)>,
    ) -> bool {
        let Some(plane) = engaged.layout.peer else {
            return false;
        };
        let Some(peer) = engaged.peer.as_ref() else {
            return false;
        };
        let (changed, dirty) = (peer.changed(), peer.props_dirty && peer.next_fb != 0);
        let (fb, rect, color, hdr) = (peer.next_fb, peer.rect, peer.color, peer.hdr);
        if changed {
            Self::put_plane(engaged, output, sets, plane, fb, Some(rect));
        }
        if dirty {
            let encoding = plan::color_encoding(color.0, hdr);
            let range = plan::color_range(color.1 != 0);
            for (name, value) in [("COLOR_ENCODING", encoding), ("COLOR_RANGE", range)] {
                let Some(v) = Self::props_of(engaged, Object::Plane(plane))
                    .and_then(|props| props.enum_value(name, value))
                else {
                    continue;
                };
                Self::put(engaged, output, sets, Object::Plane(plane), name, v);
            }
        }
        changed || dirty
    }

    /// For the layout test: the second plane with the stream's own first picture in the other
    /// side's half, so the card proves it can show both before the planes are taken.
    pub(super) fn peer_test_rect(&self, engaged: &Engaged) -> Option<plan::PlaneRect> {
        let split = self.split?;
        let size = (
            u32::from(engaged.snapshot.mode.hdisplay),
            u32::from(engaged.snapshot.mode.vdisplay),
        );
        Some(split.half(
            split.side.other(),
            size,
            (engaged.rect.src_w, engaged.rect.src_h),
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_side_takes_its_half_of_the_crtc() {
        let wish = SplitWish {
            layout: policy::Layout::SideBySide,
            side: Side::First,
        };
        let first = wish.half(Side::First, (3840, 2160), (1916, 2160));
        let second = wish.half(Side::Second, (3840, 2160), (1916, 2160));
        assert_eq!((first.crtc_x, first.crtc_w, first.crtc_h), (0, 1916, 2160));
        assert_eq!((second.crtc_x, second.crtc_w), (1924, 1916));
        assert_eq!((second.src_w, second.src_h), (1916, 2160));
        let stacked = SplitWish {
            layout: policy::Layout::TopBottom,
            side: Side::Second,
        };
        let bottom = stacked.half(Side::Second, (1920, 1080), (1920, 538));
        assert_eq!(
            (bottom.crtc_y, bottom.crtc_h, bottom.crtc_w),
            (542, 538, 1920)
        );
    }

    #[test]
    fn the_second_plane_changes_only_with_a_picture_or_a_new_place() {
        let mut peer = PeerPlane::new();
        assert!(!peer.changed(), "nothing to show before its first picture");
        assert!(!peer.will_change(), "no picture to put its properties on");
        peer.next_fb = 7;
        assert!(peer.changed());
        peer.shown_fb = 7;
        peer.shown_rect = Some(peer.rect);
        assert!(!peer.changed(), "the same picture in the same place");
        peer.rect.crtc_x = 962;
        assert!(peer.changed(), "moved");
        peer.shown_rect = Some(peer.rect);
        peer.next_fb = 9;
        assert!(peer.changed(), "a new picture");
    }

    #[test]
    fn the_second_planes_colour_changes_also_block_the_commit() {
        let mut peer = PeerPlane::new();
        peer.next_fb = 7;
        peer.shown_fb = 7;
        peer.shown_rect = Some(peer.rect);
        assert!(!peer.changed());
        peer.props_dirty = true;
        assert!(
            peer.will_change(),
            "colour properties go in the same commit"
        );
    }
}
