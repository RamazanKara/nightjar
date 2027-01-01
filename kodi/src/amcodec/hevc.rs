//! HEVC Annex-B slice counting and TV-stick multi-slice kernel-panic guard.
//!
//! Amlogic TV-stick kernels can panic when handed an HEVC picture split across multiple
//! slice segment (VCL) NAL units. [`enforce_single_slice_guard`] rejects such access units
//! before they reach `/dev/amstream_hevc_frame`. It is enabled by default in
//! [`super::Decoder`].
//!
//! Full 16-bit POC widening and single-current RPS recoding are deferred behind the
//! [`HevcRecoder`] trait so Slice 2 stays standalone and dependency-free.

use std::borrow::Cow;
use std::io::{Error, ErrorKind, Result};

/// Optional HEVC access-unit recoder hook (used later when a full bitstream parser is linked).
pub trait HevcRecoder: Send {
    /// Recode `au` in place or into an owned buffer; `None` rejects the unit until the next IDR.
    fn recode<'a>(&mut self, au: &'a [u8]) -> Option<Cow<'a, [u8]>>;
    /// Reset parser state after a decoder reopen.
    fn reset(&mut self);
    /// Whether a keyframe should be requested from the host soon.
    fn refresh_due(&mut self) -> bool {
        false
    }
}

/// Count VCL (slice segment) NAL units (`nal_unit_type < 32`) in an Annex-B HEVC access unit.
///
/// Recognizes both 3-byte (`00 00 01`) and 4-byte (`00 00 00 01`) start codes. Parameter sets
/// (VPS=32, SPS=33, PPS=34), AUD (35), and SEI (39/40) are ignored.
pub fn vcl_nals(au: &[u8]) -> usize {
    let mut count = 0usize;
    let mut i = 0usize;
    let len = au.len();

    while i + 3 <= len {
        let start_len = if au[i] == 0 && au[i + 1] == 0 && au[i + 2] == 1 {
            3
        } else if i + 4 <= len && au[i] == 0 && au[i + 1] == 0 && au[i + 2] == 0 && au[i + 3] == 1 {
            4
        } else {
            i += 1;
            continue;
        };

        let nal_start = i + start_len;
        if let Some(&header) = au.get(nal_start) {
            let nal_type = (header >> 1) & 0x3f;
            if nal_type < 32 {
                count += 1;
            }
        }
        i = nal_start.saturating_add(1);
    }

    count
}

/// Reject multi-slice HEVC pictures (`vcl_nals(au) > 1`) that can panic Amlogic TV-stick kernels.
pub fn enforce_single_slice_guard(au: &[u8]) -> Result<()> {
    let slices = vcl_nals(au);
    if slices > 1 {
        return Err(Error::new(
            ErrorKind::InvalidData,
            format!("HEVC picture has {slices} slices (rejected by TV-stick kernel-panic guard)"),
        ));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn nal4(nal_type: u8, payload: &[u8]) -> Vec<u8> {
        let mut out = vec![0, 0, 0, 1, nal_type << 1, 1];
        out.extend_from_slice(payload);
        out
    }

    fn nal3(nal_type: u8, payload: &[u8]) -> Vec<u8> {
        let mut out = vec![0, 0, 1, nal_type << 1, 1];
        out.extend_from_slice(payload);
        out
    }

    #[test]
    fn single_slice_idr_with_param_sets_passes_guard() {
        let mut au = Vec::new();
        au.extend(nal4(32, &[0xaa])); // VPS
        au.extend(nal4(33, &[0xbb])); // SPS
        au.extend(nal4(34, &[0xcc])); // PPS
        au.extend(nal4(39, &[0xdd])); // PREFIX_SEI
        au.extend(nal3(19, &[0x11, 0x22])); // IDR_W_RADL
        assert_eq!(vcl_nals(&au), 1);
        assert!(enforce_single_slice_guard(&au).is_ok());
    }

    #[test]
    fn multi_slice_hevc_is_rejected_by_guard() {
        let mut au = Vec::new();
        au.extend(nal4(33, &[0xbb])); // SPS
        au.extend(nal4(1, &[0x01])); // TRAIL_R slice 1
        au.extend(nal3(1, &[0x02])); // TRAIL_R slice 2
        assert_eq!(vcl_nals(&au), 2);
        let err = enforce_single_slice_guard(&au).expect_err("must reject multi-slice HEVC");
        assert_eq!(err.kind(), ErrorKind::InvalidData);
        assert!(err.to_string().contains("2 slices"));
    }

    #[test]
    fn param_sets_only_has_zero_vcl_nals() {
        let mut au = Vec::new();
        au.extend(nal4(32, &[0x00]));
        au.extend(nal4(33, &[0x00]));
        au.extend(nal4(34, &[0x00]));
        assert_eq!(vcl_nals(&au), 0);
        assert!(enforce_single_slice_guard(&au).is_ok());
    }

    #[test]
    fn trailing_start_code_without_header_is_safe() {
        assert_eq!(vcl_nals(&[0, 0, 1]), 0);
        assert_eq!(vcl_nals(&[0, 0, 0, 1]), 0);
        assert_eq!(vcl_nals(&[]), 0);
    }
}
