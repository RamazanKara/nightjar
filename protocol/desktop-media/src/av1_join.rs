//! AV1 frames whose header and picture data arrive as two units, joined into one.
//!
//! The standard allows both shapes: one `OBU_FRAME`, or an `OBU_FRAME_HEADER` followed by an
//! `OBU_TILE_GROUP`. Apple's VideoToolbox answers the second with `kVTVideoDecoderMalfunctionErr`
//! (-12911), and the picture stays black: on macOS 27.3 where HDR metadata stands between the two
//! parts, on an M4 of 2026 for every such frame (V+ PC's report). Some NVIDIA encoders write it
//! for HDR. Both ways to VideoToolbox, the direct one and FFmpeg's, join such a frame first.
//!
//! Ported from `app/streaming/video/av1obu.cpp` of Moonlight V+ PC
//! (<https://github.com/qiin2333/moonlight-qt>, pull request 168, commit 2a2b9a8d) by qiin2333
//! and contributors, GPL-3.0. Changed on 2026-12-31 for Nightjar by RamazanKara's Rubylight
//! (<https://github.com/RamazanKara/Rubylight>, formerly Butterpollo): the picture data stays
//! where it is and only the few bytes ahead of it are written anew.

const TEMPORAL_DELIMITER: u8 = 2;
const FRAME_HEADER: u8 = 3;
const TILE_GROUP: u8 = 4;
const METADATA: u8 = 5;
const FRAME: u8 = 6;
const REDUNDANT_FRAME_HEADER: u8 = 7;
const TILE_LIST: u8 = 8;

/// One OBU: `start` is its header, `size_at` its length field, `payload..end` its content.
#[derive(Clone, Copy)]
struct Obu {
    start: usize,
    size_at: usize,
    payload: usize,
    end: usize,
}

/// Reads an unsigned LEB128 number: its value and the bytes it takes (at most 8, AV1 4.10.5).
pub(crate) fn read_leb128(data: &[u8]) -> Option<(usize, usize)> {
    let mut value: u64 = 0;
    for (i, &byte) in data.iter().take(8).enumerate() {
        value |= u64::from(byte & 0x7F) << (i * 7);
        if byte & 0x80 == 0 {
            return usize::try_from(value).ok().map(|value| (value, i + 1));
        }
    }
    None
}

fn write_leb128(out: &mut Vec<u8>, mut value: usize) {
    while value > 0x7F {
        out.push(value as u8 | 0x80);
        value >>= 7;
    }
    out.push(value as u8);
}

/// The OBU at `start`, unless it is broken or has no length of its own.
fn obu_at(unit: &[u8], start: usize) -> Option<Obu> {
    let header = *unit.get(start)?;
    if header & 0x80 != 0 || header & 0x02 == 0 {
        return None;
    }
    let size_at = start + 1 + usize::from(header & 0x04 != 0);
    let (size, used) = read_leb128(unit.get(size_at..)?)?;
    let payload = size_at + used;
    let end = payload.checked_add(size).filter(|&end| end <= unit.len())?;
    Some(Obu {
        start,
        size_at,
        payload,
        end,
    })
}

/// Joins the one frame of `unit` when its header and its picture data are apart. `head` gets
/// everything ahead of the picture data, which is returned as it lies in `unit`: the decoder's
/// unit is `head` followed by it, never longer than `unit` and without the temporal delimiter.
///
/// `None` leaves `unit` as it is: a whole frame, more than one frame or tile group, anything but
/// metadata between the two parts, or a unit that does not read as one.
pub(crate) fn join_split_frame<'a>(unit: &'a [u8], head: &mut Vec<u8>) -> Option<&'a [u8]> {
    let mut first = 0;
    let mut header: Option<Obu> = None;
    let mut at = 0;
    let (header, tiles) = loop {
        let obu = obu_at(unit, at)?;
        match ((unit[at] >> 3) & 0x0F, header) {
            // Whole frames, the usual stream, are known here after a header or two.
            (FRAME | REDUNDANT_FRAME_HEADER | TILE_LIST, _) => return None,
            (TEMPORAL_DELIMITER, None) if at == first => first = obu.end,
            (FRAME_HEADER, None) => header = Some(obu),
            (TILE_GROUP, Some(header)) => break (header, obu),
            (TEMPORAL_DELIMITER | TILE_GROUP, None) => return None,
            (_, None) | (METADATA, Some(_)) => {}
            (_, Some(_)) => return None,
        }
        at = obu.end;
    };
    // Both parts must belong to the same layer: the joined frame has one header for them.
    let layer = |obu: Obu| (unit[obu.start] & 0x04, &unit[obu.start + 1..obu.size_at]);
    if tiles.end != unit.len() || layer(header) != layer(tiles) {
        return None;
    }
    // On its own the frame header ends with a stop bit and zeros, whole bytes of them if its
    // length says so. In a joined frame zeros only fill its last byte. So the stop bit goes, and
    // every byte that held nothing else: 0x80 is a stop bit alone, 0x40 follows a real bit.
    let content = &unit[header.payload..header.end];
    let last = content.iter().rposition(|&byte| byte != 0)?;
    let (whole, stop) = (&content[..last], content[last]);
    let rest = (stop != 0x80).then_some(stop & (stop - 1));
    let length = whole.len() + usize::from(rest.is_some());
    if length == 0 {
        return None;
    }
    let picture = &unit[tiles.payload..tiles.end];
    head.clear();
    head.extend_from_slice(&unit[first..header.start]);
    // HDR metadata between the two parts moves ahead of the frame, where HDR10+ wants it anyway.
    head.extend_from_slice(&unit[header.end..tiles.start]);
    head.push(unit[header.start] & !0x78 | FRAME << 3);
    head.extend_from_slice(&unit[header.start + 1..header.size_at]);
    write_leb128(head, length + picture.len());
    head.extend_from_slice(whole);
    head.extend(rest);
    Some(picture)
}

#[cfg(test)]
#[path = "av1_join_tests.rs"]
mod tests;
