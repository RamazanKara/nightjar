//! Raspberry Pi FFmpeg's V4L2 request HEVC frames, for KMS scanout or NV12 transfer.

use super::{
    AVFrame, AVHWFramesContext, Arc, AtomicBool, Descriptor, Export, Generation, Layer, Object,
};
use crate::kms::plan::NV12;
use crate::media::ffi::{
    AV_PIX_FMT_DRM_PRIME, AV_PIX_FMT_NONE, AVDRMFrameDescriptor, AVPixelFormat, av_get_pix_fmt,
};
use std::fs::File;
use std::os::fd::{BorrowedFd, IntoRawFd};
use std::os::unix::fs::MetadataExt;

/// Broadcom SAND128. IN_FORMATS omits the per-buffer column height (bits 8..56).
pub(crate) const SAND128: u64 = 0x0700_0000_0000_0004;
const SAND_HEIGHT_MASK: u64 = 0x00ff_ffff_ffff_ff00;

/// The patched enum value varies between builds. Stock FFmpeg has no such format.
pub(crate) fn sand_format() -> Option<AVPixelFormat> {
    static FORMAT: std::sync::OnceLock<AVPixelFormat> = std::sync::OnceLock::new();
    // SAFETY: libavutil receives a static, null-terminated format name.
    let format = *FORMAT.get_or_init(|| unsafe { av_get_pix_fmt(c"rpi4_8".as_ptr()) });
    (format != AV_PIX_FMT_NONE).then_some(format)
}

/// # Safety
/// FFmpeg returned a live decoded frame. Its buffers stay referenced during this call.
unsafe fn sand_descriptor(frame: &AVFrame) -> Option<Descriptor> {
    if frame.format != AV_PIX_FMT_DRM_PRIME
        || frame.width <= 0
        || frame.height <= 0
        || frame.crop_left != 0
        || frame.crop_top != 0
    {
        return None;
    }
    // SAFETY: a DRM PRIME frame carries an AVDRMFrameDescriptor in data[0].
    let drm = unsafe { frame.data[0].cast::<AVDRMFrameDescriptor>().as_ref()? };
    // SAFETY: FFmpeg owns the live hardware frames context and its format table.
    let pool = unsafe {
        frame
            .hw_frames_ctx
            .as_ref()?
            .data
            .cast::<AVHWFramesContext>()
            .as_ref()?
    };
    if pool.format != frame.format
        || pool.sw_format != sand_format()?
        || pool.width < frame.width
        || pool.height < frame.height
    {
        return None;
    }
    layout(drm, pool.width as u32, pool.height as u32)
}

/// Check the allocation dimensions, including any padding beyond the visible picture.
/// Both scanout and the patched FFmpeg transfer depend on the same SAND geometry.
fn layout(drm: &AVDRMFrameDescriptor, width: u32, height: u32) -> Option<Descriptor> {
    let count = usize::try_from(drm.nb_objects).ok()?;
    let src = &drm.layers[0];
    if !(1..=2).contains(&count)
        || drm.nb_layers != 1
        || src.format != NV12
        || src.nb_planes != 2
        || width == 0
        || height == 0
        || !height.is_multiple_of(2)
    {
        return None;
    }
    let modifier = drm.objects[0].format_modifier;
    if modifier & !SAND_HEIGHT_MASK != SAND128 {
        return None;
    }
    let column = u16::try_from((modifier & SAND_HEIGHT_MASK) >> 8).ok()?;
    let mut descriptor = Descriptor {
        fourcc: NV12,
        width,
        height,
        num_objects: drm.nb_objects as u32,
        num_layers: 1,
        ..Descriptor::default()
    };
    for (dst, obj) in descriptor.objects.iter_mut().zip(&drm.objects[..count]) {
        if obj.fd < 0 || obj.format_modifier != modifier {
            return None;
        }
        *dst = Object {
            fd: obj.fd,
            size: u32::try_from(obj.size).ok()?,
            drm_format_modifier: modifier,
        };
    }
    let mut layer = Layer {
        drm_format: NV12,
        num_planes: 2,
        ..Layer::default()
    };
    let padded = width.checked_next_multiple_of(128)?;
    let uv_offset = height.checked_mul(128)?;
    for (index, plane) in src.planes[..2].iter().enumerate() {
        let object = usize::try_from(plane.object_index).ok()?;
        let size = descriptor.objects[..count].get(object)?.size;
        let pitch = u32::try_from(plane.pitch).ok()?;
        let offset = u32::try_from(plane.offset).ok()?;
        let rows = height >> index;
        // Nc12 has separate objects and uses pitch as column height. NC12 puts
        // Y then UV in each column, with one column height in the modifier.
        let end = if count == 2 {
            if column != 0 || offset != 0 || pitch != rows || pitch > 0x1ffff {
                return None;
            }
            padded.checked_mul(pitch)?
        } else {
            let column = u32::from(column);
            if column < height.checked_add(height / 2)?
                || pitch != width
                || offset != [0, uv_offset][index]
            {
                return None;
            }
            (padded - 128)
                .checked_mul(column)?
                .checked_add(offset)?
                .checked_add(rows.checked_mul(128)?)?
        };
        if end > size {
            return None;
        }
        layer.object_index[index] = object as u32;
        layer.offset[index] = offset;
        layer.pitch[index] = pitch;
    }
    if count == 2 && layer.object_index[0] == layer.object_index[1] {
        return None;
    }
    descriptor.layers[0] = layer;
    Some(descriptor)
}

/// # Safety
/// The frame owns the validated descriptor's file descriptors throughout this call.
unsafe fn duplicate(descriptor: &Descriptor) -> Option<([Option<File>; 2], [u64; 2])> {
    let mut files = [None, None];
    let mut inodes = [0; 2];
    for (index, object) in descriptor.objects[..descriptor.num_objects as usize]
        .iter()
        .enumerate()
    {
        // SAFETY: the AVFrame owns each validated fd during this call.
        let fd = unsafe { BorrowedFd::borrow_raw(object.fd) }
            .try_clone_to_owned()
            .ok()?;
        let file = File::from(fd);
        let metadata = file.metadata().ok()?;
        if metadata.len() < u64::from(object.size) {
            return None;
        }
        inodes[index] = metadata.ino();
        files[index] = Some(file);
    }
    let [y, uv, ..] = descriptor.layers[0].object_index;
    let pair = [inodes[y as usize], inodes[uv as usize]];
    if descriptor.num_objects == 2 && pair[0] == pair[1] {
        return None;
    }
    Some((files, pair))
}

/// Check both the SAND geometry and underlying buffers before either scanout or
/// FFmpeg's memory transfer (the probe and a presenter which declined scanout).
///
/// # Safety
/// The caller keeps FFmpeg's decoded frame alive throughout the export.
pub(crate) unsafe fn prime_export(
    frame: &AVFrame,
    decline: Option<&Arc<AtomicBool>>,
) -> Result<Option<Export>, &'static str> {
    // SAFETY: the live frame owns the context and the validated object's fds.
    let mut descriptor = unsafe { sand_descriptor(frame) }.ok_or("unsupported SAND layout")?;
    let (files, pair) =
        unsafe { duplicate(&descriptor) }.ok_or("invalid or unavailable DMA-BUFs")?;
    let Some(decline) = decline else {
        return Ok(None);
    };
    let pool = unsafe { &*frame.hw_frames_ctx };
    // Transfer only after every fallible operation. Export::drop closes the duplicates.
    for (obj, file) in descriptor
        .objects
        .iter_mut()
        .zip(files.into_iter().flatten())
    {
        obj.fd = file.into_raw_fd();
    }
    Ok(Some(Export {
        display: std::ptr::null_mut(),
        surface: 0,
        prime_inodes: Some(pair),
        frames: frame.hw_frames_ctx,
        generation: Generation {
            frames: pool.data as usize,
            width: descriptor.width,
            height: descriptor.height,
        },
        exported: std::cell::OnceCell::from(Ok(descriptor)),
        decline: Some(decline.clone()),
    }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::kms::plan::fb_layout;
    use crate::media::ffi::{AVDRMLayerDescriptor, AVDRMObjectDescriptor, AVDRMPlaneDescriptor};

    fn split() -> AVDRMFrameDescriptor {
        let mut drm = AVDRMFrameDescriptor {
            nb_objects: 2,
            objects: [AVDRMObjectDescriptor {
                fd: 0,
                size: 0,
                format_modifier: SAND128,
            }; 4],
            nb_layers: 1,
            layers: [AVDRMLayerDescriptor {
                format: NV12,
                nb_planes: 2,
                planes: [AVDRMPlaneDescriptor {
                    object_index: 0,
                    offset: 0,
                    pitch: 0,
                }; 4],
            }; 4],
        };
        for i in 0..2 {
            drm.objects[i].size = (3840 * 2160) >> i;
            drm.layers[0].planes[i].object_index = i as i32;
            drm.layers[0].planes[i].pitch = 2160 >> i;
        }
        drm
    }

    #[test]
    fn split_sand_preserves_plane_order_and_checks_both_sizes() {
        for swap in [false, true] {
            let mut drm = split();
            if swap {
                drm.objects.swap(0, 1);
                for plane in &mut drm.layers[0].planes[..2] {
                    plane.object_index ^= 1;
                }
            }
            let fb = fb_layout(&layout(&drm, 3838, 2160).unwrap()).unwrap();
            assert_eq!(fb.modifier, SAND128);
            for i in 0..2 {
                assert_eq!(fb.planes[i].object, i ^ usize::from(swap));
                assert_eq!(fb.planes[i].pitch, 2160 >> i);
                drm.objects[i].size -= 1;
                assert!(layout(&drm, 3838, 2160).is_none());
                drm.objects[i].size += 1;
            }
        }
    }

    #[test]
    fn single_sand_keeps_height_and_rejects_overlapping_columns_and_short_chroma() {
        let mut drm = split();
        drm.nb_objects = 1;
        drm.objects[0].size = 3840 * 3240;
        drm.objects[0].format_modifier |= 3240 << 8;
        let [y, uv, ..] = &mut drm.layers[0].planes;
        y.pitch = 3840;
        uv.pitch = 3840;
        uv.offset = 2160 * 128;
        uv.object_index = 0;
        let fb = fb_layout(&layout(&drm, 3840, 2160).unwrap()).unwrap();
        assert_eq!(fb.modifier, SAND128 | (3240 << 8));
        assert_eq!(fb.planes[1].offset, 2160 * 128);
        drm.objects[0].size -= 1;
        assert!(layout(&drm, 3840, 2160).is_none());
        drm.objects[0].format_modifier = SAND128 | (3239 << 8);
        assert!(layout(&drm, 3840, 2160).is_none());
    }

    #[test]
    fn prime_files_are_independent_and_the_second_failure_leaves_the_originals_owned() {
        use std::os::fd::{AsRawFd, FromRawFd};
        let mut drm = split();
        let files = [0, 1].map(|i| {
            // SAFETY: static name and a freshly owned fd on success.
            let fd = unsafe { libc::memfd_create(c"sand-test".as_ptr(), libc::MFD_CLOEXEC) };
            assert!(fd >= 0);
            let file = unsafe { File::from_raw_fd(fd) };
            file.set_len(drm.objects[i].size as u64).unwrap();
            drm.objects[i].fd = fd;
            file
        });
        let descriptor = layout(&drm, 3840, 2160).unwrap();
        // SAFETY: files owns both fds until the test ends.
        let (copies, pair) = unsafe { duplicate(&descriptor) }.unwrap();
        for i in 0..2 {
            assert_ne!(
                copies[i].as_ref().unwrap().as_raw_fd(),
                files[i].as_raw_fd()
            );
            assert_eq!(pair[i], files[i].metadata().unwrap().ino());
        }
        drop(copies);
        files[1].set_len(1).unwrap();
        assert!(unsafe { duplicate(&descriptor) }.is_none());
        for file in files {
            assert!(file.metadata().is_ok());
        }
    }

    #[test]
    fn malformed_descriptors_are_rejected_before_fd_access() {
        let invalid = |change: fn(&mut AVDRMFrameDescriptor)| {
            let mut drm = split();
            change(&mut drm);
            assert!(layout(&drm, 3840, 2160).is_none());
        };
        invalid(|d| d.nb_objects = 5);
        invalid(|d| d.nb_layers = 0);
        invalid(|d| d.layers[0].nb_planes = 3);
        invalid(|d| d.layers[0].format = crate::kms::plan::P010);
        invalid(|d| d.objects[0].fd = -1);
        invalid(|d| d.objects[1].format_modifier ^= 1);
        invalid(|d| d.layers[0].planes[1].object_index = 0);
        invalid(|d| d.layers[0].planes[0].object_index = -1);
        invalid(|d| d.layers[0].planes[0].pitch = isize::MAX);
        invalid(|d| d.layers[0].planes[0].offset = -1);
        assert!(layout(&split(), u32::MAX, 2160).is_none());
    }
}
