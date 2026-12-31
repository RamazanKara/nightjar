//! Getting a decoded picture into the video texture: making the texture for the picture's format, and
//! the upload, import or GPU copy each decoder path needs.

use super::*;

#[cfg(any(target_os = "macos", target_os = "ios", target_os = "tvos"))]
#[path = "macos_cache.rs"]
mod macos_cache;
#[cfg(any(target_os = "macos", target_os = "ios", target_os = "tvos"))]
pub(super) use macos_cache::any as vt_wrapped;

/// Borrowed or movable picture source for `VideoTexture::upload` / `upload_take`.
pub(super) enum FrameSource<'a> {
    Ref(&'a media::Frame),
    Owned(&'a mut media::Picture),
}

impl FrameSource<'_> {
    pub(super) fn frame(&self) -> &media::Frame {
        match self {
            Self::Ref(frame) => frame,
            Self::Owned(picture) => picture.frame().expect("checked Frame variant"),
        }
    }

    /// Moves the frame out when owned (zero `av_frame_clone`), else clones a reference.
    pub(super) fn take_or_ref(&mut self) -> Option<media::Frame> {
        match self {
            Self::Ref(frame) => frame.reference(),
            Self::Owned(picture) => picture.take_frame(),
        }
    }

    /// Moves the frame out when owned, without cloning a borrowed reference.
    #[cfg(windows)]
    pub(super) fn take_owned(&mut self) -> Option<media::Frame> {
        match self {
            Self::Ref(_) => None,
            Self::Owned(picture) => picture.take_frame(),
        }
    }
}

/// An NT shared handle returned by `CreateSharedHandle`, closed once here (the opened
/// `ID3D11Texture2D` holds its own reference to the resource after the open).
#[cfg(windows)]
struct OwnedSharedHandle(windows::Win32::Foundation::HANDLE);

#[cfg(windows)]
impl Drop for OwnedSharedHandle {
    fn drop(&mut self) {
        // SAFETY: Owned handle created by `CreateSharedHandle` and closed once here.
        if !self.0.is_invalid() {
            let _ = unsafe { windows::Win32::Foundation::CloseHandle(self.0) };
        }
    }
}

/// `DXGI_FORMAT_NV12`'s value (the 8-bit format the D3D12VA rung opens), compared as a
/// number so the shape gate below stays pure.
#[cfg(windows)]
const D3D12_NV12_FORMAT: u32 = 103;

/// `DXGI_FORMAT_P010`'s value (the 10-bit format the D3D12VA rung opens), compared as a
/// number so the shape gate below stays pure.
#[cfg(windows)]
const D3D12_P010_FORMAT: u32 = 104;

/// `DXGI_FORMAT_AYUV`'s value (the 8-bit packed 4:4:4 format), compared as a number
/// so the shape gate below stays pure.
#[cfg(windows)]
const D3D12_AYUV_FORMAT: u32 = 100;

/// `DXGI_FORMAT_Y410`'s value (the 10-bit packed 4:4:4 format), compared as a number
/// so the shape gate below stays pure.
#[cfg(windows)]
const D3D12_Y410_FORMAT: u32 = 101;

/// Whether a D3D12VA lease format is a packed 4:4:4 format (AYUV/Y410), drawn by
/// `upload_d3d12` through the 4:4:4 surface entry instead of the copied texture.
/// Pure, so the branch decision is testable without a GPU.
#[cfg(windows)]
fn d3d12_format_is_444(format: u32) -> bool {
    matches!(format, D3D12_AYUV_FORMAT | D3D12_Y410_FORMAT)
}

/// The pure gate for presenting a native D3D12VA picture: exactly one matched
/// format/depth pair — NV12 (103) with `ten_bit=false`, P010 (104) with
/// `ten_bit=true`, AYUV (100) with `ten_bit=false`, or Y410 (101) with
/// `ten_bit=true` — a positive display size inside the coded extent, and a
/// leased/opened texture of exactly the coded size in that format. A mismatched pair
/// (NV12 claiming 10-bit, P010 claiming 8-bit, AYUV claiming 10-bit, …) fails
/// visibly in `upload_d3d12`, never by a conversion copy.
#[cfg(windows)]
#[allow(clippy::too_many_arguments)]
fn d3d12_texture_shape_ok(
    coded_width: i32,
    coded_height: i32,
    display_width: i32,
    display_height: i32,
    ten_bit: bool,
    format: u32,
    width: u32,
    height: u32,
) -> bool {
    let format_ok = matches!(
        (format, ten_bit),
        (D3D12_NV12_FORMAT, false)
            | (D3D12_P010_FORMAT, true)
            | (D3D12_AYUV_FORMAT, false)
            | (D3D12_Y410_FORMAT, true)
    );
    format_ok
        && coded_width > 0
        && coded_height > 0
        && display_width > 0
        && display_height > 0
        && display_width <= coded_width
        && display_height <= coded_height
        && width == coded_width as u32
        && height == coded_height as u32
}

/// Which native (non-FFmpeg) decoder produced a picture the presenter is about
/// to show, for [`native_picture_route`].
#[cfg(any(windows, target_os = "linux", test))]
#[cfg_attr(not(test), allow(dead_code))]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum NativePictureKind {
    Vk,
    D3d12,
    V4l2,
    Vaapi,
}

/// How the presenter shows one native picture. Only the HLG transfer (18)
/// leaves the ordinary route, and each kind then takes the HLG draw its
/// downstream already makes for an FFmpeg picture of the same shape.
#[cfg(any(windows, target_os = "linux", test))]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum NativePictureRoute {
    /// The kind's ordinary draw: sampled (Vulkan), copied (D3D12VA) or
    /// imported (V4L2). SDR, PQ and unspecified transfers all stay here.
    Normal,
    /// HLG sampled in place by the plane shader with the HLG flag and
    /// display, as a Vulkan-video picture is drawn (`upload_vulkan`).
    HlgPlanes,
    /// HLG copied into the video texture, then drawn as HLG by the copied
    /// D3D11VA downstream (`picture_transfer` -> direct pass, or the SDL
    /// RGB conversion it already makes for HLG).
    HlgCopied,
    /// HLG imported as DMA-BUF with `hlg_frame` set — the route an FFmpeg
    /// VA-API HLG picture takes on the OpenGL renderer. The plane-shader
    /// HLG entry (`upload_hlg`, from memory-mapped planes) is
    /// gpu-renderer-only, and the DMA-BUF importer imports only into
    /// OpenGL, which is the only renderer this rung opens on.
    HlgImported,
}

#[cfg(any(windows, target_os = "linux"))]
impl NativePictureRoute {
    fn is_hlg(self) -> bool {
        !matches!(self, Self::Normal)
    }
}

/// The one routing decision for a native picture: HLG (transfer 18) by kind,
/// everything else ordinary — PQ, SDR and unspecified transfers never change
/// route. Pure, so the matrix is unit-testable without a GPU.
#[cfg(any(windows, target_os = "linux", test))]
pub(super) fn native_picture_route(kind: NativePictureKind, color_trc: i32) -> NativePictureRoute {
    if color_trc != TRC_HLG {
        return NativePictureRoute::Normal;
    }
    match kind {
        NativePictureKind::Vk => NativePictureRoute::HlgPlanes,
        NativePictureKind::D3d12 => NativePictureRoute::HlgCopied,
        NativePictureKind::V4l2 => NativePictureRoute::HlgImported,
        NativePictureKind::Vaapi => NativePictureRoute::HlgImported,
    }
}

/// The peaks in a picture's own metadata, for SDL's draw to follow (`followed_headroom`).
// Linux and macOS (unix): Windows' draw pass reads them itself.
#[cfg(unix)]
fn picture_peaks(picture: &media::Picture) -> super::super::tone_map::Dynamic {
    let (dolby_vision, hdr10_plus) = match picture {
        media::Picture::Frame(frame) => (None, frame.hdr10_plus_peak()),
        media::Picture::VkVideo { meta, .. } => (None, meta.hdr10_plus_peak),
        #[cfg(target_os = "linux")]
        media::Picture::V4l2Video { meta, .. } | media::Picture::VaapiVideo { meta, .. } => {
            (None, meta.hdr10_plus_peak)
        }
        // A profile 5 (IPT) picture is drawn as HDR10, so its RPU's peak is not its own.
        #[cfg(any(target_os = "macos", target_os = "ios", target_os = "tvos"))]
        media::Picture::VtPixelBuffer { meta, .. } => (
            meta.dolby_vision
                .filter(|dovi| !dovi.ipt)
                .and_then(|dovi| dovi.peak),
            meta.hdr10_plus_peak,
        ),
        media::Picture::GpuPlanes { .. } | media::Picture::Taken => (None, None),
    };
    super::super::tone_map::Dynamic {
        dolby_vision,
        hdr10_plus,
    }
}

impl VideoTexture {
    /// The headroom that has SDL tone map the current PQ picture by its own peak, as Windows'
    /// draw pass does; None leaves the texture to the peak the stream names, or the one taken where
    /// it names none (`unnamed_headroom`). Needs the patched SDL, whose draws read a texture's
    /// headroom anew.
    // Linux and macOS (unix), whose SDL is built with that patch.
    #[cfg(unix)]
    fn followed_headroom(&mut self, renderer: *mut SDL_Renderer, white_level: f32) -> Option<f32> {
        if !self.hdr_frame || !crate::sdl::texture_headroom_follows(renderer) {
            return None;
        }
        let (headroom, source) = super::super::tone_map::picture_headroom(
            self.followed.source.is_some(),
            self.followed.peaks,
            self.hdr_metadata
                .filter(|_| self.hdr_mode == Some(true))
                .and_then(static_peak),
            80.0 * white_level,
        )?;
        if self.followed.source != Some(source) {
            eprintln!(
                "nightjar: HDR tone mapping follows {}, headroom {headroom:.2}",
                source.describe()
            );
            self.followed.source = Some(source);
        }
        Some(headroom)
    }

    pub(super) fn ensure(
        &mut self,
        renderer: *mut SDL_Renderer,
        format: SDL_PixelFormat,
        width: i32,
        height: i32,
        space: SDL_Colorspace,
        white_level: f32,
    ) -> bool {
        self.ensure_with(
            renderer,
            format,
            width,
            height,
            space,
            white_level,
            None,
            std::ptr::null_mut(),
        )
    }

    fn can_reuse(
        &self,
        format: SDL_PixelFormat,
        size: (i32, i32),
        space: SDL_Colorspace,
        white_level: f32,
        texture_headroom: Option<f32>,
        pixel_buffer: *mut c_void,
    ) -> bool {
        let (width, height) = size;
        // Each VideoToolbox picture has its own backing. A later CPU upload must also
        // replace an imported/pooled texture before writing to it.
        #[cfg(any(target_os = "macos", target_os = "ios", target_os = "tvos"))]
        let reusable = pixel_buffer.is_null()
            && self.held.is_none()
            && self.held_vt.is_none()
            && self.importer.is_none();
        #[cfg(not(any(target_os = "macos", target_os = "ios", target_os = "tvos")))]
        let reusable = pixel_buffer.is_null();
        // Linux and macOS (unix): only a renderer whose draws read a changed headroom has a source.
        #[cfg(unix)]
        let follows = self.followed.source.is_some();
        // Windows (not unix): its draw pass maps, not SDL.
        #[cfg(not(unix))]
        let follows = false;
        let headroom_reusable = self.texture_headroom == texture_headroom
            || ((format == SDL_PIXELFORMAT_RGBA64_FLOAT || follows)
                && self.texture_headroom.is_some()
                && texture_headroom.is_some());
        let white_reusable = self.white_level == white_level || space == SDL_COLORSPACE_SRGB_LINEAR;
        reusable
            && !self.texture.is_null()
            && self.format == format
            && self.width == width
            && self.height == height
            && self.colorspace == space
            && white_reusable
            && headroom_reusable
    }

    // Linux DMA-BUF NV12 texture import helper (V4L2, VA-API, and FFmpeg VA-API DMA-BUF imports).
    #[cfg(target_os = "linux")]
    pub(super) fn ensure_imported_nv12(
        &mut self,
        renderer: *mut SDL_Renderer,
        width: i32,
        height: i32,
        space: SDL_Colorspace,
        white_level: f32,
    ) -> bool {
        if !self.imported && !self.texture.is_null() {
            self.destroy();
        }
        if self.can_reuse(
            SDL_PIXELFORMAT_NV12,
            (width, height),
            space,
            white_level,
            None,
            std::ptr::null_mut(),
        ) {
            return self.ensure(
                renderer,
                SDL_PIXELFORMAT_NV12,
                width,
                height,
                space,
                white_level,
            );
        }
        // The hint is read when SDL makes the texture: only textures for imports get it.
        let hint = c"SDL_RENDER_OPENGL_NV12_RG_SHADER";
        crate::sdl::set_hint(hint.as_ptr(), c"1");
        let made = self.ensure(
            renderer,
            SDL_PIXELFORMAT_NV12,
            width,
            height,
            space,
            white_level,
        );
        // SAFETY: a hint name.
        unsafe { SDL_ResetHint(hint.as_ptr()) };
        made
    }

    /// `ensure` for a texture with an HDR headroom of its own (an HLG picture's), which SDL tone
    /// maps down to an output with less. A PQ picture without a peak gets one on an output without
    /// HDR (`unnamed_headroom`).
    #[allow(clippy::too_many_arguments)]
    pub(super) fn ensure_with(
        &mut self,
        renderer: *mut SDL_Renderer,
        format: SDL_PixelFormat,
        width: i32,
        height: i32,
        space: SDL_Colorspace,
        white_level: f32,
        texture_headroom: Option<f32>,
        pixel_buffer: *mut c_void,
    ) -> bool {
        // The picture's own peak comes first, then the peak the stream names (None here), then
        // the one taken where it names none.
        // Linux and macOS (unix): a PQ picture's own peak.
        #[cfg(unix)]
        let texture_headroom =
            texture_headroom.or_else(|| self.followed_headroom(renderer, white_level));
        let metadata = self.hdr_metadata.filter(|_| self.hdr_mode == Some(true));
        let texture_headroom = texture_headroom.or_else(|| {
            self.hdr_frame
                .then(|| {
                    unnamed_headroom(crate::sdl::hdr_available(renderer), white_level, metadata)
                })
                .flatten()
        });
        if self.can_reuse(
            format,
            (width, height),
            space,
            white_level,
            texture_headroom,
            pixel_buffer,
        ) {
            if self.texture_headroom != texture_headroom
                && let Some(headroom) = texture_headroom
            {
                // SAFETY: `self.texture` is live on the calling thread; update its headroom
                // property in place for `SdlLook::of` (and the patched SDL's own draw) without
                // tearing down the target.
                unsafe {
                    SDL_SetFloatProperty(
                        SDL_GetTextureProperties(self.texture),
                        SDL_PROP_TEXTURE_HDR_HEADROOM_FLOAT,
                        headroom,
                    );
                }
                self.texture_headroom = Some(headroom);
            }
            self.white_level = white_level;
            return true;
        }
        self.destroy();
        // SAFETY: SDL property and texture calls on a live renderer.
        unsafe {
            let props = SDL_CreateProperties();
            SDL_SetNumberProperty(
                props,
                SDL_PROP_TEXTURE_CREATE_FORMAT_NUMBER,
                i64::from(format.0),
            );
            SDL_SetNumberProperty(
                props,
                SDL_PROP_TEXTURE_CREATE_ACCESS_NUMBER,
                i64::from(if format == SDL_PIXELFORMAT_RGBA64_FLOAT {
                    SDL_TEXTUREACCESS_TARGET.0
                } else {
                    SDL_TEXTUREACCESS_STATIC.0
                }),
            );
            SDL_SetNumberProperty(
                props,
                SDL_PROP_TEXTURE_CREATE_WIDTH_NUMBER,
                i64::from(width),
            );
            SDL_SetNumberProperty(
                props,
                SDL_PROP_TEXTURE_CREATE_HEIGHT_NUMBER,
                i64::from(height),
            );
            SDL_SetNumberProperty(
                props,
                SDL_PROP_TEXTURE_CREATE_COLORSPACE_NUMBER,
                i64::from(space.0),
            );
            // SRGB_LINEAR is the float target of the PyroWave and packed paths, never a PQ picture.
            let hdr = hdr_properties(
                self.hdr_frame && space != SDL_COLORSPACE_SRGB_LINEAR,
                white_level,
                metadata,
            );
            if let Some(white_point) = hdr.white_point {
                SDL_SetFloatProperty(
                    props,
                    SDL_PROP_TEXTURE_CREATE_SDR_WHITE_POINT_FLOAT,
                    white_point,
                );
            }
            if let Some(headroom) = texture_headroom.or(hdr.headroom) {
                SDL_SetFloatProperty(props, SDL_PROP_TEXTURE_CREATE_HDR_HEADROOM_FLOAT, headroom);
            }
            if !pixel_buffer.is_null() {
                SDL_SetPointerProperty(
                    props,
                    SDL_PROP_TEXTURE_CREATE_METAL_PIXELBUFFER_POINTER,
                    pixel_buffer,
                );
            }
            self.texture = SDL_CreateTextureWithProperties(renderer, props);
            SDL_DestroyProperties(props);
            if self.texture.is_null() {
                let error = crate::sdl::error();
                let detail = format!(
                    "SDL could not create the {} video texture ({width}x{height}, colorspace {:#x}, SDR white point {:?}, HDR headroom {:?}, renderer {}): {error}",
                    pixel_format_name(format),
                    space.0,
                    hdr.white_point,
                    texture_headroom.or(hdr.headroom),
                    crate::sdl::renderer_name(renderer),
                );
                self.fail(detail, error);
                return false;
            }
            SDL_SetTextureScaleMode(self.texture, SDL_SCALEMODE_LINEAR);
            self.d3d11 = SDL_GetPointerProperty(
                SDL_GetTextureProperties(self.texture),
                SDL_PROP_TEXTURE_D3D11_TEXTURE_POINTER,
                std::ptr::null_mut(),
            );
        }
        self.format = format;
        self.width = width;
        self.height = height;
        self.colorspace = space;
        self.white_level = white_level;
        self.texture_headroom = texture_headroom;
        true
    }

    /// Pools Metal `SDL_Texture` wrappers per VideoToolbox `IOSurfaceID` (up to 16 entries).
    #[cfg(any(target_os = "macos", target_os = "ios", target_os = "tvos"))]
    #[allow(clippy::too_many_arguments)]
    pub(super) unsafe fn ensure_videotoolbox(
        &mut self,
        renderer: *mut SDL_Renderer,
        format: SDL_PixelFormat,
        width: i32,
        height: i32,
        space: SDL_Colorspace,
        white_level: f32,
        pixel_buffer: *mut c_void,
        dynamic_peak_nits: Option<f32>,
    ) -> bool {
        // SAFETY: Caller passes a live `CVPixelBufferRef` on a live Metal renderer.
        let Some(surface_id) = (unsafe { macos_cache::surface_id(pixel_buffer) }) else {
            return self.ensure_with(
                renderer,
                format,
                width,
                height,
                space,
                white_level,
                None,
                pixel_buffer,
            );
        };
        let metadata = self.hdr_metadata.filter(|_| self.hdr_mode == Some(true));
        let hdr = hdr_properties(
            self.hdr_frame && space != SDL_COLORSPACE_SRGB_LINEAR,
            white_level,
            metadata,
        );
        // A picture's own peak wins, set on the texture below and not part of the key. An SDL
        // whose draws do not follow it keeps the static metadata's; there a direct-VT picture's
        // peak stands in only when the stream carries none, and the caller quantizes it so this
        // key (and the texture) does not churn per frame.
        // The cache key already includes `format`, so a 4:4:4 surface never reuses a
        // 4:2:0 texture cached under the same IOSurface.
        let followed = self.followed_headroom(renderer, white_level);
        let headroom = followed.or_else(|| {
            videotoolbox_headroom(
                self.hdr_frame,
                crate::sdl::hdr_available(renderer),
                white_level,
                metadata,
                dynamic_peak_nits,
            )
        });
        let key = macos_cache::CacheKey {
            renderer: renderer as usize,
            decoder_generation: super::super::pipeline::decoder_generation(),
            format: format.0 as u32,
            width,
            height,
            space: space.0,
            white_level_bits: white_level.to_bits(),
            white_point_bits: hdr.white_point.map(f32::to_bits),
            headroom_bits: headroom.filter(|_| followed.is_none()).map(f32::to_bits),
            follows: followed.is_some(),
        };
        let cache_valid = self
            .importer
            .as_mut()
            .and_then(crate::dmabuf::Importer::macos_slot_mut::<macos_cache::TextureCache>)
            .is_some_and(|cache| cache.matches(key, self.texture));
        if cache_valid
            && let Some(texture) = self
                .importer
                .as_mut()
                .and_then(crate::dmabuf::Importer::macos_slot_mut::<macos_cache::TextureCache>)
                .and_then(|cache| cache.activate(surface_id))
        {
            if let Some(headroom) = followed {
                // SAFETY: a live texture of this cache, on the presenting thread.
                unsafe {
                    SDL_SetFloatProperty(
                        SDL_GetTextureProperties(texture),
                        SDL_PROP_TEXTURE_HDR_HEADROOM_FLOAT,
                        headroom,
                    );
                }
            }
            self.texture = texture;
            return true;
        }
        if !cache_valid {
            self.destroy();
        }
        // SAFETY: SDL property and texture calls on a live Metal renderer.
        let texture = unsafe {
            let props = SDL_CreateProperties();
            SDL_SetNumberProperty(
                props,
                SDL_PROP_TEXTURE_CREATE_FORMAT_NUMBER,
                i64::from(format.0),
            );
            SDL_SetNumberProperty(
                props,
                SDL_PROP_TEXTURE_CREATE_ACCESS_NUMBER,
                i64::from(SDL_TEXTUREACCESS_STATIC.0),
            );
            SDL_SetNumberProperty(
                props,
                SDL_PROP_TEXTURE_CREATE_WIDTH_NUMBER,
                i64::from(width),
            );
            SDL_SetNumberProperty(
                props,
                SDL_PROP_TEXTURE_CREATE_HEIGHT_NUMBER,
                i64::from(height),
            );
            SDL_SetNumberProperty(
                props,
                SDL_PROP_TEXTURE_CREATE_COLORSPACE_NUMBER,
                i64::from(space.0),
            );
            if let Some(white_point) = hdr.white_point {
                SDL_SetFloatProperty(
                    props,
                    SDL_PROP_TEXTURE_CREATE_SDR_WHITE_POINT_FLOAT,
                    white_point,
                );
            }
            if let Some(headroom) = headroom {
                SDL_SetFloatProperty(props, SDL_PROP_TEXTURE_CREATE_HDR_HEADROOM_FLOAT, headroom);
            }
            SDL_SetPointerProperty(
                props,
                SDL_PROP_TEXTURE_CREATE_METAL_PIXELBUFFER_POINTER,
                pixel_buffer,
            );
            let texture = SDL_CreateTextureWithProperties(renderer, props);
            SDL_DestroyProperties(props);
            if texture.is_null() {
                let error = crate::sdl::error();
                let detail = format!(
                    "SDL could not wrap the {} VideoToolbox texture ({width}x{height}, colorspace {:#x}, renderer {}): {error}",
                    pixel_format_name(format),
                    space.0,
                    crate::sdl::renderer_name(renderer),
                );
                self.fail(detail, error);
                return false;
            }
            SDL_SetTextureScaleMode(texture, SDL_SCALEMODE_LINEAR);
            texture
        };
        if let Some(cache) = self
            .importer
            .as_mut()
            .and_then(crate::dmabuf::Importer::macos_slot_mut::<macos_cache::TextureCache>)
        {
            // SAFETY: `texture` was created on `renderer` matching `key`.
            unsafe { cache.insert(surface_id, texture) };
        } else {
            self.importer = Some(crate::dmabuf::Importer::macos_slot(
                macos_cache::TextureCache::new(key, surface_id, texture),
            ));
        }
        self.texture = texture;
        self.format = format;
        self.width = width;
        self.height = height;
        self.colorspace = space;
        self.white_level = white_level;
        self.texture_headroom = None;
        true
    }

    /// Puts a decoded picture into the texture. A decoded H.264,
    /// HEVC or AV1 picture is shown without its alignment padding (`Decoded::visible`): the texture keeps
    /// the whole picture and what draws it samples only the stream's part, so nothing is copied.
    pub fn upload(&mut self, renderer: *mut SDL_Renderer, decoded: &Decoded) -> bool {
        let (is_plain, visible, setup) = (plain(decoded), decoded.visible, decoded.setup);
        // Linux and macOS (unix): the peaks SDL's tone map follows.
        #[cfg(unix)]
        {
            self.followed.peaks = picture_peaks(&decoded.picture);
        }
        self.run_upload(visible, is_plain, |this| match &decoded.picture {
            #[cfg(any(windows, target_os = "linux", target_os = "macos"))]
            media::Picture::GpuPlanes { lease, fence_value } => {
                !lease.is_taken() && this.upload_planes(renderer, setup, lease, *fence_value)
            }
            #[cfg(not(any(windows, target_os = "linux", target_os = "macos")))]
            media::Picture::GpuPlanes { .. } => false,
            #[cfg(any(target_os = "macos", target_os = "ios", target_os = "tvos"))]
            media::Picture::VtPixelBuffer { buffer, meta } => {
                this.upload_vt(renderer, buffer.clone_ref(), *meta)
            }
            media::Picture::VkVideo { lease, meta } => this.upload_vk(renderer, lease, *meta),
            #[cfg(windows)]
            media::Picture::D3d12Video { lease, meta } => this.upload_d3d12(renderer, lease, *meta),
            #[cfg(target_os = "linux")]
            #[cfg(target_os = "linux")]
            media::Picture::VaapiVideo { lease, meta } => {
                // Retain a second lease in `held_vaapi` (mirroring the V4L2 branch
                // above) so dropping the borrowed `Decoded` picture cannot return
                // the surface to the pool under the texture just bound from it;
                // the surface re-enters the pool only once both leases drop.
                let retained = lease.clone_ref();
                let shown = this.upload_vaapi(renderer, lease, *meta);
                if shown {
                    this.held_vaapi = Some(retained);
                }
                shown
            }
            #[cfg(target_os = "linux")]
            media::Picture::V4l2Video { lease, meta } => match lease.clone_ref() {
                // Retain a dup lease in `held_v4l2` (mirroring `upload_v4l2_take`) so
                // dropping the borrowed `Decoded` picture cannot requeue the capture
                // buffer under the texture just bound from it; the buffer requeues only
                // once BOTH leases drop (see `lease_count_after_drop`).
                Some(retained) => {
                    let shown = this.upload_v4l2(renderer, lease, *meta);
                    if shown {
                        this.held_v4l2 = Some(retained);
                    }
                    shown
                }
                None => {
                    let detail = "retaining a native V4L2 picture failed (dup of an \
                         exported DMA-BUF fd); falling back to FFmpeg"
                        .to_owned();
                    this.fail(detail.clone(), detail);
                    false
                }
            },
            media::Picture::Frame(frame) => {
                let shown = this.upload_frame(renderer, setup, FrameSource::Ref(frame));
                this.release_native(shown)
            }
            media::Picture::Taken => false,
        })
    }

    /// Like `upload`, but moves hardware frames directly into `self.held` without `av_frame_clone`.
    pub fn upload_take(&mut self, renderer: *mut SDL_Renderer, decoded: &mut Decoded) -> bool {
        let (is_plain, visible, setup) = (plain(decoded), decoded.visible, decoded.setup);
        // Linux and macOS (unix): the peaks SDL's tone map follows.
        #[cfg(unix)]
        {
            self.followed.peaks = picture_peaks(&decoded.picture);
        }
        self.run_upload(visible, is_plain, |this| match &decoded.picture {
            #[cfg(any(windows, target_os = "linux", target_os = "macos"))]
            media::Picture::GpuPlanes { lease, fence_value } => {
                !lease.is_taken() && this.upload_planes(renderer, setup, lease, *fence_value)
            }
            #[cfg(not(any(windows, target_os = "linux", target_os = "macos")))]
            media::Picture::GpuPlanes { .. } => false,
            #[cfg(any(target_os = "macos", target_os = "ios", target_os = "tvos"))]
            media::Picture::VtPixelBuffer { .. } => decoded
                .picture
                .take_vt()
                .is_some_and(|(buffer, meta)| this.upload_vt(renderer, buffer, meta)),
            media::Picture::VkVideo { lease, meta } => this.upload_vk(renderer, lease, *meta),
            #[cfg(windows)]
            media::Picture::D3d12Video { lease, meta } => this.upload_d3d12(renderer, lease, *meta),
            #[cfg(target_os = "linux")]
            media::Picture::VaapiVideo { .. } => decoded
                .picture
                .take_vaapi()
                .is_some_and(|(lease, meta)| this.upload_vaapi_take(renderer, lease, meta)),
            #[cfg(target_os = "linux")]
            media::Picture::V4l2Video { .. } => decoded
                .picture
                .take_v4l2()
                .is_some_and(|(lease, meta)| this.upload_v4l2_take(renderer, lease, meta)),
            media::Picture::Frame(_) => {
                let source = FrameSource::Owned(&mut decoded.picture);
                let shown = this.upload_frame(renderer, setup, source);
                this.release_native(shown)
            }
            media::Picture::Taken => false,
        })
    }

    fn run_upload(
        &mut self,
        visible: Option<(i32, i32)>,
        is_plain: bool,
        upload: impl FnOnce(&mut Self) -> bool,
    ) -> bool {
        // Planes copied for the last picture are not this one's, unless this one fails without
        // invalidating them: then the last picture stays on screen from its planes while the pass
        // and texture that hold them survive.
        #[cfg(windows)]
        if self.d3d12_cache.is_session_dead() {
            self.d3d12_cache.clear();
        }
        #[cfg(any(
            target_os = "linux",
            target_os = "macos",
            target_os = "ios",
            target_os = "tvos"
        ))]
        let last_planes = {
            self.planes_invalidated = false;
            // A new picture is drawn from its own planes, and the last one if this one fails.
            #[cfg(target_os = "linux")]
            self.show_own_planes();
            self.planes_pending.take()
        };
        let uploaded = upload(self);
        #[cfg(any(
            target_os = "linux",
            target_os = "macos",
            target_os = "ios",
            target_os = "tvos"
        ))]
        {
            let held = !self.planes_invalidated && self.planes.is_some() && !self.texture.is_null();
            self.planes_pending = planes_after_upload(
                uploaded,
                self.planes_pending,
                last_planes,
                held,
                self.pyrowave_format,
            );
        }
        self.visible = visible_after_upload(
            self.visible,
            visible,
            uploaded,
            is_plain,
            (self.width, self.height),
            !self.texture.is_null(),
        );
        uploaded
    }

    #[cfg(any(target_os = "macos", target_os = "ios", target_os = "tvos"))]
    fn upload_vt(
        &mut self,
        renderer: *mut SDL_Renderer,
        buffer: super::super::macos_vt::native::RetainedPixelBuffer,
        meta: super::super::macos_vt::VtFrameMeta,
    ) -> bool {
        if std::mem::take(&mut self.pyrowave_stages_open) {
            self.pyrowave_stages.reset();
        }
        let info = meta.to_frame_info();
        let ptr = buffer.as_ptr();
        if ptr.is_null() {
            let reason = "direct VideoToolbox produced a null CVPixelBuffer";
            self.fail(reason.to_owned(), reason.to_owned());
            return false;
        }
        let hdr = picture_hdr(self.hdr_mode, self.hdr_stream, info.color_trc);
        self.hdr_frame = hdr_pq_frame(hdr, &info);
        self.hlg_frame = hdr && info.color_trc == TRC_HLG;
        self.dolby_vision_frame = meta.dolby_vision.is_some();
        self.centred_chroma = info.centred_chroma;
        // The picture's dynamic HDR peaks, as the FFmpeg D3D11 branch reads them from side
        // data beside its hdr_pq_frame: Dolby Vision first (a profile-5 IPT picture's DV
        // peak is dropped, its pictures drawing as HDR10), then HDR10+. Quantized to
        // 100-nit steps: the peak feeds the texture cache key, which must not churn as
        // per-frame metadata breathes.
        let dynamic_peak = match meta.dolby_vision {
            Some(dv) if !dv.ipt => dv.peak.or(meta.hdr10_plus_peak),
            _ => meta.hdr10_plus_peak,
        }
        .map(|peak| (peak / 100.0).round() * 100.0);
        let white_level = if hdr {
            // SAFETY: The live renderer belongs to the presenting thread.
            unsafe { hdr_white_level(renderer) }
        } else {
            1.0
        };
        let space = colorspace_for(&info, hdr);
        let gpu_renderer = crate::sdl::renderer_is(renderer, "gpu");
        let metal_renderer = crate::sdl::renderer_is(renderer, "metal");
        // A native 4:4:4 biplanar buffer has no SDL texture format to wrap it with.
        // On the `"metal"` renderer the Metal biplanar presenter converts it (SDR
        // only) into an IOSurface that the wrap below textures, and an HDR 4:4:4
        // picture is refused visibly here (the sticky FFmpeg fallback), never drawn
        // through the SDR conversion. On the `"gpu"` renderer — the one a 4:4:4
        // stream is given, whose FFmpeg/software fallback presents through the plane
        // shader — the locked planes take that same shader path (`upload_vt444_gpu`).
        match super::super::macos_vt::vt_present_route(
            meta.pixel_format,
            info.color_trc,
            hdr,
            gpu_renderer,
        ) {
            super::super::macos_vt::VtPresentRoute::RefuseHdr444 => {
                let reason = "direct VideoToolbox 4:4:4 HDR pictures cannot be presented by the Metal biplanar presenter yet; FFmpeg decodes this stream";
                self.fail(reason.to_owned(), reason.to_owned());
                return false;
            }
            super::super::macos_vt::VtPresentRoute::GpuPlanes444 => {
                return self.upload_vt444_gpu(renderer, buffer, meta, &info, white_level);
            }
            super::super::macos_vt::VtPresentRoute::MetalBiplanar444 => {
                if !metal_renderer {
                    let reason = "direct VideoToolbox 4:4:4 requires the Metal SDL renderer (or the GPU renderer)";
                    self.fail(reason.to_owned(), reason.to_owned());
                    return false;
                }
                let parameters = super::super::macos_vt::vt444_kernel_parameters(&meta);
                // SAFETY: The live Metal renderer belongs to the presenting thread; its
                // layer and (patched SDL) shared command queue are read here, on it.
                let (layer, shared_queue) = unsafe {
                    let queue = {
                        let props = SDL_GetRendererProperties(renderer);
                        if props.0 != 0 {
                            SDL_GetPointerProperty(
                                props,
                                // The property `stream::metalfx` reads, exposed by the
                                // vendored SDL3 Metal patch (macos-deps.sh).
                                c"SDL.renderer.metal.command_queue".as_ptr(),
                                std::ptr::null_mut(),
                            )
                        } else {
                            std::ptr::null_mut()
                        }
                    };
                    (SDL_GetRenderMetalLayer(renderer), queue)
                };
                // SAFETY: `ptr` is a live retained native 4:4:4 `CVPixelBufferRef` of a
                // live Metal renderer, converted on the presenting thread.
                let converted = unsafe {
                    super::super::macos_vt::native::draw_vt444(
                        layer,
                        shared_queue,
                        ptr,
                        &parameters,
                        super::super::macos_vt::vt444_is_bt2020(meta.color_space),
                    )
                };
                let Some(converted) = converted else {
                    let reason = "direct VideoToolbox 4:4:4 Metal presenter could not convert the picture; falling back to FFmpeg";
                    self.fail(reason.to_owned(), reason.to_owned());
                    return false;
                };
                // SAFETY: `converted` is the presenter's live IOSurface ring slot.
                if unsafe {
                    self.ensure_videotoolbox(
                        renderer,
                        SDL_PIXELFORMAT_BGRA32,
                        info.width,
                        info.height,
                        SDL_COLORSPACE_SRGB,
                        white_level,
                        converted,
                        None,
                    )
                } {
                    self.held = None;
                    self.held_vt = Some((buffer, meta));
                    return true;
                }
                return false;
            }
            super::super::macos_vt::VtPresentRoute::SdlWrap => {
                if !metal_renderer {
                    let reason = "direct VideoToolbox requires the Metal SDL renderer";
                    self.fail(reason.to_owned(), reason.to_owned());
                    return false;
                }
            }
        }
        // The buffer's own stored format decides; only a legacy meta without one falls
        // back to inferring NV12/P010 from the bit depth. (Known 4:4:4 fourccs never
        // reach this: the route above took them.)
        let format = match super::super::macos_vt::VtPixelFormat::from_fourcc(meta.pixel_format) {
            Some(super::super::macos_vt::VtPixelFormat::Nv12Video)
            | Some(super::super::macos_vt::VtPixelFormat::Nv12Full) => SDL_PIXELFORMAT_NV12,
            Some(super::super::macos_vt::VtPixelFormat::P010Video)
            | Some(super::super::macos_vt::VtPixelFormat::P010Full) => SDL_PIXELFORMAT_P010,
            Some(super::super::macos_vt::VtPixelFormat::Yuv444_8Video) => {
                SDL_PixelFormat(SDL_DEFINE_PIXELFOURCC(b'4', b'4', b'4', b'v') as std::ffi::c_int)
            }
            Some(super::super::macos_vt::VtPixelFormat::Yuv444_8Full) => {
                SDL_PixelFormat(SDL_DEFINE_PIXELFOURCC(b'4', b'4', b'4', b'f') as std::ffi::c_int)
            }
            Some(super::super::macos_vt::VtPixelFormat::Yuv444_10Video) => {
                SDL_PixelFormat(SDL_DEFINE_PIXELFOURCC(b'x', b'4', b'4', b'4') as std::ffi::c_int)
            }
            Some(super::super::macos_vt::VtPixelFormat::Yuv444_10Full) => {
                SDL_PixelFormat(SDL_DEFINE_PIXELFOURCC(b'x', b'f', b'4', b'4') as std::ffi::c_int)
            }
            None if info.ten_bit == 0 => SDL_PIXELFORMAT_NV12,
            None => SDL_PIXELFORMAT_P010,
        };
        // Keep the previous `held_vt` alive until `ensure_videotoolbox` succeeds (or calls
        // `self.destroy()`, which destroys `self.texture` before releasing `self.held_vt`).
        // SAFETY: `ptr` is a live retained `CVPixelBufferRef` on a live Metal renderer.
        if unsafe {
            self.ensure_videotoolbox(
                renderer,
                format,
                info.width,
                info.height,
                space,
                white_level,
                ptr,
                dynamic_peak,
            )
        } {
            self.held = None;
            self.held_vt = Some((buffer, meta));
            self.moved_buffer.look = Some(super::moved_buffer::Look {
                format,
                width: info.width,
                height: info.height,
                space,
                white_level,
                dynamic_peak,
            });
            return true;
        }
        false
    }

    /// Shows a native 4:4:4 biplanar VideoToolbox picture on the `"gpu"` renderer
    /// through the plane shader, as a software-decoded 4:4:4 picture is shown
    /// (`upload_planar`): the picture's locked planes are copied into the semi-planar
    /// pass's textures during the draw (the lock is held only across that copy) and
    /// converted with the shader's colour handling (range, matrix, 10-bit high-bit
    /// samples, HDR10, HLG — flag 256, as for Vulkan video's copied planes, whose
    /// samples sit in the high bits exactly as the 10-bit CVPixelBuffer planes' do).
    /// This is the renderer a 4:4:4 stream is given, and the one its FFmpeg/software
    /// fallback presents on, so no renderer switch is needed (or safe) to use it.
    /// Any failure fails visibly here, which the decoder takes as `present_refused`
    /// and falls back from stickily.
    #[cfg(any(target_os = "macos", target_os = "ios", target_os = "tvos"))]
    fn upload_vt444_gpu(
        &mut self,
        renderer: *mut SDL_Renderer,
        buffer: super::super::macos_vt::native::RetainedPixelBuffer,
        meta: super::super::macos_vt::VtFrameMeta,
        info: &media::FrameInfo,
        white_level: f32,
    ) -> bool {
        if info.width <= 0 || info.height <= 0 {
            let reason = format!(
                "direct VideoToolbox 4:4:4 picture has no size ({}x{})",
                info.width, info.height
            );
            self.fail(reason.clone(), reason);
            return false;
        }
        let layout = media::PlanarLayout {
            width: info.width as u32,
            height: info.height as u32,
            chroma444: true,
            ten_bit: meta.ten_bit != 0,
        };
        // The semi-planar pass reads the picture as NV12/P010-shaped (two planes,
        // interleaved chroma): only the kind tag changes, the buffers are VT444's.
        let mut plane_info = *info;
        plane_info.kind = if layout.ten_bit {
            media::FRAME_P010
        } else {
            media::FRAME_NV12
        };
        let Some(parameters) = self.planar_target(renderer, &plane_info, layout, white_level, true)
        else {
            return false;
        };
        if planes_mode_mismatch(self.planes_mode, PlanesMode::SemiPlanar) {
            self.planes = None;
            #[cfg(target_os = "linux")]
            {
                self.vulkan = None;
            }
            self.planes_mode = None;
            self.planes_invalidated = true;
        }
        if self.planes.is_none() {
            // SAFETY: The live renderer belongs to the presenting thread.
            match unsafe { super::super::planes_gpu::PlanesPass::for_semi_planar(renderer, layout) }
            {
                Ok(pass) => {
                    self.planes = Some(pass);
                    self.planes_mode = Some(PlanesMode::SemiPlanar);
                    self.pyrowave_format = Some(parameters);
                }
                Err(error) => {
                    self.fail(
                        format!("the plane shader pass cannot be made: {error}"),
                        format!("the plane shader pass cannot be made: {error}"),
                    );
                    return false;
                }
            }
        }
        let texture = self.planes_target();
        // Prefer zero-copy GPU-to-GPU blit via CVMetalTextureCache on SDL's shared Metal command
        // queue (no CPU IOSurface lock, no staging buffer memcpy). Falls back to CPU plane lock
        // only when SDL GPU does not expose its Metal queue/cycle hooks.
        // SAFETY: `renderer`, `texture`, and `buffer` are live on the presenting thread.
        let gpu_blitted = unsafe {
            self.planes.as_mut().unwrap().draw_vt444_metal(
                renderer,
                texture,
                buffer.as_ptr(),
                &parameters,
            )
        };
        let drawn = match gpu_blitted {
            Ok(true) => Ok(()),
            Err(error) => Err(error),
            Ok(false) => {
                // SAFETY: `buffer` is a live retained native 4:4:4 `CVPixelBufferRef` on the
                // presenting thread; its planes are read only while the guard locks them.
                let Some(locked) = (unsafe {
                    super::super::macos_vt::native::lock_vt444_planes(buffer.as_ptr())
                }) else {
                    let reason = "direct VideoToolbox 4:4:4 picture cannot be locked for the plane shader; falling back to FFmpeg";
                    self.fail(reason.to_owned(), reason.to_owned());
                    return false;
                };
                plane_info.data[0] = locked.plane0.cast();
                plane_info.data[1] = locked.plane1.cast();
                plane_info.linesize[0] = locked.row_bytes[0];
                plane_info.linesize[1] = locked.row_bytes[1];
                // SAFETY: The pass was made on this renderer for pictures shaped like `layout`,
                // and `plane_info` describes the locked planes covering it; `draw_frame` copies
                // their rows into its transfer buffer synchronously, before the guard drops.
                let res = unsafe {
                    self.planes
                        .as_mut()
                        .unwrap()
                        .draw_frame(renderer, texture, &plane_info, &parameters)
                };
                drop(locked);
                res
            }
        };
        match drawn {
            Ok(()) => {
                self.planes_drawn(texture, parameters);
                self.held = None;
                // Either `draw_vt444_metal` retained `CVPixelBufferRef` on its GPU command buffer
                // until the blit completes or `draw_frame` copied the planes synchronously; do not
                // retain `held_vt` or `can_reuse` tears down and recreates the RGBA64F texture and
                // `PlanesPass` on every single frame.
                let _ = (buffer, meta);
                self.held_vt = None;
                true
            }
            Err(error) => {
                self.fail(
                    format!(
                        "drawing a {}x{} direct VideoToolbox 4:4:4 picture failed: {error}",
                        layout.width, layout.height
                    ),
                    error,
                );
                false
            }
        }
    }

    /// Shows a native Vulkan Video picture: on Linux the presenter samples the session's
    /// leased output image in place on the renderer's Vulkan device (the session decodes
    /// on that same device, `Session::open_on_device`) and the plane shader draws it,
    /// like a Vulkan-video picture (`upload_vulkan`). A picture whose device, shape or
    /// sampling the presenter cannot take fails loudly here, which the decoder takes as
    /// `present_refused` and falls back from stickily — copying pixels out would silently
    /// substitute a readback for the zero-copy path. The rung also refuses at setup
    /// (`vk_direct::presenter_wired`) on platforms without this presenter path, so no
    /// GPU decode runs where nothing could show its pictures.
    fn upload_vk(
        &mut self,
        renderer: *mut SDL_Renderer,
        lease: &std::sync::Arc<crate::native_decode::vk_decode::OutputLease>,
        meta: media::VkMeta,
    ) -> bool {
        #[cfg(target_os = "linux")]
        {
            self.upload_vk_linux(renderer, lease, meta)
        }
        #[cfg(not(target_os = "linux"))]
        {
            let _ = (renderer, lease);
            let detail = format!(
                "native vulkan video present not wired on this platform: the {}x{} picture ({}-bit, session generation {}) cannot be sampled by this presenter; falling back to FFmpeg",
                meta.width,
                meta.height,
                if meta.ten_bit { 10 } else { 8 },
                lease.generation(),
            );
            self.fail(detail.clone(), detail);
            false
        }
    }

    /// The Linux native Vulkan picture: sampled in place by the presenter's planes
    /// (`Planes::sample_vk_image`, which refuses a picture on another device or of
    /// another shape) and drawn by the plane pass over the RGBA64F texture, with the
    /// colour constants the picture's metadata gives (8/10-bit 4:2:0 or 4:4:4 — the
    /// ten-bit flag bit 4 and chroma444 bit 5 as for FFmpeg Vulkan-video pictures; the
    /// vulkan flag 256 as for Vulkan-video pictures). An HLG picture (transfer
    /// 18 — `native_picture_route`'s `HlgPlanes`) takes the same sampled draw
    /// with the plane shader's HLG flag and display in place of level/white.
    #[cfg(target_os = "linux")]
    fn upload_vk_linux(
        &mut self,
        renderer: *mut SDL_Renderer,
        lease: &std::sync::Arc<crate::native_decode::vk_decode::OutputLease>,
        meta: media::VkMeta,
    ) -> bool {
        let route = native_picture_route(NativePictureKind::Vk, meta.color_trc);
        let hdr = picture_hdr(self.hdr_mode, self.hdr_stream, meta.color_trc);
        // An HDR picture needs no HDR output (`planar_target`'s rule): SDL's
        // tone map brings it into SDR, an HLG one from the display below.
        // SAFETY: The live renderer belongs to the presenting thread.
        let white_level = if hdr {
            unsafe { hdr_white_level(renderer) }
        } else {
            1.0
        };
        let matrix = match meta.color_space {
            5 | 6 => 0,
            9 | 10 => 2,
            _ => 1,
        };
        // The display an HLG picture is drawn for, as `planar_target` computes
        // it for plane-shader pictures: the output's own peak when it has HDR,
        // else HLG's 1000-nit reference display. None for every other picture.
        let hlg_display = (route.is_hlg() && hdr).then(|| {
            let headroom = if crate::sdl::hdr_available(renderer) {
                // SAFETY: The live renderer belongs to the presenting thread.
                unsafe {
                    SDL_GetFloatProperty(
                        SDL_GetRendererProperties(renderer),
                        SDL_PROP_RENDERER_HDR_HEADROOM_FLOAT,
                        1.0,
                    )
                }
            } else {
                1.0
            };
            crate::stream::hlg::hlg_display(headroom, 80.0 * white_level)
        });
        let chroma444 = vk_format_is_444(meta.format);
        let flags = vk_linux_flags(
            meta.color_range == 2,
            hdr,
            matrix,
            meta.ten_bit,
            chroma444,
            hlg_display.is_some(),
            meta.centred_chroma,
        );
        let Some(parameters) = vk_linux_parameters(
            (meta.width, meta.height),
            (meta.coded_width, meta.coded_height),
            flags,
            white_level,
            hlg_display,
        ) else {
            let detail = format!(
                "invalid native Vulkan picture size {}x{} in a {}x{} image",
                meta.width, meta.height, meta.coded_width, meta.coded_height
            );
            self.fail(detail.clone(), detail);
            return false;
        };
        let [_, _, coded_width, coded_height, ..] = parameters;
        self.hdr_frame = hdr && !route.is_hlg();
        self.hlg_frame = hlg_display.is_some();
        self.dolby_vision_frame = meta.dolby_vision.is_some();
        self.centred_chroma = meta.centred_chroma;
        if self
            .pyrowave_format
            .is_some_and(|previous| planar_format_changed(previous, parameters))
        {
            self.destroy();
        }
        if !self.ensure_with(
            renderer,
            SDL_PIXELFORMAT_RGBA64_FLOAT,
            meta.coded_width,
            meta.coded_height,
            SDL_COLORSPACE_SRGB_LINEAR,
            white_level,
            // An HLG picture's own peak over its white, which SDL tone maps
            // down to an output with less (`planar_target`'s rule again).
            hlg_display.map(|display| display.peak / display.white),
            std::ptr::null_mut(),
        ) {
            return false;
        }
        if planes_mode_mismatch(self.planes_mode, PlanesMode::VulkanSampled) {
            self.planes = None;
            self.planes_mode = None;
            self.vulkan = None;
            self.planes_invalidated = true;
        }
        if self.vulkan.is_none() {
            let device =
                crate::sdl::renderer_pointer(renderer, SDL_PROP_RENDERER_GPU_DEVICE_POINTER);
            // SAFETY: The renderer's live GPU device, which outlives the texture.
            match unsafe {
                crate::vulkan_video::Planes::sampled_only(
                    device.cast(),
                    coded_width,
                    coded_height,
                    meta.ten_bit,
                    chroma444,
                )
            } {
                Ok(planes) => self.vulkan = Some(planes),
                Err(error) => {
                    self.fail(
                        format!("the planes of a native Vulkan picture cannot be made: {error}"),
                        error,
                    );
                    return false;
                }
            }
        }
        if self.planes.is_none() {
            // SAFETY: The live renderer of the presenting thread; native Vulkan sampling binds
            // each decoded picture's wrapped textures directly via `draw_sampled_textures`.
            match unsafe { super::super::planes_gpu::PlanesPass::for_vulkan_sampled(renderer) } {
                Ok(pass) => {
                    self.planes = Some(pass);
                    self.planes_mode = Some(PlanesMode::VulkanSampled);
                    self.pyrowave_format = Some(parameters);
                }
                Err(error) => {
                    self.vulkan = None;
                    self.fail(
                        format!("the plane shader pass cannot be made: {error}"),
                        format!("the plane shader pass cannot be made: {error}"),
                    );
                    return false;
                }
            }
        } else if self.planes.is_some() {
            self.pyrowave_format = Some(parameters);
        }
        let texture = self.planes_target();
        let (Some(planes), Some(pass)) = (self.vulkan.as_mut(), self.planes.as_mut()) else {
            return false;
        };
        let had_sampled = pass.is_sampling();
        // SAFETY: The lease is a live picture of a session on this renderer's device
        // (the rung opens it there); `sample_vk_image` itself refuses any picture whose
        // device or shape is not this planes'.
        let sampled = unsafe { planes.sample_vk_image(renderer, lease, coded_width, coded_height) };
        let sampled_hit = sampled.is_ok();
        // A new decode session's picture evicted the dead session's wrapped textures inside
        // `sample_vk_image` (which waited for the GPU idle before returning, so clearing the
        // pass's states here, before the draw of the new textures, is safe — the cached
        // states are keyed by the destroyed textures' pointers, which SDL may have recycled).
        // The flag is taken on every path out of `sample_vk_image`, success or error, so it
        // is never left set after this draw; mirror the VA-API route in `planes.rs`.
        let evicted = planes.take_wrapped_evicted();
        let (clear_states, invalidate) =
            crate::vulkan_video::sampled_pass_actions(evicted, had_sampled, sampled_hit);
        if clear_states {
            // SAFETY: Eviction inside `sample_vk_image` already waited for the GPU to go
            // idle (or failed visibly); the states were made on this renderer.
            unsafe { pass.clear_sampled_states() };
        }
        let drawn = sampled.and_then(|textures| unsafe {
            pass.draw_sampled_textures(renderer, texture, textures, &parameters)
        });
        match drawn {
            Ok(()) => {
                self.planes_drawn(texture, parameters);
                true
            }
            Err(error) => {
                if invalidate {
                    self.planes_invalidated = true;
                    pass.use_copy();
                }
                self.fail(
                    format!("drawing a native Vulkan picture failed: {error}"),
                    error,
                );
                false
            }
        }
    }

    /// Shows a native D3D12VA picture: opens (or reuses cached) shared handles on the
    /// presenter device (the same adapter the session decoded on) and GPU-waits the decode
    /// fence before copying slice 0 into the video texture — matching the shared D3D11VA copy
    /// downstream, without a blocking CPU fence wait or per-frame NT handle churn. A packed
    /// 4:4:4 lease (AYUV/Y410) instead takes the existing 4:4:4 surface draw into the RGBA64F
    /// texture (`upload_d3d12_444`). Any failure — liveness watchdog stall, device removal,
    /// refused shared open, or shape mismatch — fails visibly here.
    // `pub(crate)` (not `pub(super)`, which stops at `present`): the pipeline rung
    // tests pin this entry by name through `VideoTexture` so deleting it fails to
    // compile there. The `upload` module itself stays private to `present`.
    #[cfg(windows)]
    pub(crate) fn upload_d3d12(
        &mut self,
        renderer: *mut SDL_Renderer,
        lease: &crate::native_decode::d3d12_decode::OutputLease,
        meta: media::D3d12Meta,
    ) -> bool {
        self.d3d11_picture = false;
        self.held = None;
        self.converted_current = false;
        if !d3d12_texture_shape_ok(
            meta.coded_width,
            meta.coded_height,
            meta.width,
            meta.height,
            meta.ten_bit,
            lease.format().0 as u32,
            lease.width(),
            lease.height(),
        ) {
            let detail = format!(
                "native D3D12VA picture's lease does not match its metadata ({}x{} display, {}x{} coded, {}-bit, {}; lease {}x{} format {}): refusing to present it",
                meta.width,
                meta.height,
                meta.coded_width,
                meta.coded_height,
                if meta.ten_bit { 10 } else { 8 },
                meta.format_name,
                lease.width(),
                lease.height(),
                lease.format().0,
            );
            self.fail(detail.clone(), detail);
            return false;
        }
        // A packed 4:4:4 lease (AYUV/Y410) is a `FRAME_D3D11_444` picture: the
        // surface draw below, exactly as an FFmpeg D3D11VA 4:4:4 picture is shown.
        let is444 = d3d12_format_is_444(lease.format().0 as u32);
        let info = media::FrameInfo {
            width: meta.coded_width,
            height: meta.coded_height,
            kind: if is444 {
                media::FRAME_D3D11_444
            } else {
                media::FRAME_D3D11
            },
            ten_bit: i32::from(meta.ten_bit),
            pts: meta.pts,
            data: [std::ptr::null_mut(); 3],
            linesize: [0; 3],
            color_space: meta.color_space,
            color_range: meta.color_range,
            color_trc: meta.color_trc,
            centred_chroma: meta.centred_chroma,
        };
        let hdr = picture_hdr(self.hdr_mode, self.hdr_stream, info.color_trc);
        // SAFETY: The live renderer belongs to the presenting thread.
        let white_level = if hdr {
            unsafe { hdr_white_level(renderer) }
        } else {
            1.0
        };
        let space = colorspace_for(&info, hdr);
        // HLG takes the copied route: the copy below is the ordinary one, and
        // `hlg_frame` makes the copied-D3D11VA downstream draw it as HLG
        // (`picture_transfer` -> direct pass, or SDL's RGB conversion).
        let route = native_picture_route(NativePictureKind::D3d12, info.color_trc);
        self.hdr_frame = hdr_pq_frame(hdr, &info);
        self.hlg_frame = hdr && route.is_hlg();
        self.dolby_vision_frame = meta.dolby_vision.is_some();
        self.centred_chroma = info.centred_chroma;
        self.hdr10_plus = meta.hdr10_plus_peak;
        self.dolby_vision = match meta.dolby_vision.map(|raw| {
            media::DolbyVision::of(
                raw.vdr_rpu_profile,
                u8::from(raw.bl_video_full_range_flag),
                raw.l1_max_pq,
                raw.source_max_pq,
            )
        }) {
            Some(rpu) if rpu.ipt => {
                if !self.dolby_vision_ipt_said {
                    eprintln!(
                        "nightjar: the stream's Dolby Vision is profile 5 (IPT), which has no HDR10 base layer; its pictures are drawn as HDR10"
                    );
                    self.dolby_vision_ipt_said = true;
                }
                None
            }
            rpu => rpu.and_then(|rpu| rpu.peak),
        };
        // Packed 4:4:4 has no SDL texture format: the RGBA64F target and the
        // surface444 draw are the existing 4:4:4 entry's (mirrored in
        // `upload_d3d12_444` below), never an NV12/P010 texture ensure.
        if is444 {
            return self.upload_d3d12_444(renderer, lease, &meta, &info, white_level);
        }
        // The video texture takes the lease's own format (checked as a matched pair
        // above): NV12 for 8-bit, P010 for 10-bit — never a conversion.
        let sdl_format = if meta.ten_bit {
            SDL_PIXELFORMAT_P010
        } else {
            SDL_PIXELFORMAT_NV12
        };
        if !self.ensure(
            renderer,
            sdl_format,
            meta.coded_width,
            meta.coded_height,
            space,
            white_level,
        ) {
            return false;
        }
        self.d3d11_picture = true;
        self.copied = false;
        if self.d3d11.is_null() {
            self.fail(
                format!(
                    "the {} video texture has no Direct3D 11 texture to copy the native D3D12VA decoder's pictures into (renderer {})",
                    pixel_format_name(sdl_format),
                    crate::sdl::renderer_name(renderer),
                ),
                "the video texture is not a Direct3D 11 texture".into(),
            );
            return false;
        }
        match copy_d3d12_lease(renderer, lease, &meta, self.d3d11, &mut self.d3d12_cache) {
            Ok(()) => {
                self.copied = true;
                true
            }
            Err(detail) => {
                self.fail(detail.clone(), detail);
                false
            }
        }
    }

    /// Shows a packed 4:4:4 (AYUV/Y410) native D3D12VA picture through the existing
    /// 4:4:4 surface draw — the entry an FFmpeg D3D11VA 4:4:4 picture takes
    /// (`upload_d3d11_444` in `planes`: `planar_target` makes the RGBA64F texture and
    /// its constants, the plane pass copies the picture's slice into its own texture
    /// and the `surface444` entry converts it there). No SDL texture format exists
    /// for AYUV/Y410, so no NV12/P010 texture is ensured on this branch. The copied
    /// (non-direct) arm is taken: the lease is opened and drawn here under its own
    /// fence handshake (`draw_d3d12_lease_444`), so nothing is held for a later
    /// direct draw and `d3d11_picture` stays false (the RGBA64F texture is what SDL
    /// draws, as for an FFmpeg 4:4:4 picture). Any failure fails visibly here, which
    /// the decoder takes as `present_refused` and falls back from stickily.
    #[cfg(windows)]
    fn upload_d3d12_444(
        &mut self,
        renderer: *mut SDL_Renderer,
        lease: &crate::native_decode::d3d12_decode::OutputLease,
        meta: &media::D3d12Meta,
        info: &media::FrameInfo,
        white_level: f32,
    ) -> bool {
        self.copied = false;
        let Some(layout) = media::PlanarLayout::of_d3d11(info) else {
            self.fail(
                format!(
                    "a {}x{} 4:4:4 D3D12VA picture has no size",
                    info.width, info.height
                ),
                "the 4:4:4 picture cannot be drawn".into(),
            );
            return false;
        };
        let Some(parameters) = self.planar_target(renderer, info, layout, white_level, false)
        else {
            return false;
        };
        if self.planes.is_none() {
            if self.d3d11.is_null() {
                self.fail(
                    format!(
                        "the RGBA64F video texture has no Direct3D 11 texture (renderer {})",
                        crate::sdl::renderer_name(renderer)
                    ),
                    "it needs the Direct3D 11 renderer".into(),
                );
                return false;
            }
            // SAFETY: `d3d11` is the live texture of the renderer's device.
            match unsafe { super::super::d3d11::PlanesPass::new(self.d3d11) } {
                Ok(pass) => {
                    self.planes = Some(pass);
                    self.pyrowave_format = Some(parameters);
                }
                Err(error) => {
                    self.fail(
                        format!("the plane shader pass cannot be made: {error}"),
                        format!("the plane shader pass cannot be made: {error}"),
                    );
                    return false;
                }
            }
        }
        self.finish_direct();
        self.say_planes_path(false, "4:4:4");
        let pass = self.planes.as_mut().expect("made above");
        let cache = &mut self.d3d12_cache;
        match draw_d3d12_lease_444(renderer, lease, meta, pass, &parameters, cache) {
            Ok(()) => {
                self.copied = true;
                true
            }
            Err(detail) => {
                self.fail(detail.clone(), detail);
                false
            }
        }
    }

    /// Shows a native V4L2 picture: imports the lease's exported DMA-BUFs into the
    /// NV12 texture through the same EGL importer a VA-API picture's use
    /// (`import_descriptor` on the lease's descriptor — the adaptation point, since
    /// `Importer::import` is keyed on a VA-API `Export`). No sync is waited on: a
    /// VA-API picture syncs its surface (`vaSyncSurface` in `dmabuf::export`) because
    /// its decode finishes asynchronously on the GPU, while a V4L2 capture buffer is
    /// only dequeued after the driver signalled it finished (the session's poll +
    /// `DQBUF`) — that completion is the sync, and the EXPBUF fds carry whatever
    /// reservation the exporting driver attached. Any failure — a 10-bit (P010)
    /// picture the NV12-only importer refuses, a lease/metadata shape mismatch, an
    /// import error — fails visibly here, which the decoder takes as
    /// `present_refused` and falls back from stickily; pixels are never mapped
    /// through the CPU as a substitute.
    // `pub(crate)` (not `pub(super)`, which stops at `present`): the pipeline rung
    // tests pin this entry by name through `VideoTexture` so deleting it fails to
    // compile there. The `upload` module itself stays private to `present`.
    #[cfg(target_os = "linux")]
    pub(crate) fn upload_v4l2(
        &mut self,
        renderer: *mut SDL_Renderer,
        lease: &crate::native_decode::V4l2OutputLease,
        meta: media::V4l2Meta,
    ) -> bool {
        macro_rules! fail {
            ($detail:expr) => {{
                let detail = $detail;
                self.fail(detail.clone(), detail);
                return false;
            }};
        }
        if meta.ten_bit || lease.capture_fourcc() == crate::native_decode::v4l2_decode::PIX_FMT_P010
        {
            fail!(format!(
                "a 10-bit native V4L2 picture ({}x{}) cannot be imported: the DMA-BUF importer takes NV12 (R8/GR88) layers only; falling back to FFmpeg",
                meta.coded_width, meta.coded_height
            ));
        }
        let (lease_w, lease_h) = lease.coded_size();
        if (lease_w, lease_h)
            != (
                meta.coded_width.max(0) as u32,
                meta.coded_height.max(0) as u32,
            )
            || meta.coded_width <= 0
            || meta.coded_height <= 0
        {
            fail!(format!(
                "native V4L2 picture's lease does not match its metadata ({}x{} coded, {}x{} display, lease {lease_w}x{lease_h}): refusing to present it",
                meta.coded_width, meta.coded_height, meta.width, meta.height
            ));
        }
        let Some(descriptor) = lease.descriptor() else {
            fail!(format!(
                "native V4L2 picture ({lease_w}x{lease_h}) has no importable DMA-BUF descriptor ({} capture plane(s)); falling back to FFmpeg",
                lease.planes().len()
            ));
        };
        let info = media::FrameInfo {
            width: meta.coded_width,
            height: meta.coded_height,
            kind: media::FRAME_DMABUF,
            ten_bit: 0,
            pts: meta.pts,
            data: [std::ptr::null_mut(); 3],
            linesize: [0; 3],
            color_space: meta.color_space,
            color_range: meta.color_range,
            color_trc: meta.color_trc,
            centred_chroma: meta.centred_chroma,
        };
        let hdr = picture_hdr(self.hdr_mode, self.hdr_stream, info.color_trc);
        // HLG takes the imported route below with `hlg_frame` set — the route
        // an FFmpeg VA-API HLG picture takes on this (OpenGL) renderer. The
        // plane-shader HLG entry (`upload_hlg`, from memory-mapped planes) is
        // gpu-renderer-only, and the DMA-BUF importer this rung uses imports
        // only into OpenGL, the only renderer the rung opens on. SDR, PQ and
        // unspecified transfers are untouched.
        let route = native_picture_route(NativePictureKind::V4l2, info.color_trc);
        // SAFETY: The live renderer belongs to the presenting thread.
        let white_level = if hdr {
            unsafe { hdr_white_level(renderer) }
        } else {
            1.0
        };
        let space = colorspace_for(&info, hdr);
        self.hdr_frame = hdr_pq_frame(hdr, &info);
        self.hlg_frame = hdr && route.is_hlg();
        self.dolby_vision_frame = meta.dolby_vision.is_some();
        self.centred_chroma = info.centred_chroma;
        // The dynamic HDR peaks ride in `meta`; `picture_peaks` took them before the upload.
        let made = self.ensure_imported_nv12(
            renderer,
            meta.coded_width,
            meta.coded_height,
            space,
            white_level,
        );
        if !made {
            let detail = self
                .failure
                .take()
                .unwrap_or_else(|| "SDL made no NV12 texture".into());
            self.fail(detail.clone(), detail);
            return false;
        }
        self.imported = true;
        if self.importer.is_none() {
            match crate::dmabuf::Importer::new() {
                Ok(importer) => self.importer = Some(importer),
                Err(error) => {
                    fail!(format!(
                        "importing a native V4L2 picture failed (no DMA-BUF importer: {error}); falling back to FFmpeg"
                    ));
                }
            }
        }
        let importer = self.importer.as_mut().expect("made above");
        // SAFETY: on the renderer's thread, with its live texture; the descriptor's
        // fds are the lease's dup'd EXPBUF fds, open for the call.
        let result = unsafe {
            importer.import_descriptor(
                renderer,
                self.texture,
                &descriptor,
                meta.coded_width as u32,
                meta.coded_height as u32,
            )
        };
        match result {
            Ok(()) => true,
            Err(error) => {
                fail!(format!(
                    "importing a native V4L2 picture as DMA-BUF failed ({error}); falling back to FFmpeg"
                ));
            }
        }
    }

    /// `upload_v4l2` for the taken picture: on success the texture keeps the lease
    /// (`held_v4l2`, replacing the previous picture's only once this one is bound),
    /// so the capture buffer cannot be requeued under the picture being sampled.
    #[cfg(target_os = "linux")]
    fn upload_v4l2_take(
        &mut self,
        renderer: *mut SDL_Renderer,
        lease: crate::native_decode::V4l2OutputLease,
        meta: media::V4l2Meta,
    ) -> bool {
        let shown = self.upload_v4l2(renderer, &lease, meta);
        if shown {
            self.held_v4l2 = Some(lease);
        }
        shown
    }

    /// Shows a native VA-API picture, whose surface is imported once and kept like an FFmpeg
    /// picture's (`import`). The rung admits 8-bit NV12 only, so a 10-bit meta here is a shape
    /// mismatch and fails visibly like every other refusal on this path; pixels are never mapped
    /// through the CPU as a substitute.
    #[cfg(target_os = "linux")]
    fn upload_vaapi(
        &mut self,
        renderer: *mut SDL_Renderer,
        lease: &crate::native_decode::VaapiOutputLease,
        meta: media::V4l2Meta,
    ) -> bool {
        macro_rules! fail {
            ($detail:expr) => {{
                let detail = $detail;
                self.fail(detail.clone(), detail);
                return false;
            }};
        }
        if meta.ten_bit {
            fail!(format!(
                "a 10-bit native VA-API picture ({}x{}) cannot be imported: the DMA-BUF importer takes NV12 (R8/GR88) layers only; falling back to FFmpeg",
                meta.coded_width, meta.coded_height
            ));
        }
        let (lease_w, lease_h) = lease.coded_size();
        if (lease_w, lease_h)
            != (
                meta.coded_width.max(0) as u32,
                meta.coded_height.max(0) as u32,
            )
            || meta.coded_width <= 0
            || meta.coded_height <= 0
        {
            fail!(format!(
                "native VA-API picture's lease does not match its metadata ({}x{} coded, {}x{} display, lease {lease_w}x{lease_h}): refusing to present it",
                meta.coded_width, meta.coded_height, meta.width, meta.height
            ));
        }
        let info = media::FrameInfo {
            width: meta.coded_width,
            height: meta.coded_height,
            kind: media::FRAME_DMABUF,
            ten_bit: 0,
            pts: meta.pts,
            data: [std::ptr::null_mut(); 3],
            linesize: [0; 3],
            color_space: meta.color_space,
            color_range: meta.color_range,
            color_trc: meta.color_trc,
            centred_chroma: meta.centred_chroma,
        };
        let hdr = picture_hdr(self.hdr_mode, self.hdr_stream, info.color_trc);
        let route = native_picture_route(NativePictureKind::Vaapi, info.color_trc);
        // SAFETY: The live renderer belongs to the presenting thread.
        let white_level = if hdr {
            unsafe { hdr_white_level(renderer) }
        } else {
            1.0
        };
        let space = colorspace_for(&info, hdr);
        self.hdr_frame = hdr_pq_frame(hdr, &info);
        self.hlg_frame = hdr && route.is_hlg();
        self.dolby_vision_frame = meta.dolby_vision.is_some();
        self.centred_chroma = info.centred_chroma;
        if let Err(error) = self.import(renderer, lease.export(), &info, space, white_level) {
            fail!(format!(
                "importing a native VA-API picture as DMA-BUF failed ({error}); falling back to FFmpeg"
            ));
        }
        true
    }

    /// `upload_vaapi` for the taken picture: on success the texture keeps the lease
    /// (`held_vaapi`, replacing the previous picture's only once this one is bound),
    /// so the surface cannot re-enter the pool under the picture being sampled.
    #[cfg(target_os = "linux")]
    fn upload_vaapi_take(
        &mut self,
        renderer: *mut SDL_Renderer,
        lease: Box<crate::native_decode::VaapiOutputLease>,
        meta: media::V4l2Meta,
    ) -> bool {
        let shown = self.upload_vaapi(renderer, &lease, meta);
        if shown {
            self.held_vaapi = Some(*lease);
        }
        shown
    }

    /// Lets go of the last picture of a native decoder once one of FFmpeg's, which took over, is
    /// `shown`: the lease keeps the old decoder's whole pool.
    fn release_native(&mut self, shown: bool) -> bool {
        #[cfg(target_os = "linux")]
        if shown {
            self.held_vaapi = None;
            self.held_v4l2 = None;
        }
        shown
    }

    fn upload_frame(
        &mut self,
        renderer: *mut SDL_Renderer,
        setup: nightjar_core::session::VideoSetup,
        mut source: FrameSource<'_>,
    ) -> bool {
        #[cfg(windows)]
        let pending_dovi = self.pending_dovi.take();
        #[cfg(not(windows))]
        let pending_has_dovi = self.pending_has_dovi.take();
        // Linux and macOS/iOS (unix): drop open PyroWave stage timing if conversion never ran.
        #[cfg(unix)]
        if std::mem::take(&mut self.pyrowave_stages_open) {
            self.pyrowave_stages.reset();
        }
        #[cfg(any(target_os = "macos", target_os = "ios", target_os = "tvos"))]
        if self.held_vt.is_some() {
            // Destroy `self.texture` before releasing the retained `CVPixelBuffer` backing its
            // IOSurface so early failures in `upload_frame` never leave a dangling Metal texture.
            self.destroy();
        }
        let mut info = source.frame().info();
        apply_setup_color_defaults(&mut info, &setup);
        // Only a D3D11VA picture (below) is drawn by `stream::direct`.
        #[cfg(windows)]
        {
            self.d3d11_picture = false;
            self.held = None;
            self.converted_current = false;
        }
        // SDL's HDR headroom and tone mapping are relative to the display's SDR white.
        let hdr = picture_hdr(self.hdr_mode, self.hdr_stream, info.color_trc);
        let white_level = if hdr {
            // SAFETY: The live renderer belongs to the presenting thread.
            unsafe { hdr_white_level(renderer) }
        } else {
            1.0
        };
        if info.kind == media::FRAME_WAVELET {
            let ten = setup.format & nightjar_core::sdp::VIDEO_FORMAT_MASK_10BIT != 0;
            let hdr = self.hdr_mode.unwrap_or(self.hdr_stream);
            self.hdr_frame = hdr;
            self.hlg_frame = false;
            self.dolby_vision_frame = false;
            let flags = u32::from(setup.color_range != 0)
                | (u32::from(hdr) << 1)
                | ((setup.color_space as u32) << 2)
                | (u32::from(ten) << 4)
                | (u32::from(setup.format & nightjar_core::sdp::VIDEO_FORMAT_MASK_YUV444 != 0)
                    << 5);
            let parameters = [
                setup.width as u32,
                setup.height as u32,
                info.width as u32,
                info.height as u32,
                0,
                0,
                flags,
                white_level.to_bits(),
            ];
            if self
                .pyrowave_format
                .is_some_and(|previous| previous != parameters)
            {
                self.destroy();
            }
            if !self.ensure(
                renderer,
                SDL_PIXELFORMAT_RGBA64_FLOAT,
                setup.width,
                setup.height,
                SDL_COLORSPACE_SRGB_LINEAR,
                white_level,
            ) {
                return false;
            }
            if self.pyrowave.is_none() {
                self.pyrowave = super::super::pyrowave_gpu::Reconstruction::new(
                    renderer,
                    self.texture,
                    parameters,
                );
                self.pyrowave_format = Some(parameters);
            }
            let drawn = self.pyrowave.as_ref().is_some_and(|gpu| {
                gpu.draw_timed(
                    renderer,
                    self.texture,
                    source.frame(),
                    &mut self.pyrowave_stages,
                )
            });
            if drawn {
                self.pyrowave_stages.commit();
            } else {
                self.pyrowave_stages.reset();
            }
            return drawn;
        }
        if setup.chroma_packing != 0 {
            let Some(layout) = rubylight_protocol::packed444::Geometry::new(
                setup.logical_width as u32,
                setup.logical_height as u32,
            ) else {
                return false;
            };
            if !rubylight_protocol::packed444::supported(setup.chroma_packing)
                || layout.coded_size() != (info.width as u32, info.height as u32)
                || (info.ten_bit != 0)
                    != (setup.format & nightjar_core::sdp::VIDEO_FORMAT_MASK_10BIT != 0)
            {
                self.destroy();
                return false;
            }
            let hdr = self.hdr_mode.unwrap_or(self.hdr_stream);
            let mut parameters = [
                layout.width,
                layout.height,
                layout.padded_width,
                layout.padded_height,
                info.ten_bit as u32,
                setup.color_range as u32,
                setup.color_space as u32,
                u32::from(hdr),
                white_level.to_bits(),
                u32::from(setup.chroma_packing),
                0,
                0,
            ];
            // The picture's own HDR10+ peak tone maps it in the unpacking shader, and SDL's draw no
            // more (`tone::plan`); without one the picture is static HDR10, as ever.
            let peak = source.frame().hdr10_plus_peak().filter(|_| hdr);
            if let Some(peak) = peak
                && self.packed_peak.is_none()
            {
                eprintln!(
                    "nightjar: packed 4:4:4 tone mapping follows the stream's HDR10+ metadata, peak {peak:.0} nits"
                );
            }
            self.packed_peak = peak;
            self.packed_own_tone |= peak.is_some();
            // SDL would map for another headroom than the screen's.
            #[cfg(windows)]
            {
                self.packed_own_tone |= !crate::sdl::sdl_has_the_headroom(renderer);
            }
            let (peak, texture_headroom) = super::super::packed444::tone::plan(
                self.packed_own_tone && hdr,
                peak,
                stream_peak(
                    crate::sdl::hdr_available(renderer),
                    white_level,
                    self.hdr_metadata.filter(|_| self.hdr_mode == Some(true)),
                ),
            );
            // SAFETY: The live renderer belongs to the presenting thread.
            let headroom = unsafe {
                SDL_GetFloatProperty(
                    SDL_GetRendererProperties(renderer),
                    SDL_PROP_RENDERER_HDR_HEADROOM_FLOAT,
                    1.0,
                )
            };
            super::super::packed444::tone::set(&mut parameters, peak, white_level, headroom);
            // A picture mapped into Vulkan (or Vulkan video's) is rebuilt from its planes; one in
            // memory from a buffer. A new decoder may change which, so the reconstruction goes too.
            #[cfg(target_os = "linux")]
            let coded = media::PlanarLayout::of_vulkan(&info);
            #[cfg(target_os = "linux")]
            let other_path = packed_path_changed(
                self.packed.is_some(),
                coded.is_some(),
                self.vulkan.is_some(),
            );
            #[cfg(not(target_os = "linux"))]
            let other_path = false;
            if other_path
                || self.packed_format.is_some_and(|previous| {
                    !super::super::packed444::tone::same_layout(&previous, &parameters)
                })
            {
                self.destroy();
            }
            self.hdr_frame = hdr && info.color_trc != TRC_HLG;
            self.hlg_frame = hdr && info.color_trc == TRC_HLG;
            #[cfg(windows)]
            let cached_packed_dv = pending_dovi
                .filter(|(ptr, pts, _)| {
                    *pts == info.pts && source.frame().raw_ptr().is_some_and(|p| p as usize == *ptr)
                })
                .map(|(_, _, dovi)| dovi.is_some());
            #[cfg(not(windows))]
            let cached_packed_dv = pending_has_dovi
                .filter(|(ptr, pts, _)| {
                    *pts == info.pts && source.frame().raw_ptr().is_some_and(|p| p as usize == *ptr)
                })
                .map(|(_, _, has)| has);
            self.dolby_vision_frame = hdr
                && cached_packed_dv.unwrap_or_else(|| Self::frame_has_dolby_vision(source.frame()));
            #[cfg(windows)]
            if self.direct_packed
                && (!hdr
                    || unsafe {
                        let properties = SDL_GetRendererProperties(renderer);
                        // Keep SDL's texture path when the stream's peak calls for tone mapping;
                        // with HDR10+ the shader has done it.
                        SDL_GetNumberProperty(
                            properties,
                            SDL_PROP_RENDERER_OUTPUT_COLORSPACE_NUMBER,
                            0,
                        ) == i64::from(SDL_COLORSPACE_SRGB_LINEAR.0)
                            && (texture_headroom.is_some()
                                || packed_peak_fits(
                                    crate::sdl::hdr_available(renderer),
                                    headroom,
                                    white_level,
                                    self.hdr_metadata,
                                ))
                    })
                && !crate::render_device::live_renderer_pointer(
                    renderer,
                    SDL_PROP_RENDERER_D3D11_DEVICE_POINTER,
                )
                .is_null()
            {
                if self.packed.is_none() || !self.texture.is_null() {
                    self.destroy();
                    self.packed = super::super::packed444::Reconstruction::new(
                        renderer,
                        std::ptr::null_mut(),
                        &parameters,
                    );
                }
                let success = self
                    .packed
                    .as_mut()
                    .is_some_and(|packed| packed.upload(source.frame()));
                if success {
                    self.width = setup.logical_width;
                    self.height = setup.logical_height;
                    self.packed_format = Some(parameters);
                } else {
                    self.destroy();
                }
                return success;
            }
            if !self.ensure_with(
                renderer,
                SDL_PIXELFORMAT_RGBA64_FLOAT,
                setup.logical_width,
                setup.logical_height,
                SDL_COLORSPACE_SRGB_LINEAR,
                white_level,
                texture_headroom,
                std::ptr::null_mut(),
            ) {
                return false;
            }
            #[cfg(target_os = "linux")]
            if let Some(coded) = coded {
                return self.draw_packed_planes(renderer, source.frame(), coded, &parameters);
            }
            if self.packed.is_none() {
                self.packed = super::super::packed444::Reconstruction::new(
                    renderer,
                    self.texture,
                    &parameters,
                );
                self.packed_format = Some(parameters);
            }
            let success = self.packed.as_mut().is_some_and(|packed| {
                packed.draw(renderer, self.texture, source.frame(), &parameters)
            });
            if !success {
                self.destroy();
            }
            return success;
        }
        self.hdr_frame = hdr_pq_frame(hdr, &info);
        self.hlg_frame = hdr && info.color_trc == TRC_HLG;
        // On Windows `FRAME_D3D11`, `frame.dolby_vision()` is resolved once below (reusing any
        // cached read from `incoming_hdr_and_transfer`) for both tone-mapping and LUT gating.
        #[cfg(windows)]
        let d3d11_reads_dovi = info.kind == media::FRAME_D3D11;
        #[cfg(not(windows))]
        let d3d11_reads_dovi = false;
        if !d3d11_reads_dovi {
            #[cfg(windows)]
            let cached_dv = pending_dovi
                .filter(|(ptr, pts, _)| {
                    *pts == info.pts && source.frame().raw_ptr().is_some_and(|p| p as usize == *ptr)
                })
                .map(|(_, _, dovi)| dovi.is_some());
            #[cfg(not(windows))]
            let cached_dv = pending_has_dovi
                .filter(|(ptr, pts, _)| {
                    *pts == info.pts && source.frame().raw_ptr().is_some_and(|p| p as usize == *ptr)
                })
                .map(|(_, _, has)| has);
            self.dolby_vision_frame =
                hdr && cached_dv.unwrap_or_else(|| Self::frame_has_dolby_vision(source.frame()));
        } else {
            self.dolby_vision_frame = false;
        }
        self.centred_chroma = source.frame().centred_chroma();
        if let Some(layout) = media::PlanarLayout::of(&info) {
            #[cfg(target_vendor = "apple")]
            if info.kind == media::FRAME_YUV420P10 && crate::sdl::renderer_is(renderer, "metal") {
                // After a hardware failure Metal has no SDL_GPU plane pass. Use its P010 upload.
                let mut pixels = std::mem::take(&mut self.software_p010);
                // SAFETY: the live software frame owns all three planes through the copy.
                let uploaded = unsafe { software_p010(&info, &mut pixels) }.is_some_and(|packed| {
                    self.upload_nv(renderer, &packed, colorspace_for(&info, hdr), white_level)
                });
                self.software_p010 = pixels;
                return uploaded;
            }
            return self.upload_planar(renderer, &info, layout, white_level);
        }
        #[cfg(target_os = "linux")]
        if let Some(layout) = media::PlanarLayout::of_vulkan(&info) {
            return self.upload_vulkan(renderer, source.frame(), &info, layout, white_level);
        }
        // Linux (VAAPI/NV12/P010) and macOS/iOS (VideoToolbox/NV12/P010) HLG plane-shader route.
        #[cfg(unix)]
        if hlg_through_planes(&info, crate::sdl::renderer_is(renderer, "gpu")) {
            return self.upload_hlg(renderer, source.frame(), &info, white_level);
        }
        let space = colorspace_for(&info, hdr);
        let (w, h) = (info.width, info.height);
        // SAFETY: plane pointers and pitches come from the live AVFrame.
        unsafe {
            match info.kind {
                // AYUV, Y410 or Y416: no SDL texture format, so the plane pass draws its copy.
                #[cfg(windows)]
                media::FRAME_D3D11_444 => {
                    self.upload_d3d11_444(renderer, &mut source, &info, white_level)
                }
                #[cfg(windows)]
                media::FRAME_D3D11 => {
                    let format = if info.ten_bit != 0 {
                        SDL_PIXELFORMAT_P010
                    } else {
                        SDL_PIXELFORMAT_NV12
                    };
                    if !self.ensure(renderer, format, w, h, space, white_level) {
                        return false;
                    }
                    self.d3d11_picture = true;
                    let frame = source.frame();
                    self.hdr10_plus = frame.hdr10_plus_peak();
                    let dovi = pending_dovi
                        .filter(|(ptr, pts, _)| {
                            *pts == info.pts && frame.raw_ptr().is_some_and(|p| p as usize == *ptr)
                        })
                        .map_or_else(|| frame.dolby_vision(), |(_, _, cached)| cached);
                    self.dolby_vision_frame = dovi.is_some();
                    self.dolby_vision = match dovi {
                        Some(rpu) if rpu.ipt => {
                            if !self.dolby_vision_ipt_said {
                                eprintln!(
                                    "nightjar: the stream's Dolby Vision is profile 5 (IPT), which has no HDR10 base layer; its pictures are drawn as HDR10"
                                );
                                self.dolby_vision_ipt_said = true;
                            }
                            None
                        }
                        rpu => rpu.and_then(|rpu| rpu.peak),
                    };
                    let readable = frame
                        .d3d11_surface()
                        .is_some_and(|surface| surface.readable);
                    self.held = None;
                    self.copied = false;
                    // The pass reads a readable decoder texture in place: no copy.
                    if !self.direct_failed && super::super::direct::enabled() && readable {
                        self.held = source.take_or_ref();
                        if self.held.is_some() {
                            return true;
                        }
                    }
                    if self.d3d11.is_null() {
                        self.fail(
                            format!(
                                "the {} video texture has no Direct3D 11 texture to copy the decoder's pictures into (renderer {})",
                                pixel_format_name(format),
                                crate::sdl::renderer_name(renderer),
                            ),
                            "the video texture is not a Direct3D 11 texture".into(),
                        );
                        return false;
                    }
                    let copied = source.frame().copy_to_d3d11(self.d3d11, w, h);
                    self.copied = copied;
                    if copied {
                        let _ = source.take_owned();
                    } else {
                        self.fail(
                            format!("copying a {w}x{h} decoder picture into the {} video texture failed", pixel_format_name(format)),
                            "the GPU copy failed".into(),
                        );
                    }
                    copied
                }
                #[cfg(any(target_os = "macos", target_os = "ios", target_os = "tvos"))]
                media::FRAME_VIDEOTOOLBOX => {
                    if crate::sdl::renderer_is(renderer, "metal") {
                        let format = if info.ten_bit == 0 {
                            SDL_PIXELFORMAT_NV12
                        } else {
                            SDL_PIXELFORMAT_P010
                        };
                        // FFmpeg keeps the CVPixelBufferRef in AVFrame.data[3]. Keep the
                        // frame (and thus its pool slot) alive for the displayed texture.
                        let buffer: *mut c_void = match source.frame().raw_ptr() {
                            Some(raw) => (*raw).data[3].cast(),
                            None => std::ptr::null_mut(),
                        };
                        if !buffer.is_null()
                            && self.ensure_videotoolbox(
                                renderer,
                                format,
                                w,
                                h,
                                space,
                                white_level,
                                buffer,
                                None,
                            )
                            && let Some(held) = source.take_or_ref()
                        {
                            self.held = Some(held);
                            self.last_setup = Some(setup);
                            self.moved_buffer.look = Some(super::moved_buffer::Look {
                                format,
                                width: w,
                                height: h,
                                space,
                                white_level,
                                dynamic_peak: None,
                            });
                            return true;
                        }
                    }
                    // An SDL renderer without IOSurface import can still display the frame.
                    source.frame().map_to_memory().is_some_and(|mapped| {
                        self.upload_nv(renderer, &mapped.info(), space, white_level)
                    })
                }
                media::FRAME_NV12 | media::FRAME_P010 => {
                    self.upload_nv(renderer, &info, space, white_level)
                }
                #[cfg(target_os = "linux")]
                media::FRAME_DMABUF => {
                    self.upload_dmabuf(renderer, &mut source, &info, space, white_level)
                }
                media::FRAME_YUV420P => {
                    self.ensure(renderer, SDL_PIXELFORMAT_IYUV, w, h, space, white_level)
                        && SDL_UpdateYUVTexture(
                            self.texture,
                            std::ptr::null(),
                            info.data[0],
                            info.linesize[0],
                            info.data[1],
                            info.linesize[1],
                            info.data[2],
                            info.linesize[2],
                        )
                }
                _ => false,
            }
        }
    }

    /// Uploads an NV12 or P010 picture from memory.
    fn upload_nv(
        &mut self,
        renderer: *mut SDL_Renderer,
        info: &FrameInfo,
        space: SDL_Colorspace,
        white_level: f32,
    ) -> bool {
        // Linux and macOS (unix) upload hardware pictures from memory here.
        #[cfg(unix)]
        if sdr_p010_through_planes(
            info,
            self.hdr_frame,
            crate::sdl::renderer_is(renderer, "gpu"),
        ) && let Some(layout) = media::PlanarLayout::of_semi_planar(info)
        {
            return self.upload_planar(renderer, info, layout, white_level);
        }
        // A texture made for imports reads its chroma as red-green, uploads are luminance-alpha.
        #[cfg(target_os = "linux")]
        if self.imported {
            self.destroy();
        }
        let format = if info.kind == media::FRAME_P010 {
            SDL_PIXELFORMAT_P010
        } else {
            SDL_PIXELFORMAT_NV12
        };
        self.ensure(renderer, format, info.width, info.height, space, white_level)
            // SAFETY: plane pointers and pitches come from the live AVFrame.
            && unsafe {
                SDL_UpdateNVTexture(self.texture, std::ptr::null(), info.data[0], info.linesize[0], info.data[1], info.linesize[1])
            }
    }

    /// Imports a VAAPI picture's DMA-BUFs into the NV12 texture. When that cannot be done it says
    /// why once and maps the picture to memory instead, and the decoder maps the stream's next
    /// ones itself.
    #[cfg(target_os = "linux")]
    fn upload_dmabuf(
        &mut self,
        renderer: *mut SDL_Renderer,
        source: &mut FrameSource<'_>,
        info: &FrameInfo,
        space: SDL_Colorspace,
        white_level: f32,
    ) -> bool {
        let Some(export) = source.frame().dmabuf() else {
            return false;
        };
        // A SAND picture is one tiled layer, never a pair of EGL texture layers.
        if !self.dmabuf_declined && export.prime_inodes.is_none() {
            let result = self.import(renderer, export, info, space, white_level);
            match result {
                Ok(()) => {
                    // The texture samples the decoder's surface: it stays out of the decoder's
                    // hands until the next picture replaces it.
                    self.held = source.take_or_ref();
                    return true;
                }
                Err(error) => {
                    eprintln!(
                        "nightjar: VAAPI pictures cannot be imported as DMA-BUFs ({error}); mapping them to memory instead"
                    );
                    self.dmabuf_declined = true;
                    self.destroy();
                }
            }
        }
        if let Some(export) = source.frame().dmabuf() {
            export.decline();
        }
        let Some(mapped) = source.frame().map_to_memory() else {
            self.fail(
                format!(
                    "reading a {}x{} DMA-BUF picture into memory failed",
                    info.width, info.height
                ),
                "the picture could not be read".into(),
            );
            return false;
        };
        source.frame().mapped_readback(media::Readback::Presenter, &mapped, "DMA-BUF texture import unavailable");
        let mapped_info = merge_mapped_color_info(mapped.info(), info);
        self.upload_nv(renderer, &mapped_info, space, white_level)
    }

    /// Draws an HLG NV12, P010, VAAPI, or VideoToolbox picture with the plane shader
    /// (`hlg_through_planes`). Hardware surfaces are mapped to memory for this picture alone so a
    /// PQ or SDR picture after it keeps zero-copy import.
    // Linux (VAAPI/NV12/P010) and macOS/iOS (VideoToolbox/NV12/P010) HLG plane-shader upload.
    #[cfg(unix)]
    fn upload_hlg(
        &mut self,
        renderer: *mut SDL_Renderer,
        frame: &media::Frame,
        info: &FrameInfo,
        white_level: f32,
    ) -> bool {
        let mapped = if matches!(info.kind, media::FRAME_DMABUF | media::FRAME_VIDEOTOOLBOX) {
            let Some(mapped) = frame.map_to_memory() else {
                let what = if info.kind == media::FRAME_VIDEOTOOLBOX {
                    "VideoToolbox"
                } else {
                    "VAAPI"
                };
                self.fail(
                    format!(
                        "mapping a {}x{} {what} picture to memory failed",
                        info.width, info.height
                    ),
                    "the picture could not be read".into(),
                );
                return false;
            };
            #[cfg(target_os = "linux")]
            frame.mapped_readback(media::Readback::Hlg, &mapped, "HLG shader requires CPU planes");
            Some(mapped)
        } else {
            None
        };
        let info = mapped
            .as_ref()
            .map_or(*info, |frame| merge_mapped_color_info(frame.info(), info));
        let Some(layout) = media::PlanarLayout::of_semi_planar(&info) else {
            self.fail(
                format!(
                    "a {}x{} HLG picture of frame kind {} has no planes to draw",
                    info.width, info.height, info.kind
                ),
                "the HLG picture cannot be drawn".into(),
            );
            return false;
        };
        self.upload_planar(renderer, &info, layout, white_level)
    }

    #[cfg(target_os = "linux")]
    pub(super) fn import(
        &mut self,
        renderer: *mut SDL_Renderer,
        export: &crate::dmabuf::Export,
        info: &FrameInfo,
        space: SDL_Colorspace,
        white_level: f32,
    ) -> Result<(), String> {
        let made = self.ensure_imported_nv12(renderer, info.width, info.height, space, white_level);
        if !made {
            return Err(self
                .failure
                .take()
                .unwrap_or_else(|| "SDL made no NV12 texture".into()));
        }
        self.imported = true;
        if self.importer.is_none() {
            self.importer = Some(crate::dmabuf::Importer::new()?);
        }
        let importer = self.importer.as_mut().expect("made above");
        // SAFETY: on the renderer's thread, with its live texture.
        unsafe {
            importer.import(
                renderer,
                self.texture,
                export,
                info.width as u32,
                info.height as u32,
            )
        }
    }

    /// The current picture's transfer: the one decision of the pass, AI enhancement and what
    /// SDL draws (`picture_transfer`).
    #[cfg(windows)]
    pub(super) fn transfer(&self) -> super::super::direct::Transfer {
        picture_transfer(
            self.format,
            self.hdr_mode,
            false, // hdr_frame already includes negotiation for an unspecified transfer.
            self.hdr_frame,
            self.hlg_frame,
        )
    }

    /// Readable held D3D11 decoder frame not yet copied into SDL's texture, so AI enhancement can
    /// read `SharedSlot::render_tex` directly without an intermediate `copy_held()` copy.
    #[cfg(windows)]
    pub fn enhance_held_frame(&self) -> Option<&media::Frame> {
        self.held.as_ref().filter(|frame| {
            !self.copied
                && frame
                    .d3d11_surface()
                    .is_some_and(|surface| surface.readable)
        })
    }

    /// Puts a held decoder picture into the video texture, for what reads it (AI enhancement,
    /// `sdl_texture`). Nothing to do when the picture was copied.
    #[cfg(windows)]
    pub fn copy_held(&mut self) {
        self.materialize_planes();
        let Some(frame) = &self.held else { return };
        if self.copied || self.d3d11.is_null() {
            return;
        }
        self.copied = frame.copy_to_d3d11(self.d3d11, self.width, self.height);
        if !self.copied {
            self.fail(
                format!(
                    "copying a {}x{} decoder picture into the {} video texture failed",
                    self.width,
                    self.height,
                    pixel_format_name(self.format)
                ),
                "the GPU copy failed".into(),
            );
        }
    }

    #[cfg(not(windows))]
    pub fn copy_held(&mut self) {}
}

/// A D3D12VA lease opened on the presenter device with both shared fences opened and
/// the immediate context ready: the setup phase `copy_d3d12_lease` (4:2:0) and
/// `draw_d3d12_lease_444` (packed 4:4:4) share, with nothing queued yet.
#[cfg(windows)]
struct OpenedD3d12Lease {
    context: windows::Win32::Graphics::Direct3D11::ID3D11DeviceContext,
    context4: windows::Win32::Graphics::Direct3D11::ID3D11DeviceContext4,
    opened: windows::Win32::Graphics::Direct3D11::ID3D11Texture2D,
    desc: windows::Win32::Graphics::Direct3D11::D3D11_TEXTURE2D_DESC,
    session_fence11: windows::Win32::Graphics::Direct3D11::ID3D11Fence,
    presenter_fence11: windows::Win32::Graphics::Direct3D11::ID3D11Fence,
}

#[cfg(windows)]
impl OpenedD3d12Lease {
    /// Finish either a 4:2:0 copy or a packed 4:4:4 draw. An unmarked
    /// transient means no read was queued, so record even a failed Signal.
    fn finish_read(
        &self,
        lease: &crate::native_decode::d3d12_decode::OutputLease,
    ) -> Result<(), String> {
        let value = lease.reserve_presenter_read().map_err(|e| e.to_string())?;
        // SAFETY: the live shared fence belongs to this presenter device.
        if let Err(e) = unsafe { self.context4.Signal(&self.presenter_fence11, value) } {
            lease.mark_presenter_signal_failed();
            return Err(format!(
                "signalling the native D3D12VA presenter fence: {e}"
            ));
        }
        // SAFETY: this live immediate context must submit the signal even
        // when there is no subsequent Present to flush it.
        unsafe { self.context.Flush() };
        Ok(())
    }
}

#[cfg(windows)]
const MAX_D3D12_CACHE_SLOTS: usize = crate::native_decode::d3d12_decode::MAX_TRANSIENT_OUTPUTS;

#[cfg(windows)]
const D3D12_FENCE_WATCHDOG_DEADLINE: std::time::Duration = std::time::Duration::from_secs(5);

#[cfg(windows)]
struct CachedD3d12Slot {
    resource_raw: usize,
    opened: windows::Win32::Graphics::Direct3D11::ID3D11Texture2D,
    desc: windows::Win32::Graphics::Direct3D11::D3D11_TEXTURE2D_DESC,
    presenter_fence11: windows::Win32::Graphics::Direct3D11::ID3D11Fence,
}

#[cfg(windows)]
#[derive(Default)]
pub(super) struct D3d12LeaseCache {
    device_raw: usize,
    session_id: u64,
    session_alive: std::sync::Weak<()>,
    context: Option<windows::Win32::Graphics::Direct3D11::ID3D11DeviceContext>,
    context4: Option<windows::Win32::Graphics::Direct3D11::ID3D11DeviceContext4>,
    session_fence11: Option<windows::Win32::Graphics::Direct3D11::ID3D11Fence>,
    watchdog: crate::stream::pyrowave_sdk::FenceWatchdog,
    slots: Vec<CachedD3d12Slot>,
}

#[cfg(windows)]
impl D3d12LeaseCache {
    pub(super) fn clear(&mut self) {
        self.device_raw = 0;
        self.session_id = 0;
        self.session_alive = std::sync::Weak::new();
        self.context = None;
        self.context4 = None;
        self.session_fence11 = None;
        self.watchdog.clear();
        self.slots.clear();
    }

    pub(super) fn is_session_dead(&self) -> bool {
        self.session_id != 0 && self.session_alive.strong_count() == 0
    }

    fn open(
        &mut self,
        raw_device: *mut c_void,
        lease: &crate::native_decode::d3d12_decode::OutputLease,
        meta: &media::D3d12Meta,
    ) -> Result<OpenedD3d12Lease, String> {
        use windows::Win32::Graphics::Direct3D11::*;
        use windows::core::Interface;

        let device_raw = raw_device as usize;
        // SAFETY: `raw_device` is the live renderer's device, read on the presenting thread.
        let device = unsafe { ID3D11Device::from_raw_borrowed(&raw_device) }.ok_or(
            "the renderer has no Direct3D 11 device to open the native D3D12VA picture on",
        )?;
        if self.device_raw != device_raw
            || self.session_id != lease.session_id()
            || self.context.is_none()
            || self.context4.is_none()
            || self.session_fence11.is_none()
        {
            self.clear();
            // SAFETY: `device` is the live presenter device on the presenting thread.
            let context = unsafe { device.GetImmediateContext() }
                .map_err(|e| format!("the presenter device's immediate context: {e}"))?;
            let device5 = device.cast::<ID3D11Device5>().map_err(|e| {
                format!(
                    "the presenter device has no ID3D11Device5 to open the native D3D12VA fences with: {e}"
                )
            })?;
            let context4 = context.cast::<ID3D11DeviceContext4>().map_err(|e| {
                format!(
                    "the presenter context has no ID3D11DeviceContext4 to order the native D3D12VA copy with: {e}"
                )
            })?;
            let session_fence_handle = OwnedSharedHandle(
                lease
                    .shared_fence_handle()
                    .map_err(|e| format!("exporting the native D3D12VA session fence: {e}"))?,
            );
            let mut session_fence11: Option<ID3D11Fence> = None;
            // SAFETY: `session_fence_handle` is the NT handle just exported from the shared fence.
            unsafe { device5.OpenSharedFence(session_fence_handle.0, &mut session_fence11) }
                .map_err(|e| {
                    format!("opening the native D3D12VA session fence on the presenter device: {e}")
                })?;
            let session_fence11 = session_fence11
                .ok_or("opening the native D3D12VA session fence returned no fence")?;
            self.device_raw = device_raw;
            self.session_id = lease.session_id();
            self.session_alive = lease.session_weak().clone();
            self.context = Some(context);
            self.context4 = Some(context4);
            self.session_fence11 = Some(session_fence11);
        }

        let session_fence11 = self.session_fence11.as_ref().expect("opened above").clone();
        if let Err(error) = self.watchdog.check_fence(
            &session_fence11,
            lease.fence_value(),
            D3D12_FENCE_WATCHDOG_DEADLINE,
            "the native D3D12VA decode",
        ) {
            self.clear();
            return Err(error);
        }

        let context = self.context.as_ref().expect("opened above").clone();
        let context4 = self.context4.as_ref().expect("opened above").clone();
        let resource_raw = lease.resource().as_raw() as usize;
        if let Some(pos) = self
            .slots
            .iter()
            .position(|slot| slot.resource_raw == resource_raw)
        {
            if pos + 1 < self.slots.len() {
                let slot = self.slots.remove(pos);
                self.slots.push(slot);
            }
            let slot = self.slots.last().expect("slot present");
            check_d3d12_opened_shape(meta, &slot.desc)?;
            return Ok(OpenedD3d12Lease {
                context,
                context4,
                opened: slot.opened.clone(),
                desc: slot.desc,
                session_fence11,
                presenter_fence11: slot.presenter_fence11.clone(),
            });
        }

        let device5 = device.cast::<ID3D11Device5>().map_err(|e| {
            format!(
                "the presenter device has no ID3D11Device5 to open the native D3D12VA fences with: {e}"
            )
        })?;
        let handle =
            OwnedSharedHandle(lease.shared_handle().map_err(|e| {
                format!("exporting the native D3D12VA picture's shared handle: {e}")
            })?);
        let opened: Result<ID3D11Texture2D, String> = match device.cast::<ID3D11Device1>() {
            Ok(device1) => {
                // SAFETY: `handle` is the NT handle just exported from the lease's resource.
                unsafe { device1.OpenSharedResource1(handle.0) }.map_err(|e| {
                    format!("opening the native D3D12VA picture on the presenter device: {e}")
                })
            }
            Err(_) => {
                let mut opened: Option<ID3D11Texture2D> = None;
                // SAFETY: `handle` as above; `opened` receives the texture or stays None.
                match unsafe { device.OpenSharedResource(handle.0, &mut opened) } {
                    Ok(()) => opened.ok_or_else(|| {
                        "opening the native D3D12VA picture returned no texture".to_owned()
                    }),
                    Err(e) => Err(format!(
                        "opening the native D3D12VA picture on the presenter device: {e}"
                    )),
                }
            }
        };
        let opened = opened?;
        let mut desc = D3D11_TEXTURE2D_DESC::default();
        // SAFETY: `opened` is a live texture on the presenter device.
        unsafe { opened.GetDesc(&mut desc) };
        check_d3d12_opened_shape(meta, &desc)?;
        let presenter_fence_handle = OwnedSharedHandle(
            lease
                .presenter_fence_shared_handle()
                .map_err(|e| format!("exporting the native D3D12VA presenter fence: {e}"))?,
        );
        let mut presenter_fence11: Option<ID3D11Fence> = None;
        // SAFETY: `presenter_fence_handle` is the NT handle just exported from the shared fence.
        unsafe { device5.OpenSharedFence(presenter_fence_handle.0, &mut presenter_fence11) }
            .map_err(|e| {
                format!("opening the native D3D12VA presenter fence on the presenter device: {e}")
            })?;
        let presenter_fence11 = presenter_fence11
            .ok_or("opening the native D3D12VA presenter fence returned no fence")?;
        if self.slots.len() >= MAX_D3D12_CACHE_SLOTS {
            self.slots.remove(0);
        }
        self.slots.push(CachedD3d12Slot {
            resource_raw,
            opened: opened.clone(),
            desc,
            presenter_fence11: presenter_fence11.clone(),
        });
        Ok(OpenedD3d12Lease {
            context,
            context4,
            opened,
            desc,
            session_fence11,
            presenter_fence11,
        })
    }
}

#[cfg(windows)]
fn check_d3d12_opened_shape(
    meta: &media::D3d12Meta,
    desc: &windows::Win32::Graphics::Direct3D11::D3D11_TEXTURE2D_DESC,
) -> Result<(), String> {
    if !d3d12_texture_shape_ok(
        meta.coded_width,
        meta.coded_height,
        meta.width,
        meta.height,
        meta.ten_bit,
        desc.Format.0 as u32,
        desc.Width,
        desc.Height,
    ) {
        return Err(format!(
            "the opened native D3D12VA picture is {}x{} format {}, not the {}x{} {} its metadata describes",
            desc.Width,
            desc.Height,
            desc.Format.0,
            meta.coded_width,
            meta.coded_height,
            meta.format_name,
        ));
    }
    Ok(())
}

/// Opens (or reuses cached) shared resource and fences for `lease` on the
/// presenter device (see [`OpenedD3d12Lease`]), performing non-blocking fence
/// liveness checks and shape validation with nothing queued yet.
#[cfg(windows)]
fn open_d3d12_lease(
    renderer: *mut SDL_Renderer,
    lease: &crate::native_decode::d3d12_decode::OutputLease,
    meta: &media::D3d12Meta,
    cache: &mut D3d12LeaseCache,
) -> Result<OpenedD3d12Lease, String> {
    let raw_device = crate::render_device::live_renderer_pointer(
        renderer,
        SDL_PROP_RENDERER_D3D11_DEVICE_POINTER,
    );
    if raw_device.is_null() {
        return Err(
            "the renderer has no Direct3D 11 device to open the native D3D12VA picture on".into(),
        );
    }
    cache.open(raw_device, lease, meta)
}

/// Reuses or opens `lease`'s shared resource as an `ID3D11Texture2D` on the presenter
/// device and copies slice 0 into the video texture at `target_raw`, ordered on the GPU
/// via `ID3D11DeviceContext4::Wait` (with non-blocking fence liveness checks, zero CPU wait).
///
/// Fence handshake with the decoder session: the shared session fence and per-transient
/// presenter fence are cached per `(device, session_id, resource)` (`open_d3d12_lease`).
/// The copy is queued behind `ID3D11DeviceContext4::Wait`, and `Context4::Signal` is
/// queued behind the copy and immediately flushed (non-blocking) so WDDM dispatches the
/// cross-device signal to D3D12 `copy_queue.Wait` even if `Present()` does not run next.
/// A failed signal prevents the decoder from reusing this transient.
#[cfg(windows)]
fn copy_d3d12_lease(
    renderer: *mut SDL_Renderer,
    lease: &crate::native_decode::d3d12_decode::OutputLease,
    meta: &media::D3d12Meta,
    target_raw: *mut c_void,
    cache: &mut D3d12LeaseCache,
) -> Result<(), String> {
    use windows::Win32::Graphics::Direct3D11::*;
    use windows::core::Interface;

    let opened_lease = open_d3d12_lease(renderer, lease, meta, cache)?;
    let desc = &opened_lease.desc;
    // SAFETY: `target_raw` is the live video texture's `ID3D11Texture2D` (`self.d3d11`).
    let Some(target) = (unsafe { ID3D11Texture2D::from_raw_borrowed(&target_raw) }) else {
        return Err("the video texture has no Direct3D 11 texture to copy into".into());
    };
    let region = D3D11_BOX {
        left: 0,
        top: 0,
        front: 0,
        right: (meta.coded_width as u32 & !1).min(desc.Width),
        bottom: (meta.coded_height as u32 & !1).min(desc.Height),
        back: 1,
    };
    // SAFETY: both fences are live on the presenter device for this call.
    if let Err(e) = unsafe {
        opened_lease
            .context4
            .Wait(&opened_lease.session_fence11, lease.fence_value())
    } {
        cache.clear();
        return Err(format!(
            "waiting the native D3D12VA decode fence on the presenter context: {e}"
        ));
    }
    // SAFETY: Both textures live on the presenter device, the source is its slice 0, and
    // the region fits both (shape-checked above).
    unsafe {
        opened_lease.context.CopySubresourceRegion(
            target,
            0,
            0,
            0,
            0,
            &opened_lease.opened,
            0,
            Some(&region),
        );
    }
    let signal = opened_lease.finish_read(lease);
    if signal.is_err() {
        cache.clear();
    }
    signal
}

/// Draws a packed 4:4:4 lease's slice 0 through `pass` (the 4:4:4 surface entry):
/// reuses or opens the cached shared texture and fences, queues the GPU-side
/// decode-fence `Wait`, draws with `PlanesPass::draw_opened_surface` (reusing cached
/// texture descriptions per persistent shared wrapper), then queues `Context4::Signal`
/// and flushes (non-blocking) so D3D12 observes the cross-device fence signal.
#[cfg(windows)]
fn draw_d3d12_lease_444(
    renderer: *mut SDL_Renderer,
    lease: &crate::native_decode::d3d12_decode::OutputLease,
    meta: &media::D3d12Meta,
    pass: &mut super::super::d3d11::PlanesPass,
    parameters: &[u32; 8],
    cache: &mut D3d12LeaseCache,
) -> Result<(), String> {
    let opened_lease = open_d3d12_lease(renderer, lease, meta, cache)?;
    // SAFETY: both fences are live on the presenter device for this call.
    if let Err(e) = unsafe {
        opened_lease
            .context4
            .Wait(&opened_lease.session_fence11, lease.fence_value())
    } {
        cache.clear();
        return Err(format!(
            "waiting the native D3D12VA decode fence on the presenter context: {e}"
        ));
    }
    let drawn = pass.draw_opened_surface(
        lease.session_id(),
        &opened_lease.opened,
        0,
        (
            meta.coded_width.max(0) as u32,
            meta.coded_height.max(0) as u32,
        ),
        parameters,
        &mut |submit: &mut dyn FnMut()| submit(),
    );
    let signalled = opened_lease.finish_read(lease);
    if drawn.is_err() || signalled.is_err() {
        cache.clear();
    }
    drawn.map_err(|e| format!("drawing the native D3D12VA 4:4:4 picture failed: {e}"))?;
    signalled
}

/// Whether a Linux native Vulkan video image format carries 4:4:4 chroma planes.
#[cfg(target_os = "linux")]
pub(crate) fn vk_format_is_444(format: ash::vk::Format) -> bool {
    matches!(
        format,
        ash::vk::Format::G8_B8R8_2PLANE_444_UNORM
            | ash::vk::Format::G10X6_B10X6R10X6_2PLANE_444_UNORM_3PACK16
    )
}

/// The plane shader clamps bilinear 4:2:0 chroma to the visible picture. Using the
/// coded extent for that clamp blends padding into the last visible row or column.
#[cfg(target_os = "linux")]
fn vk_linux_parameters(
    (width, height): (i32, i32),
    (coded_width, coded_height): (i32, i32),
    flags: u32,
    white_level: f32,
    hlg: Option<crate::stream::hlg::HlgDisplay>,
) -> Option<[u32; 8]> {
    if !(1..=coded_width).contains(&width) || !(1..=coded_height).contains(&height) {
        return None;
    }
    let (level, operation, white) = match hlg {
        Some(display) => (
            display.peak.to_bits(),
            display.gamma.to_bits(),
            display.white / 80.0,
        ),
        None => (0, 3, white_level),
    };
    Some([
        width as u32,
        height as u32,
        coded_width as u32,
        coded_height as u32,
        level,
        operation,
        flags,
        white.to_bits(),
    ])
}

/// Shader uniform flags word for Linux native Vulkan video plane conversion.
#[cfg(target_os = "linux")]
pub(crate) fn vk_linux_flags(
    full_range: bool,
    hdr: bool,
    matrix: u32,
    ten_bit: bool,
    chroma444: bool,
    hlg: bool,
    centred_chroma: bool,
) -> u32 {
    u32::from(full_range)
        | (u32::from(hdr) << 1)
        | (matrix << 2)
        | (u32::from(ten_bit) << 4)
        | (u32::from(chroma444) << 5)
        | (u32::from(hlg) << 7)
        | 256
        | (u32::from(centred_chroma) << 14)
}

/// Repack low-bit planar Main10 into Metal's high-bit Y and interleaved CbCr.
/// The three source planes must be readable for their coded size. The result borrows `pixels`.
#[cfg(any(test, target_vendor = "apple"))]
unsafe fn software_p010(info: &FrameInfo, pixels: &mut Vec<u16>) -> Option<FrameInfo> {
    let w = usize::try_from(info.width).ok()?;
    let h = usize::try_from(info.height).ok()?;
    let cw = w.div_ceil(2);
    let ch = h.div_ceil(2);
    if w == 0
        || h == 0
        || info.data.iter().any(|p| p.is_null())
        || info
            .linesize
            .iter()
            .zip([w, cw, cw])
            .any(|(stride, width)| (stride.unsigned_abs() as usize) < width * 2)
    {
        return None;
    }
    let y = w.checked_mul(h)?;
    let uv = (cw * 2).checked_mul(ch)?;
    let mut packed = *info;
    packed.kind = media::FRAME_P010;
    packed.linesize = [i32::try_from(w * 2).ok()?, i32::try_from(cw * 4).ok()?, 0];
    pixels.resize(y.checked_add(uv)?, 0);
    let (luma, chroma) = pixels.split_at_mut(y);
    let sample = |plane: usize, row: usize, col: usize| {
        // SAFETY: All coordinates are inside the corresponding plane, with its own signed stride.
        unsafe {
            info.data[plane]
                .offset(row as isize * info.linesize[plane] as isize)
                .cast::<u16>()
                .add(col)
                .read_unaligned()
                << 6
        }
    };
    for (row, line) in luma.chunks_exact_mut(w).enumerate() {
        for (x, v) in line.iter_mut().enumerate() {
            *v = sample(0, row, x);
        }
    }
    for (row, line) in chroma.chunks_exact_mut(cw * 2).enumerate() {
        for (x, pair) in line.as_chunks_mut::<2>().0.iter_mut().enumerate() {
            pair[0] = sample(1, row, x);
            pair[1] = sample(2, row, x);
        }
    }
    packed.data = [
        luma.as_mut_ptr().cast(),
        chroma.as_mut_ptr().cast(),
        std::ptr::null_mut(),
    ];
    Some(packed)
}

#[test]
fn software_main10_for_metal_keeps_padding_out_and_transfer_intact() {
    let mut y = [0u16, 1, 1023, 99, 4, 5, 6, 99];
    let mut u = [512u16, 7];
    let mut v = [64u16, 8];
    let mut pixels = Vec::new();
    for trc in [1, 16] {
        let info = FrameInfo {
            width: 3,
            height: 2,
            kind: media::FRAME_YUV420P10,
            ten_bit: 1,
            pts: 0,
            data: [
                y.as_mut_ptr().cast(),
                u.as_mut_ptr().cast(),
                v.as_mut_ptr().cast(),
            ],
            linesize: [8, 4, 4],
            color_space: 9,
            color_range: 1,
            color_trc: trc,
            centred_chroma: false,
        };
        // SAFETY: The arrays above hold both rows and the one chroma row.
        let packed = unsafe { software_p010(&info, &mut pixels) }.unwrap();
        assert_eq!(packed.linesize, [6, 8, 0]);
        assert_eq!(packed.color_trc, trc);
        assert_eq!(
            pixels,
            [0u16, 1, 1023, 4, 5, 6, 512, 64, 7, 8].map(|v| v << 6)
        );
    }
}

#[cfg(all(test, windows))]
mod d3d12_tests {
    use super::*;

    #[test]
    fn d3d12_shape_gate_accepts_only_the_coded_matched_pair_lease() {
        use windows::Win32::Graphics::Dxgi::Common::{
            DXGI_FORMAT_AYUV, DXGI_FORMAT_NV12, DXGI_FORMAT_P010, DXGI_FORMAT_Y410,
        };
        assert_eq!(
            D3D12_NV12_FORMAT, DXGI_FORMAT_NV12.0 as u32,
            "the pure gate's NV12 value is DXGI_FORMAT_NV12's"
        );
        assert_eq!(D3D12_NV12_FORMAT, 103, "NV12 pin");
        assert_eq!(
            D3D12_P010_FORMAT, DXGI_FORMAT_P010.0 as u32,
            "the pure gate's P010 value is DXGI_FORMAT_P010's"
        );
        assert_eq!(D3D12_P010_FORMAT, 104, "P010 pin");
        assert_eq!(
            D3D12_AYUV_FORMAT, DXGI_FORMAT_AYUV.0 as u32,
            "the pure gate's AYUV value is DXGI_FORMAT_AYUV's"
        );
        assert_eq!(D3D12_AYUV_FORMAT, 100, "AYUV pin");
        assert_eq!(
            D3D12_Y410_FORMAT, DXGI_FORMAT_Y410.0 as u32,
            "the pure gate's Y410 value is DXGI_FORMAT_Y410's"
        );
        assert_eq!(D3D12_Y410_FORMAT, 101, "Y410 pin");
        assert!(
            d3d12_format_is_444(D3D12_AYUV_FORMAT),
            "AYUV is packed 4:4:4"
        );
        assert!(
            d3d12_format_is_444(D3D12_Y410_FORMAT),
            "Y410 is packed 4:4:4"
        );
        assert!(!d3d12_format_is_444(D3D12_NV12_FORMAT), "NV12 is 4:2:0");
        assert!(!d3d12_format_is_444(D3D12_P010_FORMAT), "P010 is 4:2:0");
        let ok = |coded: (i32, i32),
                  display: (i32, i32),
                  ten_bit: bool,
                  format: u32,
                  size: (u32, u32)| {
            d3d12_texture_shape_ok(
                coded.0, coded.1, display.0, display.1, ten_bit, format, size.0, size.1,
            )
        };
        let nv12 = DXGI_FORMAT_NV12.0 as u32;
        assert!(
            ok((1920, 1088), (1920, 1080), false, nv12, (1920, 1088)),
            "the coded NV12 lease"
        );
        assert!(
            ok((1920, 1080), (1920, 1080), false, nv12, (1920, 1080)),
            "uncropped is its own display"
        );
        let p010 = DXGI_FORMAT_P010.0 as u32;
        assert!(
            ok((1920, 1088), (1920, 1080), true, p010, (1920, 1088)),
            "the coded P010 (10-bit) lease"
        );
        assert!(
            !ok((1920, 1088), (1920, 1080), true, nv12, (1920, 1088)),
            "NV12 claiming 10-bit is a mismatched pair: refused, never converted"
        );
        assert!(
            !ok((1920, 1088), (1920, 1080), false, p010, (1920, 1088)),
            "P010 claiming 8-bit is a mismatched pair: refused, never converted"
        );
        let ayuv = DXGI_FORMAT_AYUV.0 as u32;
        assert!(
            ok((1920, 1088), (1920, 1080), false, ayuv, (1920, 1088)),
            "the coded AYUV (packed 4:4:4 8-bit) lease"
        );
        let y410 = DXGI_FORMAT_Y410.0 as u32;
        assert!(
            ok((1920, 1088), (1920, 1080), true, y410, (1920, 1088)),
            "the coded Y410 (packed 4:4:4 10-bit) lease"
        );
        assert!(
            !ok((1920, 1088), (1920, 1080), true, ayuv, (1920, 1088)),
            "AYUV claiming 10-bit is a mismatched pair: refused, never converted"
        );
        assert!(
            !ok((1920, 1088), (1920, 1080), false, y410, (1920, 1088)),
            "Y410 claiming 8-bit is a mismatched pair: refused, never converted"
        );
        assert!(
            !ok((1920, 1088), (1920, 1080), false, ayuv, (1920, 1080)),
            "display-sized AYUV lease is not the coded resource"
        );
        assert!(
            !ok((1920, 1088), (1920, 1080), true, 102, (1920, 1088)),
            "Y416 (16-bit packed) is out of scope: refused at any depth"
        );
        assert!(
            !ok((1920, 1088), (1920, 1080), false, nv12, (1280, 720)),
            "a smaller lease is not this picture"
        );
        assert!(
            !ok((1920, 1088), (1920, 1080), false, nv12, (1920, 1080)),
            "display-sized lease is not the coded resource"
        );
        assert!(
            !ok((1920, 1088), (2560, 1440), false, nv12, (1920, 1088)),
            "display past the coded extent"
        );
        assert!(
            !ok((0, 1088), (1920, 1080), false, nv12, (0, 1088)),
            "no coded size"
        );
        assert!(
            !ok((1920, 1088), (0, 0), false, nv12, (1920, 1088)),
            "no display size"
        );
    }
}

#[cfg(all(test, target_os = "linux"))]
mod vk_linux_tests {
    use ash::vk;

    use super::{vk_format_is_444, vk_linux_flags, vk_linux_parameters};

    #[test]
    fn vk_linux_chroma_clamps_to_the_picture_inside_the_coded_image() {
        let flags = vk_linux_flags(false, false, 1, false, false, false, false);
        let coded = (1920, 1088);
        let sdr = vk_linux_parameters((1920, 1080), coded, flags, 1.0, None).unwrap();
        assert_eq!(sdr, [1920, 1080, 1920, 1088, 0, 3, flags, 1.0f32.to_bits()]);

        let pq = vk_linux_flags(false, true, 2, true, false, false, true);
        let full = vk_linux_parameters(coded, coded, pq, 2.0, None).unwrap();
        assert_eq!(full, [1920, 1088, 1920, 1088, 0, 3, pq, 2.0f32.to_bits()]);

        let flags = vk_linux_flags(false, true, 2, true, false, true, true);
        let display = crate::stream::hlg::hlg_display(1.0, 80.0);
        let hlg = vk_linux_parameters((1918, 1080), coded, flags, 1.0, Some(display)).unwrap();
        assert_eq!(&hlg[..4], &[1918, 1080, 1920, 1088]);
        assert_eq!(hlg[4], display.peak.to_bits());
        assert_eq!(hlg[5], display.gamma.to_bits());
        assert_eq!(hlg[6], flags);
        assert_eq!(hlg[7], (display.white / 80.0).to_bits());
    }

    #[test]
    fn vk_linux_rejects_empty_or_out_of_bounds_picture_sizes() {
        for visible in [(0, 1080), (1920, -1), (1921, 1080), (1920, 1089)] {
            assert!(vk_linux_parameters(visible, (1920, 1088), 0, 1.0, None).is_none());
        }
        assert!(vk_linux_parameters((1, 1), (-1, 0), 0, 1.0, None).is_none());
    }

    #[test]
    fn vk_format_is_444_matches_only_444_two_plane_formats() {
        assert!(vk_format_is_444(vk::Format::G8_B8R8_2PLANE_444_UNORM));
        assert!(vk_format_is_444(
            vk::Format::G10X6_B10X6R10X6_2PLANE_444_UNORM_3PACK16
        ));
        assert!(!vk_format_is_444(vk::Format::G8_B8R8_2PLANE_420_UNORM));
        assert!(!vk_format_is_444(
            vk::Format::G10X6_B10X6R10X6_2PLANE_420_UNORM_3PACK16
        ));
        assert!(!vk_format_is_444(vk::Format::UNDEFINED));
    }

    #[test]
    fn vk_linux_flags_sets_bit_5_when_chroma444() {
        let base = vk_linux_flags(false, false, 1, false, false, false, false);
        assert_eq!(base & (1 << 5), 0);
        assert_eq!(base & (1 << 14), 0, "left-sited chroma leaves bit 14 clear");
        assert_eq!(base & 256, 256);

        let f444 = vk_linux_flags(true, true, 2, true, true, true, true);
        assert_ne!(f444 & (1 << 5), 0, "chroma444 sets bit 5");
        assert_ne!(f444 & (1 << 4), 0, "ten_bit sets bit 4");
        assert_ne!(f444 & (1 << 7), 0, "hlg sets bit 7");
        assert_ne!(f444 & (1 << 14), 0, "centred_chroma sets bit 14");
        assert_ne!(f444 & 1, 0, "full_range sets bit 0");
        assert_ne!(f444 & 2, 0, "hdr sets bit 1");
        assert_eq!((f444 >> 2) & 0b11, 2, "matrix occupies bits 2..3");
        assert_eq!(f444 & 256, 256, "vulkan normalize bit stays set");
    }

    #[test]
    fn vk_linux_flags_sets_bit_14_only_for_centred_chroma() {
        let left = vk_linux_flags(false, false, 1, false, false, false, false);
        let centred = vk_linux_flags(false, false, 1, false, false, false, true);
        assert_eq!(centred ^ left, 1 << 14);
        assert_eq!(left & (1 << 14), 0);
        assert_eq!(centred & (1 << 14), 1 << 14);
    }
}
