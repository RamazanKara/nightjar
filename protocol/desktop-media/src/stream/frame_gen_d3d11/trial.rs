//! Which search this PC uses: each one gets the contract's test pictures through the same passes
//! as a stream's, then its time at the stream's size, on a thread and a device of its own. The
//! stream plays on meanwhile, and no answer means no predicted pictures, not a late one.

use std::time::{Duration, Instant};

use windows::Win32::Graphics::Direct3D11::*;

use nightjar_core::frame_gen::{
    self, BLOCK, MIN_RIGHT, Method, Search, TEST_HEIGHT, TEST_WIDTH, Trial, choose, score_at,
    search_sizes, test_size, try_sizes,
};

use super::aside::Coming;
use super::{Engine, Finder, Source, blocks, draw, passes};
use crate::motion_search::d3d11::{STUCK, TIMED, beside, fail, read, upload};
use crate::motion_search::{d3d12, nvof};

/// The searches Windows can have, the likely fastest first.
pub const SEARCHES: [Search; 3] = [
    Search::NvidiaOpticalFlow,
    Search::Direct3D12,
    Search::Shader,
];

/// Those that `method` lets a stream try. The rest is not even opened.
fn searches(method: Method) -> Vec<Search> {
    (SEARCHES.into_iter())
        .filter(|&search| method.tries(search))
        .collect()
}

/// Makes `search` for pictures of `size` on `device`.
///
/// # Safety
/// `device` is live.
unsafe fn finder(
    search: Search,
    device: &ID3D11Device,
    size: (u32, u32),
) -> Result<Finder, String> {
    // SAFETY: the caller's contract.
    unsafe {
        match search {
            Search::Shader => Ok(Finder::Shader),
            Search::Direct3D12 => Ok(Finder::Driver(Box::new(d3d12::Estimator::new(
                device, size,
            )?))),
            Search::NvidiaOpticalFlow => Ok(Finder::Driver(Box::new(nvof::d3d11::Flow::new(
                device, size,
            )?))),
            other => Err(format!("{} is not for Windows", other.name())),
        }
    }
}

/// Makes frame generation with `search`. Takes a while, so not on the presenting thread. Gives the
/// device's context nothing to do.
///
/// # Safety
/// As [`finder`].
pub unsafe fn build(
    search: Search,
    device: &ID3D11Device,
    size: (u32, u32),
) -> Result<Engine, String> {
    // SAFETY: the caller's contract.
    unsafe { Engine::new(device, size, finder(search, device, size)?) }
}

/// How long a new search's first pair may take: the driver compiles its shaders and starts its engine.
const FIRST_PAIR: Duration = Duration::from_secs(5);

/// Gives `made` its picture `number`, from 0 on, and waits until it was searched and checked, how long
/// that took.
unsafe fn feed(
    made: &mut Engine,
    number: usize,
    source: &Source,
    over: &ID3D11Query,
) -> Result<Duration, String> {
    let begun = Instant::now();
    let limit = if number < 2 { FIRST_PAIR } else { STUCK };
    // SAFETY: the trial's own device and thread.
    unsafe {
        let _ = made.feed(number as u32, source, false, &mut |submit| submit())?;
        while made.row.lumas >= 2 && !made.poll()? {
            stuck(begun, limit)?;
        }
        made.context.End(over);
        made.context.Flush();
        let mut done = windows::core::BOOL(0);
        loop {
            made.context
                .GetData(
                    over,
                    Some((&raw mut done).cast()),
                    std::mem::size_of_val(&done) as u32,
                    0,
                )
                .map_err(fail("the search's end"))?;
            if done.as_bool() {
                return Ok(begun.elapsed());
            }
            stuck(begun, limit)?;
        }
    }
}

fn stuck(begun: Instant, limit: Duration) -> Result<(), String> {
    if begun.elapsed() > limit {
        return Err(format!("no vectors after {} ms", limit.as_millis()));
    }
    std::thread::yield_now();
    Ok(())
}

/// The test pictures, tiled over `size`, as sources on `device`.
unsafe fn pictures(device: &ID3D11Device, size: (u32, u32)) -> Result<[Source; 2], String> {
    let tiled = |bytes: Vec<u8>| -> Vec<u8> {
        (0..size.1 as usize)
            .flat_map(|y| {
                let row = &bytes[(y % TEST_HEIGHT) * TEST_WIDTH..][..TEST_WIDTH];
                row.iter().copied().cycle().take(size.0 as usize)
            })
            .collect()
    };
    let source = |bytes| {
        // SAFETY: the trial's own device and thread.
        unsafe {
            let (_, view) = upload(device, size, &tiled(bytes))?;
            Source::new(view, false, size, [1.0, 0.0, 0.0, 0.0])
        }
    };
    let (previous, newest) = frame_gen::test_pictures();
    Ok([source(previous)?, source(newest)?])
}

/// `search`'s answer to the test pictures and the middle time of a picture (luma, search and check, from
/// its arrival until it could be drawn), both at `size`, for a stream whose largest size is `first`.
///
/// # Safety
/// `device` is live, and its context this thread's alone.
unsafe fn try_out(
    search: Search,
    device: &ID3D11Device,
    size: (u32, u32),
    first: (u32, u32),
) -> Result<Trial, String> {
    // SAFETY: the caller's contract.
    unsafe {
        let mut over = None;
        device
            .CreateQuery(
                &D3D11_QUERY_DESC {
                    Query: D3D11_QUERY_EVENT,
                    MiscFlags: 0,
                },
                Some(&mut over),
            )
            .map_err(fail("the end query"))?;
        let over = over.ok_or("no end query")?;
        // Made smaller for the search like the stream's own pictures.
        let small = test_size(size, first);
        let mut made = build(search, device, small)?;
        let known = pictures(device, (TEST_WIDTH as u32, TEST_HEIGHT as u32))?;
        for (number, picture) in known.iter().enumerate() {
            feed(&mut made, number, picture, &over)?;
        }
        let grid = blocks(small, BLOCK as u32);
        // What the search handed over, before any check mended it.
        let vectors = read(device, made.found(), grid)?;
        let right = score_at(&vectors, small);
        drop(made);
        let mut trial = Trial {
            search,
            size,
            right,
            took: Duration::MAX,
        };
        if right < MIN_RIGHT {
            return Ok(trial);
        }
        let mut made = build(search, device, size)?;
        let shown = pictures(device, size)?;
        let mut times = Vec::with_capacity(TIMED);
        // The first makes no pair, and the second still warms the driver up.
        for turn in 0..TIMED + 2 {
            let took = feed(&mut made, turn, &shown[turn % 2], &over)?;
            if turn >= 2 {
                times.push(took);
            }
        }
        times.sort();
        trial.took = times[times.len() / 2];
        Ok(trial)
    }
}

/// The trials at `size` of the searches `left`, each with a line in the log. One that cannot be made or
/// answers wrong is left out from here on.
///
/// # Safety
/// As [`try_out`].
pub unsafe fn try_at(
    left: &mut Vec<Search>,
    device: &ID3D11Device,
    size: (u32, u32),
    first: (u32, u32),
) -> Vec<Trial> {
    let mut trials = Vec::new();
    left.retain(|&search| {
        // SAFETY: the caller's contract.
        let trial = unsafe { try_out(search, device, size, first) };
        eprintln!("nightjar: frame generation: {}", line(search, size, &trial));
        let right = trial.as_ref().is_ok_and(|trial| trial.right >= MIN_RIGHT);
        trials.extend(trial);
        right
    });
    trials
}

/// The searches' trials for pictures of `picture`, at smaller sizes too where the card is slow.
///
/// # Safety
/// As [`try_out`].
unsafe fn try_all(
    device: &ID3D11Device,
    picture: (u32, u32),
    refresh: Duration,
    method: Method,
) -> Vec<Trial> {
    let sizes = search_sizes(picture.0, picture.1);
    let mut left = searches(method);
    let tried = try_sizes(&sizes, refresh, method, |size| {
        // SAFETY: the caller's contract.
        Ok::<_, std::convert::Infallible>(unsafe { try_at(&mut left, device, size, sizes[0]) })
    });
    match tried {
        Ok(trials) => trials,
        Err(never) => match never {},
    }
}

fn line(search: Search, size: (u32, u32), trial: &Result<Trial, String>) -> String {
    let name = search.name();
    match trial {
        Ok(trial) if trial.right < MIN_RIGHT => {
            format!(
                "{name}: wrong, {:.0} % of the test's vectors right",
                trial.right * 100.0
            )
        }
        Ok(trial) => format!(
            "{name}: {:.0} % of the test's vectors right, {:.2} ms at {}x{}",
            trial.right * 100.0,
            trial.took.as_secs_f64() * 1e3,
            size.0,
            size.1
        ),
        Err(reason) => format!("{name}: not used: {reason}"),
    }
}

/// What the trials found.
pub struct Answer {
    pub trials: Vec<Trial>,
    /// The chosen search on the presenter's device, when it could be made.
    pub made: Option<Engine>,
}

/// Begins the trials for pictures of `picture` on a screen that refreshes every `refresh`, with the motion
/// found as `method` says.
///
/// # Safety
/// `device` is the presenter's live device.
pub unsafe fn begin(
    device: &ID3D11Device,
    picture: (u32, u32),
    refresh: Duration,
    method: Method,
) -> Result<Coming<Answer>, String> {
    // SAFETY: the caller's contract; the trials have a device of their own, and `build` only
    // makes things on the presenter's.
    unsafe {
        Coming::begin(device, move |presenter| {
            passes::compile_all()?;
            draw::compile_all()?;
            let trials = try_all(&beside(presenter)?, picture, refresh, method);
            let ahead = choose(&trials, refresh, method)
                .map(|trial| build(trial.search, presenter, trial.size));
            // The stream makes a failed one again and says why, if it fails there too.
            let made = ahead.and_then(Result::ok);
            Ok(Answer { trials, made })
        })
    }
}

/// Begins to make frame generation with `search` for a stream that goes on meanwhile.
///
/// # Safety
/// `device` is the presenter's live device.
pub unsafe fn begin_one(
    search: Search,
    device: &ID3D11Device,
    size: (u32, u32),
) -> Result<Coming<Engine>, String> {
    // SAFETY: the caller's contract; `build` gives the context nothing.
    unsafe { Coming::begin(device, move |device| build(search, device, size)) }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn nvidias_library_is_opened_only_for_the_chips_own() {
        let ours = [Search::Direct3D12, Search::Shader];
        assert_eq!(searches(Method::Automatic), ours);
        assert_eq!(searches(Method::Own), ours);
        assert_eq!(searches(Method::Chip), SEARCHES);
    }

    #[test]
    fn the_log_names_each_search_with_its_reason() {
        let trial = |right, ms| {
            Ok(Trial {
                search: Search::Direct3D12,
                size: (1920, 1080),
                right,
                took: Duration::from_millis(ms),
            })
        };
        let size = (1920, 1080);
        let say = |trial| line(Search::Direct3D12, size, &trial);
        assert_eq!(
            say(trial(0.97, 2)),
            "Direct3D 12 motion estimation: 97 % of the test's vectors right, 2.00 ms at 1920x1080"
        );
        assert!(say(trial(0.2, 2)).contains("wrong, 20 %"));
        assert!(say(Err("no such driver".into())).ends_with("not used: no such driver"));
    }
}
