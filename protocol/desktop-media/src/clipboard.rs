//! Images on this device's clipboard, as the PC's image clipboard takes them: PNG both ways.
//!
//! Reading takes `image/png` when the clipboard has one and a bitmap (`image/bmp`, Windows'
//! CF_DIB and CF_DIBV5) otherwise, which is converted to PNG. Writing puts a PNG from the PC on
//! the clipboard as Windows' apps read images: SDL sets only the first image type it is given,
//! so Windows gets a 32-bit CF_DIBV5 (Windows makes CF_DIB and CF_BITMAP of it) and the other
//! systems the PNG itself. The SDL calls run on the main thread; the conversions are for a
//! worker, since a large image takes a while.

use std::ffi::CStr;

use image::RgbaImage;
#[cfg(not(any(target_os = "ios", target_os = "tvos")))]
use sdl3_sys::everything::*;

pub(crate) mod bmp;

/// What the clipboard here holds, as it came.
#[derive(Debug, PartialEq, Eq)]
pub enum Local {
    Png(Vec<u8>),
    /// A BMP file: SDL puts a file header before Windows' DIB.
    Bmp(Vec<u8>),
}

/// An image ready for the clipboard here: its type and bytes.
#[derive(Debug)]
pub struct Prepared {
    mime: &'static CStr,
    data: Vec<u8>,
}

#[cfg(windows)]
const WRITE_TYPE: &CStr = c"image/bmp";
#[cfg(not(windows))]
const WRITE_TYPE: &CStr = c"image/png";

/// The image on the clipboard, or `None` while it holds none. Main thread.
pub fn read() -> Result<Option<Local>, String> {
    #[cfg(any(target_os = "ios", target_os = "tvos"))]
    {
        return Ok(crate::ios_bridge::pasteboard_read_png().map(Local::Png));
    }
    #[cfg(not(any(target_os = "ios", target_os = "tvos")))]
    for (mime, png) in [(c"image/png", true), (c"image/bmp", false)] {
        // SAFETY: NUL-terminated MIME types; SDL returns a buffer of `size` bytes we free.
        unsafe {
            if !SDL_HasClipboardData(mime.as_ptr()) {
                continue;
            }
            SDL_ClearError();
            let mut size = 0;
            let data = SDL_GetClipboardData(mime.as_ptr(), &mut size);
            if data.is_null() {
                let error = crate::sdl::error();
                return Err(if error.is_empty() {
                    "the clipboard could not be opened".into()
                } else {
                    error
                });
            }
            let bytes = std::slice::from_raw_parts(data.cast::<u8>(), size).to_vec();
            SDL_free(data);
            if bytes.is_empty() {
                return Err(format!(
                    "the clipboard's {} is empty",
                    mime.to_string_lossy()
                ));
            }
            return Ok(Some(if png {
                Local::Png(bytes)
            } else {
                Local::Bmp(bytes)
            }));
        }
    }
    #[cfg(not(any(target_os = "ios", target_os = "tvos")))]
    Ok(None)
}

/// Whether a copy that may also hold a picture goes to the other side as `text`. Spreadsheet cells come with a
/// picture of themselves, and it is the cells that were copied. A picture copied in a browser has only its link
/// for text, and stays the picture.
pub(crate) fn goes_as_text(text: &str) -> bool {
    let text = text.trim();
    let link = !text.contains(char::is_whitespace)
        && (text.contains("://") || text.starts_with("data:") || text.starts_with("blob:"));
    !text.is_empty() && !link
}

/// The PNG to send for what the clipboard held: a PNG as it is (the PC checks it), a bitmap
/// converted.
pub fn to_png(local: Local) -> Result<Vec<u8>, String> {
    match local {
        Local::Png(png) => Ok(png),
        Local::Bmp(bmp) => encode_png(&decode_bmp(&bmp)?),
    }
}

/// `png` from the PC, as the clipboard here takes it. Enforces `png_size` before decoding.
pub fn from_png(png: &[u8]) -> Result<Prepared, String> {
    prepare_png_with_hash(png).map(|(prepared, _)| prepared)
}

/// Validates `png` against the host byte/dimension/pixel limits (`png_size`), decodes it once
/// into RGBA8, and returns both the platform-ready clipboard image and its canonical RGBA pixel
/// hash so live clipboard sync never double-decodes PNGs.
pub fn prepare_png_with_hash(png: &[u8]) -> Result<(Prepared, u64), String> {
    nightjar_core::http::png_size(png).map_err(|e| e.to_string())?;
    let rgba = image::load_from_memory_with_format(png, image::ImageFormat::Png)
        .map_err(|e| e.to_string())?
        .to_rgba8();
    let (w, h) = rgba.dimensions();
    let hash = rubylight_protocol::clipboard_sync::content_hash_rgba(w, h, rgba.as_raw());
    let prepared = if cfg!(windows) {
        Prepared {
            mime: WRITE_TYPE,
            data: bmp_v5(&rgba),
        }
    } else {
        Prepared {
            mime: WRITE_TYPE,
            data: png.to_vec(),
        }
    };
    Ok((prepared, hash))
}

/// Canonical FNV-1a hash of a PNG's decoded RGBA8 pixels, used for platform-independent
/// echo suppression across Windows DIB / PNG re-encodes. Enforces `png_size` before decoding.
pub fn png_pixel_hash(png: &[u8]) -> Option<u64> {
    nightjar_core::http::png_size(png).ok()?;
    let image = image::load_from_memory_with_format(png, image::ImageFormat::Png)
        .ok()?
        .to_rgba8();
    let (w, h) = image.dimensions();
    Some(rubylight_protocol::clipboard_sync::content_hash_rgba(
        w,
        h,
        image.as_raw(),
    ))
}

/// Puts both UTF-8 `text` and `image` on the clipboard atomically in one update so
/// compound copies (e.g. spreadsheet cells, web images with alt text) preserve both formats.
/// Main thread.
pub fn write_text_and_image(text: &str, image: Prepared) -> Result<(), String> {
    #[cfg(any(target_os = "ios", target_os = "tvos"))]
    {
        return if crate::ios_bridge::pasteboard_write_text_and_png(text, &image.data) {
            Ok(())
        } else {
            Err("the clipboard text and image could not be written".into())
        };
    }
    #[cfg(not(any(target_os = "ios", target_os = "tvos")))]
    {
    const TEXT_MIME: &CStr = c"text/plain;charset=utf-8";
    struct Compound {
        text: Vec<u8>,
        image: Prepared,
    }
    unsafe extern "C" fn provide(
        userdata: *mut std::ffi::c_void,
        mime: *const std::ffi::c_char,
        size: *mut usize,
    ) -> *const std::ffi::c_void {
        // SAFETY: `userdata` is `Handed<Compound>` boxed by `hand_over`, alive until `cleanup`.
        let compound = unsafe { &(*userdata.cast::<Handed<Compound>>()).value };
        if mime.is_null() {
            unsafe { *size = 0 };
            return std::ptr::null();
        }
        let requested = unsafe { CStr::from_ptr(mime) };
        if requested == TEXT_MIME {
            unsafe { *size = compound.text.len() };
            compound.text.as_ptr().cast()
        } else if requested == compound.image.mime {
            unsafe { *size = compound.image.data.len() };
            compound.image.data.as_ptr().cast()
        } else {
            unsafe { *size = 0 };
            std::ptr::null()
        }
    }
    let types = [TEXT_MIME.as_ptr(), image.mime.as_ptr()];
    let compound = Compound {
        text: text.as_bytes().to_vec(),
        image,
    };
    let mut error = String::new();
    let set = hand_over(
        compound,
        |userdata| {
            // SAFETY: valid callbacks and NUL-terminated types; SDL frees `userdata` via `cleanup`.
            let set = unsafe {
                SDL_SetClipboardData(
                    Some(provide),
                    Some(cleanup::<Compound>),
                    userdata,
                    types.as_ptr(),
                    types.len(),
                )
            };
            if !set {
                error = crate::sdl::error();
            }
            set
        },
        // SAFETY: main thread, like the set.
        || unsafe {
            SDL_ClearClipboardData();
        },
    );
    if set {
        Ok(())
    } else if error.is_empty() {
        Err("the clipboard could not be set".into())
    } else {
        Err(error)
    }
    }
}

/// Puts `image` on the clipboard. Main thread.
pub fn write(image: Prepared) -> Result<(), String> {
    #[cfg(any(target_os = "ios", target_os = "tvos"))]
    {
        return if crate::ios_bridge::pasteboard_write_png(&image.data) {
            Ok(())
        } else {
            Err("the clipboard image could not be written".into())
        };
    }
    #[cfg(not(any(target_os = "ios", target_os = "tvos")))]
    {
    unsafe extern "C" fn provide(
        userdata: *mut std::ffi::c_void,
        mime: *const std::ffi::c_char,
        size: *mut usize,
    ) -> *const std::ffi::c_void {
        // SAFETY: `userdata` is the Handed<Prepared> boxed by `hand_over`, alive until `cleanup`.
        let image = unsafe { &(*userdata.cast::<Handed<Prepared>>()).value };
        if mime.is_null() || unsafe { CStr::from_ptr(mime) } != image.mime {
            unsafe { *size = 0 };
            return std::ptr::null();
        }
        unsafe { *size = image.data.len() };
        image.data.as_ptr().cast()
    }
    let types = [image.mime.as_ptr()];
    let mut error = String::new();
    let set = hand_over(
        image,
        |userdata| {
            // SAFETY: valid callbacks and NUL-terminated types; SDL frees `userdata` through
            // `cleanup` once it has taken it.
            let set = unsafe {
                SDL_SetClipboardData(
                    Some(provide),
                    Some(cleanup::<Prepared>),
                    userdata,
                    types.as_ptr(),
                    types.len(),
                )
            };
            if !set {
                error = crate::sdl::error();
            }
            set
        },
        // SAFETY: main thread, like the set.
        || unsafe {
            SDL_ClearClipboardData();
        },
    );
    if set {
        Ok(())
    } else if error.is_empty() {
        Err("the clipboard could not be set".into())
    } else {
        Err(error)
    }
    }
}

/// What SDL holds as clipboard userdata: the value, and a flag its drop raises.
pub(crate) struct Handed<T> {
    pub(crate) value: T,
    dropped: std::rc::Rc<std::cell::Cell<bool>>,
}

impl<T> Drop for Handed<T> {
    fn drop(&mut self) {
        self.dropped.set(true);
    }
}

pub(crate) unsafe extern "C" fn cleanup<T>(userdata: *mut std::ffi::c_void) {
    // SAFETY: SDL calls this once, when the data is replaced or the clipboard cleared.
    drop(unsafe { Box::from_raw(userdata.cast::<Handed<T>>()) });
}

/// Hands `value` to `set` as clipboard userdata freed through [`cleanup`]. When setting fails,
/// SDL may or may not have kept it (it keeps it when the platform refused, and returns before
/// taking it on bad arguments or without video): `clear` makes SDL let go of what it kept,
/// through `cleanup`, and what it never took is freed here. Whether `set` succeeded.
pub(crate) fn hand_over<T>(
    value: T,
    set: impl FnOnce(*mut std::ffi::c_void) -> bool,
    clear: impl FnOnce(),
) -> bool {
    let dropped = std::rc::Rc::new(std::cell::Cell::new(false));
    let userdata = Box::into_raw(Box::new(Handed {
        value,
        dropped: dropped.clone(),
    }));
    if set(userdata.cast()) {
        return true;
    }
    clear();
    if !dropped.get() {
        // SAFETY: SDL returned before taking `userdata`, or `clear` would have freed it: it
        // can only fail to clear without video, when it could not have taken it either.
        drop(unsafe { Box::from_raw(userdata) });
    }
    false
}

pub(crate) fn encode_png(image: &RgbaImage) -> Result<Vec<u8>, String> {
    let mut png = Vec::new();
    image
        .write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png)
        .map_err(|e| e.to_string())?;
    Ok(png)
}

pub(crate) fn decode_bmp(bytes: &[u8]) -> Result<RgbaImage, String> {
    let bytes = bmp::pixels_where_they_are(bytes);
    let mut image = image::load_from_memory_with_format(&bytes, image::ImageFormat::Bmp)
        .map_err(|e| e.to_string())?
        .to_rgba8();
    bmp::settle_alpha(&bytes, &mut image, false);
    Ok(image)
}

fn bmp_v5(image: &RgbaImage) -> Vec<u8> {
    bmp::encode(image.width(), image.height(), image.as_raw())
}

#[cfg(test)]
mod tests {
    use super::bmp::{BI_BITFIELDS, BI_RGB, FILE_HEADER, V4_HEADER, u32_at};
    use super::*;

    fn picture() -> RgbaImage {
        RgbaImage::from_fn(5, 3, |x, y| {
            image::Rgba([
                x as u8 * 50,
                y as u8 * 80,
                7,
                if x == 0 { 0 } else { 128 + y as u8 },
            ])
        })
    }

    #[test]
    fn a_bitmap_written_for_windows_reads_back_pixel_exact() {
        let bmp = bmp_v5(&picture());
        // What SDL checks before handing the DIB to Windows, and what makes it CF_DIBV5.
        assert_eq!(&bmp[..2], b"BM");
        assert_eq!(
            u32::from_le_bytes(bmp[2..6].try_into().unwrap()) as usize,
            bmp.len()
        );
        assert_eq!(
            u32::from_le_bytes(bmp[10..14].try_into().unwrap()),
            14 + 124
        );
        assert_eq!(u32::from_le_bytes(bmp[14..18].try_into().unwrap()), 124);
        assert_eq!(
            u32::from_le_bytes(bmp[34..38].try_into().unwrap()),
            5 * 3 * 4
        );
        assert_eq!(
            u32_at(&bmp, 30),
            Some(BI_RGB),
            "SDL misplaces BI_BITFIELDS pixels"
        );
        assert_eq!(decode_bmp(&bmp).unwrap(), picture());
    }

    /// SDL 3.4's WIN_ConvertBMPtoDIB: the DIB it hands Windows for a BMP file.
    fn sdl_bmp_to_dib(bmp: &[u8]) -> Result<Vec<u8>, &'static str> {
        let offset = u32_at(bmp, 10).unwrap() as usize;
        let header = u32_at(bmp, 14).unwrap() as usize;
        let colours = u32_at(bmp, 14 + 32).unwrap() as usize;
        let pixels = u32_at(bmp, 14 + 20).unwrap() as usize;
        let header_size = header + colours * 4;
        if offset < 14 + header_size || offset + pixels > bmp.len() {
            return Err("Invalid BMP data");
        }
        Ok([&bmp[14..14 + header_size], &bmp[offset..offset + pixels]].concat())
    }

    /// SDL 3.4's WIN_ConvertDIBtoBMP: the BMP file it makes of `dib`, held by Windows in a block
    /// of `global_size` bytes (GlobalAlloc rounds up, and the slack holds anything).
    fn sdl_dib_to_bmp(dib: &[u8], global_size: usize) -> Result<Vec<u8>, &'static str> {
        let mut block = dib.to_vec();
        block.resize(global_size, 0xa5);
        let header = u32_at(&block, 0).unwrap() as usize;
        let bits = u16::from_le_bytes(block[14..16].try_into().unwrap());
        let colours = u32_at(&block, 32).unwrap() as usize;
        let table = match u32_at(&block, 16).unwrap() {
            BI_RGB if bits <= 8 => 4 * if colours == 0 { 1 << bits } else { colours },
            BI_RGB => 0,
            BI_BITFIELDS => 12,
            6 => 16,
            _ => 4 * colours,
        };
        if header + table + u32_at(&block, 20).unwrap() as usize > global_size {
            return Err("Invalid BMP data");
        }
        let mut bmp = b"BM".to_vec();
        bmp.extend_from_slice(&((14 + global_size) as u32).to_le_bytes());
        bmp.extend_from_slice(&[0; 4]);
        bmp.extend_from_slice(&((14 + header + table) as u32).to_le_bytes());
        bmp.extend_from_slice(&block);
        Ok(bmp)
    }

    #[test]
    fn a_bitmap_written_for_windows_survives_sdls_trip_through_the_clipboard() {
        let dib = sdl_bmp_to_dib(&bmp_v5(&picture())).unwrap();
        assert_eq!(dib.len(), 124 + 5 * 3 * 4);
        for slack in 0..16 {
            let back = sdl_dib_to_bmp(&dib, dib.len() + slack).unwrap();
            assert_eq!(
                decode_bmp(&back).unwrap(),
                picture(),
                "{slack} bytes of slack"
            );
        }
    }

    /// A V5 DIB with BI_BITFIELDS as other apps put it on the clipboard, with or without the
    /// masks repeated after the header.
    fn bitfields_dib(image: &RgbaImage, masks_after: bool) -> Vec<u8> {
        let bmp = bmp_v5(image);
        let mut dib = bmp[14..14 + 124].to_vec();
        dib[16..20].copy_from_slice(&BI_BITFIELDS.to_le_bytes());
        let masks = [0x00ff_0000u32, 0x0000_ff00, 0x0000_00ff];
        for (n, mask) in masks.iter().enumerate() {
            dib[40 + 4 * n..44 + 4 * n].copy_from_slice(&mask.to_le_bytes());
        }
        if masks_after {
            masks
                .iter()
                .for_each(|m| dib.extend_from_slice(&m.to_le_bytes()));
        }
        dib.extend_from_slice(&bmp[14 + 124..]);
        dib
    }

    #[test]
    fn bitfields_bitmaps_from_other_apps_decode_with_or_without_masks_after_the_header() {
        let with = bitfields_dib(&picture(), true);
        let back = sdl_dib_to_bmp(&with, with.len()).unwrap();
        assert_eq!(decode_bmp(&back).unwrap(), picture());

        // SDL puts the pixels 12 bytes on, into the slack Windows' block has past them.
        let without = bitfields_dib(&picture(), false);
        let back = sdl_dib_to_bmp(&without, without.len() + 12).unwrap();
        assert_eq!(u32_at(&back, 10), Some(14 + 124 + 12));
        assert_eq!(decode_bmp(&back).unwrap(), picture());
        // Without that slack SDL refuses it, and reading the clipboard reports its error.
        assert_eq!(
            sdl_dib_to_bmp(&without, without.len()),
            Err("Invalid BMP data")
        );

        // A BI_BITFIELDS bitmap with an alpha mask and every alpha 0 still reads opaque.
        let mut clear = picture();
        clear.pixels_mut().for_each(|p| p[3] = 0);
        let dib = bitfields_dib(&clear, false);
        let read = decode_bmp(&sdl_dib_to_bmp(&dib, dib.len() + 12).unwrap()).unwrap();
        assert!(read.pixels().all(|p| p[3] == 255));
    }

    #[test]
    fn a_bitmap_on_the_clipboard_goes_to_the_pc_as_the_same_pixels_in_a_png() {
        let png = to_png(Local::Bmp(bmp_v5(&picture()))).unwrap();
        assert!(png.starts_with(nightjar_core::http::PNG_SIGNATURE));
        assert_eq!(image::load_from_memory(&png).unwrap().to_rgba8(), picture());
        // A PNG goes as it is; the PC, not this side, says whether it is one.
        assert_eq!(
            to_png(Local::Png(b"not checked here".to_vec())).unwrap(),
            b"not checked here"
        );
    }

    #[test]
    fn an_opaque_bitmap_with_every_alpha_zero_stays_opaque() {
        let mut clear = picture();
        clear.pixels_mut().for_each(|p| p[3] = 0);
        let read = decode_bmp(&bmp_v5(&clear)).unwrap();
        assert!(read.pixels().all(|p| p[3] == 255));
        assert_eq!(
            read.pixels()
                .map(|p| [p[0], p[1], p[2]])
                .collect::<Vec<_>>(),
            clear
                .pixels()
                .map(|p| [p[0], p[1], p[2]])
                .collect::<Vec<_>>()
        );
    }

    #[test]
    fn a_png_from_the_pc_becomes_what_this_systems_clipboard_takes() {
        let png = encode_png(&picture()).unwrap();
        let prepared = from_png(&png).unwrap();
        assert_eq!(prepared.mime, WRITE_TYPE);
        if cfg!(windows) {
            assert_eq!(decode_bmp(&prepared.data).unwrap(), picture());
        } else {
            assert_eq!(prepared.data, png);
        }
    }

    /// Counts its drops.
    struct Probe(std::rc::Rc<std::cell::Cell<u32>>);

    impl Drop for Probe {
        fn drop(&mut self) {
            self.0.set(self.0.get() + 1);
        }
    }

    #[test]
    fn the_image_handed_to_sdl_is_freed_once_whether_or_not_setting_works() {
        let drops = std::rc::Rc::new(std::cell::Cell::new(0));
        // SDL returns before taking it: freed here.
        let cleared = std::cell::Cell::new(false);
        assert!(!hand_over(
            Probe(drops.clone()),
            |_| false,
            || cleared.set(true)
        ));
        assert!(cleared.get(), "SDL is told to let go");
        assert_eq!(drops.get(), 1);

        // SDL keeps it and the platform refuses: clearing frees it through the cleanup.
        let kept = std::cell::Cell::new(std::ptr::null_mut());
        let set = |userdata| {
            kept.set(userdata);
            false
        };
        // SAFETY: what SDL_ClearClipboardData does with the data it holds.
        let clear = || unsafe { cleanup::<Probe>(kept.get()) };
        assert!(!hand_over(Probe(drops.clone()), set, clear));
        assert_eq!(drops.get(), 2);

        // Set: SDL frees it, when the next set or SDL_Quit cancels it.
        assert!(hand_over(
            Probe(drops.clone()),
            |userdata| {
                kept.set(userdata);
                true
            },
            || panic!("nothing to clear")
        ));
        assert_eq!(drops.get(), 2);
        unsafe { cleanup::<Probe>(kept.get()) };
        assert_eq!(drops.get(), 3);
    }

    #[test]
    fn copied_cells_go_as_text_and_a_browsers_picture_as_the_picture() {
        for text in ["Name\tScore\r\n", "3", "see https://a.example/ and more"] {
            assert!(goes_as_text(text), "{text:?}");
        }
        for text in ["", " \r\n", "https://a.example/b.png\r\n", "data:image/png;base64,AA"] {
            assert!(!goes_as_text(text), "{text:?}");
        }
    }

    #[test]
    fn broken_images_fail_loudly() {
        assert!(to_png(Local::Bmp(b"BM broken".to_vec())).is_err());
        assert!(from_png(b"\x89PNG\r\n\x1a\n broken").is_err());
    }

    #[test]
    fn prepare_png_with_hash_matches_pixel_hash_and_rejects_oversized_headers() {
        let png = encode_png(&picture()).unwrap();
        let (prepared, hash) = prepare_png_with_hash(&png).unwrap();
        assert_eq!(prepared.mime, WRITE_TYPE);
        assert_eq!(Some(hash), png_pixel_hash(&png));

        // Oversized IHDR dimensions (20000x20000 PNG bomb header) must be rejected before decode.
        let mut bomb = nightjar_core::http::PNG_SIGNATURE.to_vec();
        bomb.extend_from_slice(b"\0\0\0\x0dIHDR");
        bomb.extend_from_slice(&20_000u32.to_be_bytes());
        bomb.extend_from_slice(&20_000u32.to_be_bytes());
        bomb.extend_from_slice(&[8, 6, 0, 0, 0]);
        assert!(prepare_png_with_hash(&bomb).is_err());
        assert!(from_png(&bomb).is_err());
        assert_eq!(png_pixel_hash(&bomb), None);
    }

    #[test]
    fn a_bitmap_cut_short_in_its_header_fails_instead_of_panicking() {
        // A V4 BI_BITFIELDS header that says the pixels follow 12 bytes of masks, cut off
        // before the masks themselves.
        for len in 34..66 {
            let mut bmp = vec![0u8; len];
            bmp[..2].copy_from_slice(b"BM");
            bmp[10..14]
                .copy_from_slice(&(FILE_HEADER as u32 + V4_HEADER as u32 + 12).to_le_bytes());
            bmp[14..18].copy_from_slice(&(V4_HEADER as u32).to_le_bytes());
            bmp[30..34].copy_from_slice(&BI_BITFIELDS.to_le_bytes());
            assert!(to_png(Local::Bmp(bmp)).is_err(), "{len} bytes");
        }
    }
}
