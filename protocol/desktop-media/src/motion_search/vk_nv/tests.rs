//! What the module asks of the driver, against `fake`.

use std::sync::Arc;
use std::sync::mpsc::channel;

use super::fake::{Fake, Fault};
use super::*;

const SIZE: (u32, u32) = (1920, 1080);

fn made(fake: &Fake) -> Result<Flow, String> {
    // SAFETY: the fake driver's own functions and handles; it outlives the flow in every test.
    unsafe {
        let (entry, instance) = (fake.entry(), fake.instance());
        let offer = ask(&entry, &instance, fake.physical(), SIZE)?;
        assert_eq!(offer.family, fake::FLOW_FAMILY);
        Flow::new(
            &instance,
            fake.physical(),
            &fake.device(),
            offer,
            fake.queues(),
            SIZE,
        )
    }
}

/// Picture `number` is drawn and handed over.
fn show(fake: &Fake, flow: &mut Flow, number: u32) -> Result<Fed, String> {
    fake.draw(flow.luma(), number);
    // SAFETY: the picture was drawn on the presenter's queue.
    unsafe { flow.feed() }
}

#[test]
fn a_stream_keeps_every_rule_and_finds_each_pictures_motion() {
    for fault in [Fault::None, Fault::OnlyStorage] {
        let fake = Fake::new(fault);
        let mut flow = made(&fake).unwrap();
        assert_eq!(show(&fake, &mut flow, 1), Ok(Fed::First));
        assert_eq!(flow.vectors(), Ok(false), "one picture has no motion");
        for number in 2..=4 {
            assert_eq!(show(&fake, &mut flow, number), Ok(Fed::Searching));
            assert_eq!(flow.vectors(), Ok(false), "the engine still runs");
            fake.end_searches();
            assert_eq!(flow.vectors(), Ok(true));
            assert_eq!(fake.read(flow.found()), number);
            assert_eq!(flow.vectors(), Ok(false), "said once");
        }
        assert_eq!(
            fake.searches(),
            [(2, 1, false), (3, 2, true), (4, 3, true)],
            "the newest against the one before, hints from the second pair on"
        );
        assert_eq!((flow.reduce().found, flow.reduce().ratio), ([480, 270], 4));
        drop(flow);
        assert_eq!(fake.broken(), Vec::<String>::new());
        assert_eq!(fake.left_open(), 0);
    }
}

#[test]
fn a_picture_that_comes_too_soon_is_left_out_and_the_pair_starts_anew() {
    let fake = Fake::new(Fault::None);
    let mut flow = made(&fake).unwrap();
    show(&fake, &mut flow, 1).unwrap();
    show(&fake, &mut flow, 2).unwrap();
    assert_eq!(show(&fake, &mut flow, 3), Ok(Fed::Busy));
    fake.end_searches();
    assert_eq!(flow.vectors(), Ok(false), "they belong to an older picture");
    assert_eq!(show(&fake, &mut flow, 4), Ok(Fed::First));
    assert_eq!(show(&fake, &mut flow, 5), Ok(Fed::Searching));
    fake.end_searches();
    assert_eq!(flow.vectors(), Ok(true));
    flow.forget();
    assert_eq!(show(&fake, &mut flow, 6), Ok(Fed::First), "a cut");
    assert_eq!(fake.searches(), [(2, 1, false), (5, 4, false)]);
    drop(flow);
    assert_eq!(fake.broken(), Vec::<String>::new());
}

/// A card runs its copies when it gets to them. Whoever has to have each picture searched, as the test of a
/// search does, waits for them first.
#[test]
fn a_picture_that_comes_before_the_copies_are_over_is_left_out() {
    let fake = Fake::new(Fault::None);
    fake.slow_copies();
    let mut flow = made(&fake).unwrap();
    assert_eq!(flow.takes(), Ok(false), "its images are not ready yet");
    assert_eq!(show(&fake, &mut flow, 1), Ok(Fed::Busy));
    fake.end_copies();
    assert_eq!(flow.takes(), Ok(true));
    assert_eq!(show(&fake, &mut flow, 2), Ok(Fed::First));
    assert_eq!(flow.takes(), Ok(false), "it still copies the picture");
    fake.end_copies();
    assert_eq!(show(&fake, &mut flow, 3), Ok(Fed::Searching));
    fake.end_copies();
    assert_eq!(flow.takes(), Ok(false), "it still searches");
    fake.end_searches();
    assert_eq!(flow.takes(), Ok(true));
    assert_eq!(flow.vectors(), Ok(true));
    assert_eq!(flow.takes(), Ok(false), "it still copies the vectors");
    fake.end_copies();
    assert_eq!(flow.takes(), Ok(true));
    assert_eq!(fake.searches(), [(3, 2, false)]);
    drop(flow);
    assert_eq!(fake.broken(), Vec::<String>::new());
    assert_eq!(fake.left_open(), 0);
}

#[test]
fn a_card_without_it_says_why() {
    for (fault, reason) in [
        (Fault::NoExtension, "no VK_NV_optical_flow"),
        (Fault::NoFeature, "no optical flow engine"),
        (Fault::NoGrid, "no vectors for 4x4"),
        (Fault::NoFamily, "no queue"),
        (Fault::NoLuma, "takes no 8-bit luma"),
        (Fault::NoFlowCopies, "vectors that can be copied"),
    ] {
        let fake = Fake::new(fault);
        let error = made(&fake).err().expect(reason);
        assert!(error.contains(reason), "{fault:?}: {error}");
        assert_eq!(fake.broken(), Vec::<String>::new(), "{fault:?}");
    }
    let fake = Fake::new(Fault::None);
    // SAFETY: as `made`.
    let small = unsafe { ask(&fake.entry(), &fake.instance(), fake.physical(), (16, 1080)) };
    assert!(small.err().unwrap().contains("outside the driver's"));
}

#[test]
fn a_call_that_fails_leaves_nothing_behind() {
    for name in [
        "image",
        "memory",
        "view",
        "session",
        "bind",
        "pool",
        "commands",
        "semaphore",
        "end",
        "submit",
    ] {
        let fake = Fake::new(Fault::At(name));
        assert!(made(&fake).is_err(), "{name}");
        assert_eq!(fake.left_open(), 0, "{name}");
        assert_eq!(fake.broken(), Vec::<String>::new(), "{name}");
    }
}

#[test]
fn a_failure_in_the_stream_is_told_and_the_end_does_not_wait_for_it() {
    for name in ["counter", "bind", "end", "submit", "submit the search"] {
        let fake = Fake::new(Fault::None);
        let mut flow = made(&fake).unwrap();
        show(&fake, &mut flow, 1).unwrap();
        fake.fail(Fault::At(name));
        assert!(show(&fake, &mut flow, 2).is_err(), "{name}");
        let begun = std::time::Instant::now();
        drop(flow);
        assert!(begun.elapsed() < LAST_WAIT, "{name}");
        assert_eq!(fake.left_open(), 0, "{name}");
        assert_eq!(fake.broken(), Vec::<String>::new(), "{name}");
    }
}

#[test]
fn a_searchs_end_wakes_the_loop() {
    let fake = Fake::new(Fault::None);
    let mut flow = made(&fake).unwrap();
    let (tell, told) = channel();
    flow.wake(Arc::new(move || {
        let _ = tell.send(());
    }))
    .unwrap();
    show(&fake, &mut flow, 1).unwrap();
    for number in 2..=3 {
        show(&fake, &mut flow, number).unwrap();
        assert!(told.try_recv().is_err(), "not before its end");
        fake.end_searches();
        told.recv_timeout(Duration::from_secs(10)).unwrap();
        assert_eq!(flow.vectors(), Ok(true));
    }
    drop(flow);
    assert!(told.recv().is_err(), "the thread is gone");
    assert_eq!(fake.broken(), Vec::<String>::new());
    assert_eq!(fake.left_open(), 0);
}

#[test]
fn an_engine_that_hangs_keeps_its_memory() {
    let fake = Fake::new(Fault::None);
    let mut flow = made(&fake).unwrap();
    show(&fake, &mut flow, 1).unwrap();
    show(&fake, &mut flow, 2).unwrap();
    drop(flow);
    assert!(
        fake.left_open() > 0,
        "freeing it would pull it from under the card"
    );
    assert_eq!(fake.broken(), Vec::<String>::new());
}
