//! What the TV's Control Center keeps between frames, with the interface it draws and no stream under it.

use egui::{Event, Key, Modifiers};
use nightjar_desktop_ui::ui::frame_generation::Ask;
use nightjar_policy::launch::Leaving;
use rubylight_native_api::frame_generation::FrameGenerationStatus;

use super::*;

struct Tv {
    ctx: egui::Context,
    overlay: Overlay,
    /// The slider asked for its bitrate to be sent.
    slid: bool,
}

impl Tv {
    fn new() -> Self {
        let ctx = egui::Context::default();
        theme::apply(&ctx);
        let mut overlay = Overlay {
            open: true,
            bitrate_kbps: 40_000,
            ..Overlay::default()
        };
        overlay.refocus(&ctx);
        Self {
            ctx,
            overlay,
            slid: false,
        }
    }

    /// One frame of the Control Center as `draw_overlay` draws it: the row, the Picture line or a question.
    fn frame(&mut self, events: Vec<Event>) {
        let size = egui::vec2(1920.0, 1080.0);
        let input = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, size)),
            events,
            ..Default::default()
        };
        let overlay = &mut self.overlay;
        let mut output = self.ctx.run_ui(input, |ui| {
            let ctx = ui.ctx();
            overlay.refocus(ctx);
            let frame = center::Frame {
                title: "Demo",
                line: "",
                telemetry_dot: None,
                surface: Surface::Baked,
                input: InputSource::Keyboard,
                sub_page: overlay.page != MenuPage::Grid,
                side: None,
                sides: None,
            };
            if let MenuPage::Confirm(exit) = overlay.page {
                let page = stream_menu::Page::Confirm(exit);
                let question = page.question(Leaving::Game).unwrap();
                center::question(ctx, &mut overlay.center, &frame, &question.ask(None));
                return;
            }
            if overlay.center.view() == center::View::Tune {
                let tuning = center::Tuning {
                    settings: &[(BITRATE, "Bitrate")],
                    can_undo: false,
                    undo: None,
                    back: None,
                    notice: None,
                    vitals: center::Vitals::default(),
                };
                let (kbps, slid) = (&mut overlay.bitrate_kbps, &mut self.slid);
                center::line(ctx, &mut overlay.center, &frame, &tuning, |ui, _, first| {
                    let most = nightjar_policy::bitrate::MAX_BITRATE_KBPS;
                    *slid |= bitrate_on_line(ui, kbps, most, true, None, false, first).0;
                });
                return;
            }
            let available = stream_menu::Available {
                quality: true,
                exits: vec![HostExit::QuitApp],
                ..Default::default()
            };
            let dock = stream_menu::dock(&available, 0, &Default::default(), &Gates::default());
            let now = stream_menu::Now::default();
            let row = stream_menu::row(ctx, &dock, &now, Leaving::Game, None, "");
            center::row(ctx, &mut overlay.center, &frame, &row);
        });
        output.textures_delta.clear();
    }

    fn frames(&mut self, count: usize) {
        for _ in 0..count {
            self.frame(Vec::new());
        }
    }

    fn right(&mut self) {
        let key = |pressed| Event::Key {
            key: Key::ArrowRight,
            physical_key: None,
            pressed,
            repeat: false,
            modifiers: Modifiers::NONE,
        };
        self.frame(vec![key(true)]);
        self.frame(vec![key(false)]);
    }

    /// What has the focus and was drawn in the last frame.
    fn focused(&self) -> Option<egui::Id> {
        let id = self.ctx.memory(|m| m.focused())?;
        self.ctx.read_response(id).map(|_| id)
    }
}

/// The remote moves the bitrate a step and the player leaves at once, before the slider sends by itself. The
/// PC still gets it, once, whether Back closes the Control Center or only the line.
#[test]
fn a_bitrate_left_at_once_is_still_sent() {
    for closes in [true, false] {
        let mut tv = Tv::new();
        tv.overlay.center.go(&tv.ctx, center::View::Tune);
        tv.frames(3);
        tv.right();
        let set = tv.overlay.bitrate_kbps;
        assert!(set > 40_000, "the remote moves it: {set}");
        assert!(!tv.slid && !tv.overlay.bitrate_by_hand, "not sent yet");
        if closes {
            assert_eq!(tv.overlay.close(&tv.ctx), Some(set));
            assert!(!tv.overlay.open);
        } else {
            assert!(tv.overlay.center.back(&tv.ctx));
            tv.frame(Vec::new());
            assert_eq!(tv.overlay.unsent_bitrate(&tv.ctx), Some(set));
        }
        assert!(tv.overlay.bitrate_by_hand, "the player's own");
        tv.frame(Vec::new());
        assert_eq!(tv.overlay.unsent_bitrate(&tv.ctx), None);
        assert_eq!(tv.overlay.close(&tv.ctx), None, "sent once");
    }
    // Nothing was moved: nothing to send.
    let mut tv = Tv::new();
    tv.overlay.center.go(&tv.ctx, center::View::Tune);
    tv.frames(3);
    assert_eq!(tv.overlay.close(&tv.ctx), None);
    assert!(!tv.overlay.bitrate_by_hand);
}

/// Return to stream has the focus from the question's first frame, so OK pressed at once is never lost to the
/// tile that asked it, which is not there any more. Going back leads to that tile.
#[test]
fn a_question_has_the_focus_from_its_first_frame() {
    let mut tv = Tv::new();
    tv.frames(2);
    let quit = center::item_id("quit_game");
    tv.ctx.memory_mut(|m| m.request_focus(quit));
    tv.frames(2);
    assert_eq!(tv.focused(), Some(quit));
    for _ in 0..2 {
        tv.overlay.page = MenuPage::Confirm(HostExit::QuitApp);
        tv.overlay.focus_first = true;
        for frame in 0..4 {
            tv.frame(Vec::new());
            let resume = center::item_id("close");
            assert_eq!(tv.focused(), Some(resume), "frame {frame}");
        }
        tv.overlay.page = MenuPage::Grid;
        tv.overlay.focus_first = true;
        for frame in 0..4 {
            tv.frame(Vec::new());
            assert_eq!(tv.focused(), Some(quit), "frame {frame}");
        }
    }
}

/// The PC says only after the line came up that it generates frames: that is no change of the player's, and
/// Undo leaves it. What the player turned off goes back on.
#[test]
fn undo_leaves_what_the_pc_told_later() {
    let on = include_str!("../../../../native-api/tests/fixtures/frame_generation.json");
    let on: FrameGenerationStatus = serde_json::from_str(on).unwrap();
    let mut overlay = Overlay::default();
    let answer = |overlay: &mut Overlay, status: &FrameGenerationStatus| {
        let (told, heard) = std::sync::mpsc::channel();
        let status = status.clone();
        let ask: Ask = Box::new(move |_| Ok(status.clone()));
        let wake = std::sync::Arc::new(move || {
            let _ = told.send(());
        });
        overlay.frame_generation.refresh(ask, wake);
        heard
            .recv_timeout(std::time::Duration::from_secs(10))
            .expect("the PC answers");
        assert!(overlay.frame_generation.poll().is_some());
    };
    let left = |overlay: &Overlay, kbps| overlay.edits.left(kbps, &overlay.frame_generation);
    assert_eq!(left(&overlay, 40_000), Edits::default());
    answer(&mut overlay, &on);
    assert!(overlay.frame_generation.wanted());
    assert_eq!(left(&overlay, 40_000), Edits::default());

    // Nor is it once the player moved the bitrate; moved back, that is no change either.
    overlay.edits.note_bitrate(40_000, 42_000);
    overlay.edits.note_bitrate(42_000, 40_000);
    assert_eq!(overlay.edits, Edits::default());
    overlay.edits.note_bitrate(40_000, 41_000);
    overlay.edits.note_bitrate(41_000, 42_000);
    let bitrate = Edits {
        kbps: Some(40_000),
        frames: None,
    };
    assert_eq!(left(&overlay, 42_000), bitrate);

    overlay.edits.frames = Some(true);
    assert_eq!(left(&overlay, 42_000), bitrate, "still on");
    let mut off = on.clone();
    off.enabled = false;
    off.state = rubylight_native_api::frame_generation::FrameGenerationState::Off;
    answer(&mut overlay, &off);
    let both = Edits {
        kbps: Some(40_000),
        frames: Some(true),
    };
    assert_eq!(left(&overlay, 42_000), both);
}
