//! Which picture numbers can belong to the stream. A number farther ahead than the host could
//! have sent since the last picture is left out, and a receiver that followed a wrong number goes
//! back to the stream's own. Only plain video asks: encrypted packets prove their number.
//!
//! A packet of the current picture or of one of the next [`AHEAD_PICTURES`] costs one
//! comparison ([`expected`]). Everything else here runs for the few other packets.

use super::LATE_PICTURES;

/// So far ahead a picture is always believed: two seconds at 500 fps, for packets that queued on
/// the way or in the socket and arrive in one burst.
const AHEAD_PICTURES: u32 = 1_000;
/// And so many more for each millisecond since the last picture began: twice 500 fps.
const AHEAD_PER_MS: u64 = 1;
/// So many pictures one after the other, with none of the current count arriving, are the stream.
const AGREEING_PICTURES: u32 = 4;
/// Pictures that look old must also go on for this long. A burst that a slow path hands over
/// late, or a repeated one, is over sooner or comes along with new pictures.
const AGREEING_US: u64 = 200_000;
/// The step within which two pictures belong together: half a second at 500 fps.
const AGREEING_STEP: u32 = 256;

/// Whether `frame` needs no further look.
#[inline(always)]
pub(super) fn expected(frame: u32, current: u32) -> bool {
    frame.wrapping_sub(current) <= AHEAD_PICTURES
}

/// What the receiver has taken so far. It changes with every packet taken into a new place, and
/// only then: giving up a picture leaves it alone.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Progress {
    /// The newest picture of which data arrived, 0 before the first.
    pub(super) newest: u32,
    /// When its latest block began.
    pub(super) since_us: u64,
    /// Packets of that block.
    pub(super) packets: u32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Verdict {
    /// Go on as always; a late packet is sorted out later.
    Take,
    Drop,
    /// The stream is at this picture: start over with it.
    Restart,
}

/// Pictures outside the expected range that follow one another.
#[derive(Clone, Copy, Debug)]
struct Run {
    since_us: u64,
    newest: u32,
    pictures: u32,
    progress: Progress,
}

#[derive(Default)]
pub(super) struct NumberCheck {
    run: Option<Run>,
}

impl NumberCheck {
    /// Judges a packet that is not [`expected`]. `starts` says whether it is its picture's first.
    #[cold]
    pub(super) fn judge(
        &mut self,
        frame: u32,
        current: u32,
        starts: bool,
        progress: Progress,
        now_us: u64,
    ) -> Verdict {
        if current.wrapping_sub(frame) <= LATE_PICTURES || progress.newest == 0 {
            return Verdict::Take;
        }
        let ahead = frame.wrapping_sub(current);
        let old = ahead > 0x7FFF_FFFF;
        let elapsed_ms = now_us.saturating_sub(progress.since_us) / 1_000;
        if !old && u64::from(ahead) <= u64::from(AHEAD_PICTURES) + elapsed_ms * AHEAD_PER_MS {
            return Verdict::Take;
        }
        let run = match &mut self.run {
            Some(run)
                if run.progress == progress
                    && (frame.wrapping_sub(run.newest) <= AGREEING_STEP
                        || run.newest.wrapping_sub(frame) <= AGREEING_STEP) =>
            {
                run
            }
            run => run.insert(Run {
                since_us: now_us,
                newest: frame,
                pictures: 1,
                progress,
            }),
        };
        let step = frame.wrapping_sub(run.newest);
        if (1..=AGREEING_STEP).contains(&step) {
            run.newest = frame;
            run.pictures += 1;
        }
        if starts
            && run.newest == frame
            && run.pictures >= AGREEING_PICTURES
            && (!old || now_us.saturating_sub(run.since_us) >= AGREEING_US)
        {
            self.run = None;
            return Verdict::Restart;
        }
        Verdict::Drop
    }
}
