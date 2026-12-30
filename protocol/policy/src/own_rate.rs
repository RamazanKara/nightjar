//! Which bitrate is the stream's own, from the PC's answer to the question the apps ask at the
//! start (0x553C with nothing to change). Keep my bitrate, a cut's way back and the offer to keep
//! a bitrate set by hand count from it.
//!
//! On a connection that measured slow the PC starts lower and climbs back without a word. An
//! answer in between has that lower number as what the stream runs at, and from 8.3 on the
//! stream's own beside it. A limit that stays, such as a maximum set in the console, is in both.

/// What the stream goes on from.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct OwnRate {
    /// The stream's own bitrate as the PC counts it; 0: the answer has none to use, so the one
    /// the stream was launched with stands.
    pub kbps: u32,
    /// The PC counts a bitrate change as it counts a launch's bitrate, so one set by hand gives the
    /// next start the same picture. Rubylight 6.0.1 and older name their encoder's own, which
    /// leaves out error correction and sound: kept for a start it would look worse.
    pub counts_as_start: bool,
    /// The PC names its stream's own bitrate, so it may run below it without a word: automatic
    /// bitrate asks what it runs at before its first change ([`crate::client_hint::Bitrate::ask_first`]).
    pub ask_first: bool,
}

/// `running_kbps` and `own_kbps` are the answer's (`own_kbps` 0 from a PC before 8.3),
/// `launched_kbps` what the stream was launched with. `may_hold_cut`: the PC may have lowered the
/// bitrate before it answered, which only an own bitrate beside it tells apart.
pub fn own_rate(
    running_kbps: u32,
    own_kbps: u32,
    launched_kbps: u32,
    may_hold_cut: bool,
) -> OwnRate {
    // The PC never runs above the stream's own: such an answer is read as an older PC's.
    let ask_first = own_kbps > 0 && own_kbps >= running_kbps;
    let kbps = if ask_first {
        own_kbps
    } else if may_hold_cut {
        0
    } else {
        running_kbps
    };
    OwnRate {
        kbps,
        // But for rounding.
        counts_as_start: kbps > 0 && u64::from(kbps) * 20 >= u64::from(launched_kbps) * 19,
        ask_first,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rate(kbps: u32, counts_as_start: bool) -> OwnRate {
        OwnRate {
            kbps,
            counts_as_start,
            ask_first: false,
        }
    }

    fn named(kbps: u32, counts_as_start: bool) -> OwnRate {
        OwnRate {
            ask_first: true,
            ..rate(kbps, counts_as_start)
        }
    }

    #[test]
    fn a_careful_start_leaves_the_stream_its_own_bitrate() {
        for may_hold_cut in [false, true] {
            assert_eq!(
                own_rate(14_000, 28_000, 28_000, may_hold_cut),
                named(28_000, true)
            );
        }
    }

    #[test]
    fn a_limit_that_stays_is_the_streams_own_also_under_a_careful_start() {
        assert_eq!(
            own_rate(20_000, 20_000, 28_000, false),
            named(20_000, false)
        );
        assert_eq!(
            own_rate(14_000, 20_000, 28_000, false),
            named(20_000, false)
        );
    }

    #[test]
    fn an_own_bitrate_below_what_runs_is_not_believed() {
        assert_eq!(own_rate(28_000, 14_000, 28_000, false), rate(28_000, true));
        assert_eq!(own_rate(28_000, 14_000, 28_000, true), rate(0, false));
        assert_eq!(own_rate(0, 28_000, 28_000, false), named(28_000, true));
    }

    #[test]
    fn an_older_pc_names_only_what_it_runs_at() {
        for (running, counts) in [
            (20_000, true),
            (19_990, true),
            // Rubylight 6.0.1 names its encoder's.
            (14_988, false),
            (0, false),
        ] {
            assert_eq!(own_rate(running, 0, 20_000, false), rate(running, counts));
        }
        assert_eq!(own_rate(12_000, 0, 20_000, true), rate(0, false));
        let most = 8_000_000;
        assert_eq!(own_rate(most, 0, most, false), rate(most, true));
    }
}
