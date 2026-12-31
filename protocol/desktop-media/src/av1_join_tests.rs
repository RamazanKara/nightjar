//! Every shape of a frame in two parts, and everything that must stay as it came.

use super::join_split_frame;

const DELIMITER: &[u8] = &[0x12, 0];
const SEQUENCE: &[u8] = &[0x0A, 2, 0xAA, 0xBB];
const LIGHT_LEVEL: &[u8] = &[0x2A, 3, 1, 2, 0x80];

fn join(parts: &[&[u8]]) -> Option<Vec<u8>> {
    let unit = parts.concat();
    // Left over from the frame before.
    let mut head = vec![9; 40];
    let picture = join_split_frame(&unit, &mut head)?;
    assert_eq!(
        picture.as_ptr_range().end,
        unit.as_ptr_range().end,
        "borrowed"
    );
    let joined = [&head, picture].concat();
    assert!(joined.len() <= unit.len());
    Some(joined)
}

#[test]
fn the_stop_bit_goes_and_only_the_bytes_that_held_nothing_else() {
    for (header, expected) in [
        // The stop bit follows real bits, which stay even when they are all zero.
        (
            &[0x1A, 2, 0x10, 0x88][..],
            &[0x32, 5, 0x10, 0x80, 7, 0, 0x80][..],
        ),
        (&[0x1A, 2, 0x10, 0x40], &[0x32, 5, 0x10, 0x00, 7, 0, 0x80]),
        (&[0x1A, 2, 0x10, 0x01], &[0x32, 5, 0x10, 0x00, 7, 0, 0x80]),
        // The header filled its last byte: the stop bit has one of its own.
        (&[0x1A, 2, 0x10, 0x80], &[0x32, 4, 0x10, 7, 0, 0x80]),
        // A length that counts zeros behind the stop bit.
        (
            &[0x1A, 4, 0x10, 0x88, 0, 0],
            &[0x32, 5, 0x10, 0x80, 7, 0, 0x80],
        ),
        (&[0x1A, 4, 0x10, 0x80, 0, 0], &[0x32, 4, 0x10, 7, 0, 0x80]),
        // Lengths written with more bytes than they need.
        (
            &[0x1A, 0x82, 0x80, 0, 0x10, 0x88],
            &[0x32, 5, 0x10, 0x80, 7, 0, 0x80],
        ),
    ] {
        // The picture data ends as it likes: its zeros and bits are not touched.
        for tiles in [&[0x22, 3, 7, 0, 0x80][..], &[0x22, 0x83, 0, 7, 0, 0x80]] {
            let joined = join(&[DELIMITER, SEQUENCE, header, tiles]).expect("two parts");
            assert_eq!(
                joined,
                [SEQUENCE, expected].concat(),
                "{header:x?} {tiles:x?}"
            );
        }
    }
}

#[test]
fn metadata_moves_ahead_and_long_frames_get_a_long_length() {
    let mut tiles = vec![0x22, 0xAC, 0x02];
    tiles.extend((0..300).map(|i| i as u8));
    let hdr10_plus = [&[0x2A, 0x80 | 72, 4][..], &[4; 584]].concat();
    let header = [0x1A, 2, 0x10, 0x88];
    let joined = join(&[
        DELIMITER,
        SEQUENCE,
        LIGHT_LEVEL,
        &header,
        &hdr10_plus,
        LIGHT_LEVEL,
        &tiles,
    ]);
    let frame = [&[0x32, 0xAE, 0x02, 0x10, 0x80][..], &tiles[3..]].concat();
    assert_eq!(
        joined.expect("two parts"),
        [SEQUENCE, LIGHT_LEVEL, &hdr10_plus, LIGHT_LEVEL, &frame].concat()
    );
}

#[test]
fn the_layer_of_the_frame_stays_and_must_match() {
    let tiles = [0x26, 0x20, 1, 7];
    assert_eq!(
        join(&[&[0x1E, 0x20, 1, 0x18], &tiles]),
        Some(vec![0x36, 0x20, 2, 0x10, 7])
    );
    assert_eq!(
        join(&[&[0x1E, 0x28, 1, 0x18], &tiles]),
        None,
        "another layer"
    );
    assert_eq!(
        join(&[&[0x1A, 1, 0x18], &tiles]),
        None,
        "a layer on one part only"
    );
}

#[test]
fn whole_and_unclear_units_stay_as_they_are() {
    let (header, tiles) = (&[0x1A, 1, 0x18][..], &[0x22, 1, 7][..]);
    assert!(join(&[header, tiles]).is_some());
    for (what, parts) in [
        ("nothing", &[][..]),
        (
            "a whole frame",
            &[DELIMITER, SEQUENCE, LIGHT_LEVEL, &[0x32, 2, 0x10, 7]],
        ),
        (
            "a whole frame and more tiles",
            &[&[0x32, 2, 0x10, 7], tiles],
        ),
        (
            "a header alone, which shows an earlier frame",
            &[DELIMITER, header],
        ),
        ("tiles alone", &[DELIMITER, tiles]),
        ("tiles ahead of the header", &[tiles, header]),
        ("two tile groups", &[header, tiles, tiles]),
        ("two frames", &[header, tiles, header, tiles]),
        ("two headers", &[header, header, tiles]),
        ("a repeated header", &[header, &[0x3A, 1, 0x18], tiles]),
        ("a sequence header in between", &[header, SEQUENCE, tiles]),
        ("a delimiter in between", &[header, DELIMITER, tiles]),
        (
            "a delimiter behind the sequence header",
            &[SEQUENCE, DELIMITER, header, tiles],
        ),
        ("something behind the tiles", &[header, tiles, LIGHT_LEVEL]),
        ("a header of zeros", &[&[0x1A, 2, 0, 0], tiles]),
        ("a header of a stop bit", &[&[0x1A, 2, 0x80, 0], tiles]),
        ("an empty header", &[&[0x1A, 0], tiles]),
        ("tiles without a length", &[header, &[0x20, 7]]),
        ("tiles longer than the unit", &[header, &[0x22, 2, 7]]),
        ("a length without an end", &[header, &[0x22, 0x80]]),
        ("a cut layer byte", &[header, &[0x26]]),
        ("the forbidden bit", &[header, &[0xA2, 1, 7]]),
    ] {
        assert_eq!(join(parts), None, "{what}");
    }
}
