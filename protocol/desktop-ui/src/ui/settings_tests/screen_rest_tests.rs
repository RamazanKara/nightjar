//! "Screen during a stream" (nightjar#526).

use super::*;

const ROW: &str = "Screen during a stream";

fn display() -> Frames {
    let mut f = settings_with(Settings::default());
    in_section(&mut f, "Display & image");
    f
}

#[test]
fn a_stream_holds_the_screen_on_until_the_player_chooses_a_time() {
    let mut f = display();
    assert!(shows(&f, ROW) && shows(&f, "Always on"), "{:?}", f.drawn);
    assert_eq!(f.l.settings.screen_timeout_minutes, 0);
    click_text(&mut f, "Always on");
    f.settle();
    for minutes in [5, 10, 20, 30] {
        let choice = format!("Turn off after {minutes} minutes without input");
        assert!(shows(&f, &choice), "{:?}", f.drawn);
    }
    click_text(&mut f, "Turn off after 20 minutes without input");
    f.settle();
    assert_eq!(f.l.settings.screen_timeout_minutes, 20);
}

/// The system of an iPhone, iPad and Apple TV stops the app with the screen, and the stream with it. On
/// an LG TV nothing says that a controller wakes the screen again.
#[test]
fn it_is_offered_only_where_the_stream_runs_on_without_the_screen() {
    let left_out: [fn(&mut Launcher); 2] = [|l| l.tv = true, |l| l.ios = true];
    for on in left_out {
        let mut f = display();
        assert!(shows(&f, ROW), "a computer has it: {:?}", f.drawn);
        on(&mut f.l);
        f.settle();
        assert!(!shows(&f, ROW), "{:?}", f.drawn);
    }
}
