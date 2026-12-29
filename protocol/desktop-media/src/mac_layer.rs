//! The Metal layer SDL draws the picture into on a Mac, an iPhone and an iPad, given back by HDR. On an
//! Apple TV the tvOS SDL patch restores the layer when its PQ renderer is destroyed.
//!
//! SDL keeps one layer for a window and uses it again for every Metal renderer it makes there. For HDR
//! it gives the layer 16-bit pixels, linear sRGB and the display's extended range, and for SDR it sets
//! nothing: an SDR picture after an HDR one was shown as if its values were linear, too bright and pale.

use std::ffi::c_void;
use std::ptr::NonNull;

use objc2::encode::{Encoding, RefEncode};
use objc2::msg_send;
use objc2::runtime::AnyObject;

/// What CoreGraphics' `CGColorSpaceRef` points to.
#[repr(C)]
pub(crate) struct CGColorSpace {
    _opaque: [u8; 0],
}

// SAFETY: Objective-C describes a `CGColorSpaceRef` as `^{CGColorSpace=}`.
unsafe impl RefEncode for CGColorSpace {
    const ENCODING_REF: Encoding = Encoding::Pointer(&Encoding::Struct("CGColorSpace", &[]));
}

/// `MTLPixelFormatBGRA8Unorm`, what a new layer has.
const BGRA8: usize = 80;

/// What tells an HDR picture's layer from an SDR one's.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct State {
    pub extended_range: bool,
    pub pixel_format: usize,
    pub names_a_color_space: bool,
}

/// How `layer` is set up now.
///
/// # Safety
/// `layer` is a live `CAMetalLayer`, and this is the thread that draws into it.
pub unsafe fn state(layer: NonNull<c_void>) -> State {
    let layer = layer.cast::<AnyObject>().as_ptr();
    // SAFETY: the caller's layer; these only read it.
    unsafe {
        let space: *mut CGColorSpace = msg_send![layer, colorspace];
        State {
            extended_range: msg_send![layer, wantsExtendedDynamicRangeContent],
            pixel_format: msg_send![layer, pixelFormat],
            names_a_color_space: !space.is_null(),
        }
    }
}

/// Sets a layer HDR has used back to how SDL found it at the start. Whether it was one.
///
/// # Safety
/// As for [`state`], and no HDR renderer draws into the layer any more.
pub unsafe fn leave_hdr(layer: NonNull<c_void>) -> bool {
    // SAFETY: the caller's layer.
    unsafe {
        if !state(layer).extended_range {
            return false;
        }
        let layer = layer.cast::<AnyObject>().as_ptr();
        let () = msg_send![layer, setWantsExtendedDynamicRangeContent: false];
        let () = msg_send![layer, setPixelFormat: BGRA8];
        let () = msg_send![layer, setColorspace: std::ptr::null_mut::<CGColorSpace>()];
    }
    true
}

#[cfg(test)]
mod tests {
    use objc2::class;
    use objc2::rc::autoreleasepool;

    use super::*;

    #[link(name = "CoreGraphics", kind = "framework")]
    unsafe extern "C" {
        static kCGColorSpaceExtendedLinearSRGB: *const c_void;
        fn CGColorSpaceCreateWithName(name: *const c_void) -> *mut CGColorSpace;
        fn CGColorSpaceRelease(space: *mut CGColorSpace);
    }

    /// What SDL's `METAL_CreateRenderer` sets for `SDL_COLORSPACE_SRGB_LINEAR`.
    unsafe fn enter_hdr(layer: NonNull<c_void>) {
        /// `MTLPixelFormatRGBA16Float`.
        const RGBA16F: usize = 115;
        let layer = layer.cast::<AnyObject>().as_ptr();
        // SAFETY: the caller's layer, which retains the space made here.
        unsafe {
            let () = msg_send![layer, setWantsExtendedDynamicRangeContent: true];
            let () = msg_send![layer, setPixelFormat: RGBA16F];
            let space = CGColorSpaceCreateWithName(kCGColorSpaceExtendedLinearSRGB);
            assert!(!space.is_null());
            let () = msg_send![layer, setColorspace: space];
            CGColorSpaceRelease(space);
        }
    }

    // SDL's layer needs no window for this.
    #[test]
    fn an_sdr_picture_after_an_hdr_one_has_the_layer_from_the_start() {
        // SAFETY: a layer made and released here, seen by this thread only.
        autoreleasepool(|_| unsafe {
            let made: *mut AnyObject = msg_send![class!(CAMetalLayer), new];
            let layer = NonNull::new(made).expect("a Metal layer").cast::<c_void>();
            let start = state(layer);
            assert!(!start.names_a_color_space);
            assert!(!leave_hdr(layer), "nothing to do at the start");
            enter_hdr(layer);
            let hdr = state(layer);
            assert!(hdr.extended_range && hdr.names_a_color_space, "{hdr:?}");
            assert!(leave_hdr(layer));
            assert_eq!(state(layer), start);
            assert!(!leave_hdr(layer), "once is enough");
            let () = msg_send![made, release];
        });
    }
}
