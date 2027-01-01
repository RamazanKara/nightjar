//! Annex B NAL parsing and key-frame payload splitting for H.264 and HEVC.
//!
//! Ported from moonlight-common-c's `VideoDepacketizer.c` (GPL-3.0, Cameron Gutman and
//! contributors).

use std::ops::Range;

use super::{Depacketizer, Desc};
use crate::gamestream::video::{BufferType, Codec, FrameBuffer, FrameType};

const H264_NAL_TYPE_SEI: u8 = 6;
const H264_NAL_TYPE_SPS: u8 = 7;
const H264_NAL_TYPE_PPS: u8 = 8;
const H264_NAL_TYPE_AUD: u8 = 9;
const HEVC_NAL_TYPE_VPS: u8 = 32;
const HEVC_NAL_TYPE_SPS: u8 = 33;
const HEVC_NAL_TYPE_PPS: u8 = 34;
const HEVC_NAL_TYPE_AUD: u8 = 35;
const HEVC_NAL_TYPE_SEI: u8 = 39;

impl Depacketizer {
    // Annex B parsing. `data` is the payload after the video packet header.

    /// The length of the start code at `d` (3 or 4), only if a NAL type byte follows it.
    pub(super) fn start_sequence(data: &[u8], d: Desc) -> Option<usize> {
        if d.length <= 3 {
            return None;
        }
        let at = d.offset;
        if data[at] == 0 && data[at + 1] == 0 {
            if data[at + 2] == 0 {
                if d.length > 4 && data[at + 3] == 1 {
                    return Some(4);
                }
            } else if data[at + 2] == 1 {
                return Some(3);
            }
        }
        None
    }

    fn nal_type(&self, data: &[u8], d: Desc) -> Option<u8> {
        let seq = Self::start_sequence(data, d)?;
        let byte = data[d.offset + seq];
        Some(match self.codec {
            Codec::H264 => byte & 0x1F,
            _ => (byte & 0x7E) >> 1,
        })
    }

    fn nal_is(&self, data: &[u8], d: Desc, h264: u8, hevc: u8) -> bool {
        match self.codec {
            Codec::H264 => self.nal_type(data, d) == Some(h264),
            Codec::Hevc => self.nal_type(data, d) == Some(hevc),
            Codec::Opaque => false,
        }
    }

    fn is_seq_reference_frame_start(&self, data: &[u8], d: Desc) -> bool {
        match (self.codec, self.nal_type(data, d)) {
            (Codec::H264, Some(t)) => t == 5,
            (Codec::Hevc, Some(t)) => (16..=21).contains(&t),
            _ => false,
        }
    }

    /// Whether `d` starts with coded picture data, of a key frame or not.
    fn is_slice(&self, data: &[u8], d: Desc) -> bool {
        match (self.codec, self.nal_type(data, d)) {
            (Codec::H264, Some(t)) => (1..=5).contains(&t),
            (Codec::Hevc, Some(t)) => t < HEVC_NAL_TYPE_VPS,
            _ => false,
        }
    }

    pub(super) fn is_access_unit_delimiter(&self, data: &[u8], d: Desc) -> bool {
        self.nal_is(data, d, H264_NAL_TYPE_AUD, HEVC_NAL_TYPE_AUD)
    }

    pub(super) fn is_sei_nal(&self, data: &[u8], d: Desc) -> bool {
        self.nal_is(data, d, H264_NAL_TYPE_SEI, HEVC_NAL_TYPE_SEI)
    }

    pub(super) fn is_picture_parameter_set_nal(&self, data: &[u8], d: Desc) -> bool {
        self.nal_is(data, d, H264_NAL_TYPE_PPS, HEVC_NAL_TYPE_PPS)
    }

    pub(super) fn is_idr_frame_start(&self, data: &[u8], d: Desc) -> bool {
        self.nal_is(data, d, H264_NAL_TYPE_SPS, HEVC_NAL_TYPE_VPS)
    }

    /// Advances to the next start code, or to the end.
    pub(super) fn skip_to_next_nal_or_end(data: &[u8], d: &mut Desc) {
        if let Some(seq) = Self::start_sequence(data, *d) {
            d.offset += seq;
            d.length -= seq;
        }
        let end = d.offset + d.length;
        let mut pos = d.offset;
        // Any valid start code requires at least 4 remaining bytes (`00 00 01 <nal>`) and
        // starts with `0x00`; jump directly between zero bytes instead of scanning byte-by-byte.
        while end.saturating_sub(pos) > 3 {
            let Some(rel) = data[pos..end - 3].iter().position(|&b| b == 0) else {
                break;
            };
            pos += rel;
            let candidate = Desc {
                offset: pos,
                length: end - pos,
            };
            if Self::start_sequence(data, candidate).is_some() {
                d.offset = pos;
                d.length = end - pos;
                return;
            }
            pos += 1;
        }
        d.offset = end;
        d.length = 0;
    }

    fn buffer_type(&self, fragment: &[u8]) -> BufferType {
        if self.codec == Codec::Opaque {
            return BufferType::PicData;
        }
        let d = Desc {
            offset: 0,
            length: fragment.len(),
        };
        match (self.codec, self.nal_type(fragment, d)) {
            (Codec::H264, Some(H264_NAL_TYPE_SPS)) => BufferType::Sps,
            (Codec::H264, Some(H264_NAL_TYPE_PPS)) => BufferType::Pps,
            (Codec::Hevc, Some(HEVC_NAL_TYPE_SPS)) => BufferType::Sps,
            (Codec::Hevc, Some(HEVC_NAL_TYPE_PPS)) => BufferType::Pps,
            (Codec::Hevc, Some(HEVC_NAL_TYPE_VPS)) => BufferType::Vps,
            _ => BufferType::PicData,
        }
    }

    pub(super) fn queue_fragment(&mut self, fragment: &[u8]) {
        let kind = self.buffer_type(fragment);
        let start = self.data.len();
        self.data.extend_from_slice(fragment);
        self.buffers.push(FrameBuffer {
            kind,
            range: start..self.data.len(),
        });
    }

    /// Takes ownership of a whole-frame buffer by swapping it into `self.data` without copying.
    pub(super) fn queue_owned_fragment(&mut self, fragment: &mut Vec<u8>) {
        debug_assert!(self.data.is_empty());
        let kind = self.buffer_type(fragment);
        std::mem::swap(&mut self.data, fragment);
        let end = self.data.len();
        self.buffers.push(FrameBuffer {
            kind,
            range: 0..end,
        });
    }

    fn accept_key_slice(&mut self) {
        self.waiting_for_idr_frame = false;
        self.waiting_for_ref_inval_frame = false;
        self.waiting_for_next_successful_frame = false;
        self.frame_type = FrameType::Idr;
    }

    /// Long parameter sets or SEI can push the first slice of a key frame, or part of its start
    /// code, past the first packet. Now that all its bytes are there, take them apart.
    /// The headers alone do not prove this is a recovery picture.
    pub(super) fn finish_split_headers(&mut self) {
        if !std::mem::take(&mut self.split_headers) {
            return;
        }
        let whole = std::mem::take(&mut self.data);
        self.data.reserve(whole.len());
        self.buffers.clear();
        let cur = Desc {
            offset: 0,
            length: whole.len(),
        };
        self.process_avc_hevc_payload_slow(&whole, cur, 0..0, true);
    }

    /// The first packet of an H.264 or HEVC key frame, or the `whole` frame: parameter sets
    /// padded apart, then the picture data to the end. Prefix SEI (`sei`, the run before the
    /// parameter sets, and any between them) goes with the picture data, after every
    /// parameter set: renderers hand parameter sets to the decoder on their own, so picture
    /// data before one would be overwritten. A packet that ends before the first slice may have
    /// cut a header in two: its bytes stay as they are until [`Self::finish_split_headers`].
    pub(super) fn process_avc_hevc_payload_slow(
        &mut self,
        data: &[u8],
        mut cur: Desc,
        sei: Range<usize>,
        whole: bool,
    ) {
        let headers = sei.start;
        let (bytes_before, buffers_before) = (self.data.len(), self.buffers.len());
        let mut has_slice = false;
        let mut held = std::mem::take(&mut self.held);
        held.clear();
        if !sei.is_empty() {
            held.push(sei);
        }
        while cur.length != 0 {
            if Self::start_sequence(data, cur).is_none() {
                Self::skip_to_next_nal_or_end(data, &mut cur);
            }
            while self.is_access_unit_delimiter(data, cur) {
                Self::skip_to_next_nal_or_end(data, &mut cur);
            }
            if self.is_sei_nal(data, cur) {
                let start = cur.offset;
                Self::skip_to_next_nal_or_end(data, &mut cur);
                held.push(start..cur.offset);
                continue;
            }

            let start = cur.offset;
            has_slice = has_slice || self.is_slice(data, cur);
            let mut contains_pic_data = false;
            if self.is_seq_reference_frame_start(data, cur) {
                self.accept_key_slice();
                contains_pic_data = true;
            }

            if contains_pic_data {
                cur.offset += cur.length;
                cur.length = 0;
            } else {
                Self::skip_to_next_nal_or_end(data, &mut cur);
            }
            let fragment = &data[start..cur.offset];
            if self.buffer_type(fragment) == BufferType::PicData {
                for range in held.drain(..) {
                    self.queue_fragment(&data[range]);
                }
            }
            self.queue_fragment(fragment);
        }
        if !whole && !has_slice {
            held.clear();
            self.held = held;
            self.data.truncate(bytes_before);
            self.buffers.truncate(buffers_before);
            self.queue_fragment(&data[headers..]);
            self.split_headers = true;
            return;
        }
        for range in held.drain(..) {
            self.queue_fragment(&data[range]);
        }
        self.held = held;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn reference_skip(data: &[u8], d: &mut Desc) {
        if let Some(seq) = Depacketizer::start_sequence(data, *d) {
            d.offset += seq;
            d.length -= seq;
        }
        while Depacketizer::start_sequence(data, *d).is_none() {
            if d.length == 0 {
                return;
            }
            d.offset += 1;
            d.length -= 1;
        }
    }

    #[test]
    fn skip_to_next_nal_matches_bytewise_reference_on_edge_cases() {
        let cases: &[&[u8]] = &[
            &[],
            &[0],
            &[0, 0],
            &[0, 0, 1],
            &[0, 0, 0, 1],
            &[0, 0, 1, 0x67],
            &[0, 0, 0, 1, 0x67],
            &[0, 0, 0, 0, 1, 0x65],
            &[0, 0, 0, 0, 0, 1, 0x65],
            &[0xFF, 0, 0, 1, 0x67, 0xAA, 0xBB, 0, 0, 0, 1, 0x68, 0, 0, 1],
            &[0, 0, 1, 0x67, 0, 0, 1, 0x68, 0, 0, 0, 1, 0x65, 0x11],
            &[0, 0, 2, 0, 0, 0, 2, 0, 0, 1, 0x40, 0x01, 0, 0, 0, 1],
        ];
        for case in cases {
            for start in 0..=case.len() {
                for end in start..=case.len() {
                    let mut fast = Desc {
                        offset: start,
                        length: end - start,
                    };
                    let mut slow = fast;
                    Depacketizer::skip_to_next_nal_or_end(case, &mut fast);
                    reference_skip(case, &mut slow);
                    assert_eq!(
                        (fast.offset, fast.length),
                        (slow.offset, slow.length),
                        "mismatch on case={case:?} start={start} end={end}"
                    );
                }
            }
        }
    }
}
