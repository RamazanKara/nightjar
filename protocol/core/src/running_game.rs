//! The Steam game that runs on the PC, for a device whose own Steam then uses that game's
//! controller layout. Only a launch that asked hears it, only about the game its own stream shows,
//! and only the number Steam gives the game in its store.

pub const RUNNING_GAME_MESSAGE_TYPE: u16 = 0x555D;
/// No host offers it before the launch, and every host ignores a parameter it does not know: the
/// stream's DESCRIBE says whether it took it.
pub const LAUNCH_PARAMETER: &str = "rlRunningGame";
const VERSION: u8 = 1;
/// Steam makes up numbers from here on for games that were added by hand. They differ on every
/// device.
const FIRST_MADE_UP: u32 = 0x8000_0000;

/// Whether a launch asked for it with [`LAUNCH_PARAMETER`].
pub fn requested(value: Option<&str>) -> bool {
    value == Some("1")
}

/// Whether `app` is a game's number in Steam's store, the same on every device.
pub fn is_store_number(app: u32) -> bool {
    (1..FIRST_MADE_UP).contains(&app)
}

/// The message for the Steam game `app`; none while no Steam game is known.
pub fn encode(app: Option<u32>) -> [u8; 5] {
    let app = app.filter(|app| is_store_number(*app)).unwrap_or(0);
    let mut bytes = [VERSION, 0, 0, 0, 0];
    bytes[1..].copy_from_slice(&app.to_le_bytes());
    bytes
}

/// What a host said: the game, or none that Steam knows. `None` for a message that is not
/// version 1. A later host may append fields.
pub fn decode(bytes: &[u8]) -> Option<Option<u32>> {
    let (&VERSION, rest) = bytes.split_first()? else {
        return None;
    };
    let app = u32::from_le_bytes(*rest.first_chunk()?);
    Some(is_store_number(app).then_some(app))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_game_and_no_game_arrive_as_they_were_sent() {
        for app in [None, Some(620), Some(FIRST_MADE_UP - 1)] {
            assert_eq!(decode(&encode(app)), Some(app));
        }
        // A game added by hand has another number on every device.
        assert_eq!(decode(&encode(Some(2_476_007_538))), Some(None));
        assert_eq!(decode(&[1, 0xFF, 0xFF, 0xFF, 0xFF]), Some(None));
    }

    #[test]
    fn a_short_or_newer_message_says_nothing_and_a_longer_one_is_read() {
        for bytes in [&[][..], &[1], &[1, 0x6C, 2, 0], &[2, 0x6C, 2, 0, 0]] {
            assert_eq!(decode(bytes), None);
        }
        assert_eq!(decode(&[1, 0x6C, 2, 0, 0, 9]), Some(Some(620)));
    }

    #[test]
    fn only_the_asked_value_asks() {
        assert!(requested(Some("1")));
        assert!(!requested(Some("0")) && !requested(None));
    }
}
