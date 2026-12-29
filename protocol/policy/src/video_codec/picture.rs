//! What a problem report says about a stream's picture, in the same words on every client: its
//! colour detail and depth, its HDR format, and why 4:4:4 that was asked for is not there.

use super::{VIDEO_FORMAT_MASK_10BIT, VIDEO_FORMAT_MASK_YUV444};

/// A stream's picture for [`report`]. Its texts are the app's own words, never a name or an address.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Picture<'a> {
    /// The negotiated `VIDEO_FORMAT_*` bit.
    pub format: u32,
    /// Packed full chroma: 4:4:4 carried in a 4:2:0 stream.
    pub packed: bool,
    /// The codec's own 4:4:4 was offered to the PC.
    pub offered_444: bool,
    /// Why the stream was started without 4:4:4 (`sharp_color::without_444`). None where nobody
    /// asked for it.
    pub without_444: Option<&'a str>,
    /// The HDR format, with the reason where it is less than what was asked for. None for SDR.
    pub hdr: Option<&'a str>,
}

impl<'a> Picture<'a> {
    /// Why a 4:2:0 picture is not the 4:4:4 that was asked for; None where nobody asked.
    pub fn why_not_444(&self) -> Option<&'a str> {
        if self.offered_444 {
            Some("the PC chose 4:2:0")
        } else {
            self.without_444
        }
    }
}

/// Such as "4:4:4 (packed) 10-bit, HDR10+" or "4:2:0 8-bit (4:4:4 not used: the PC chose 4:2:0), SDR".
pub fn report(picture: Picture) -> String {
    let depth = if picture.format & VIDEO_FORMAT_MASK_10BIT != 0 {
        "10-bit"
    } else {
        "8-bit"
    };
    let hdr = picture.hdr.unwrap_or("SDR");
    // Packed full chroma travels as 4:2:0, but the picture shown is 4:4:4.
    if picture.packed {
        return format!("4:4:4 (packed) {depth}, {hdr}");
    }
    if picture.format & VIDEO_FORMAT_MASK_YUV444 != 0 {
        return format!("4:4:4 {depth}, {hdr}");
    }
    match picture.why_not_444() {
        Some(why) => format!("4:2:0 {depth} (4:4:4 not used: {why}), {hdr}"),
        None => format!("4:2:0 {depth}, {hdr}"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::video_codec::{
        VIDEO_FORMAT_AV1_MAIN10, VIDEO_FORMAT_H265, VIDEO_FORMAT_H265_MAIN10,
        VIDEO_FORMAT_H265_REXT8_444, VIDEO_FORMAT_PYROWAVE_MAIN10_444,
    };

    #[test]
    fn a_report_says_how_the_picture_came_and_why_it_is_not_444() {
        // nightjar#360: packed 4:4:4 with HDR10+, of which a report only said "HDR on".
        let packed = Picture {
            format: VIDEO_FORMAT_H265_MAIN10,
            packed: true,
            hdr: Some("HDR10+"),
            ..Picture::default()
        };
        assert_eq!(report(packed), "4:4:4 (packed) 10-bit, HDR10+");
        let decoder = Some("this device decodes none");
        for (format, offered_444, without_444, hdr, says) in [
            (VIDEO_FORMAT_H265, false, None, None, "4:2:0 8-bit, SDR"),
            (
                VIDEO_FORMAT_AV1_MAIN10,
                false,
                None,
                Some("HLG"),
                "4:2:0 10-bit, HLG",
            ),
            (
                VIDEO_FORMAT_H265_REXT8_444,
                true,
                None,
                None,
                "4:4:4 8-bit, SDR",
            ),
            (
                VIDEO_FORMAT_PYROWAVE_MAIN10_444,
                false,
                None,
                Some("HDR10"),
                "4:4:4 10-bit, HDR10",
            ),
            (
                VIDEO_FORMAT_H265,
                false,
                decoder,
                None,
                "4:2:0 8-bit (4:4:4 not used: this device decodes none), SDR",
            ),
            (
                VIDEO_FORMAT_H265_MAIN10,
                true,
                None,
                Some("HDR10"),
                "4:2:0 10-bit (4:4:4 not used: the PC chose 4:2:0), HDR10",
            ),
        ] {
            let picture = Picture {
                format,
                packed: false,
                offered_444,
                without_444,
                hdr,
            };
            assert_eq!(report(picture), says);
        }
    }
}
