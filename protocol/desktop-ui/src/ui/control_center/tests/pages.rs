//! More and the modules' pages: what each holds, how the arrows and the triggers walk them, and how high
//! their panel is.

use super::*;
use crate::strings::Lang;
use crate::ui::safe_area::SafeAreaInsets;
use nightjar_policy::stream_menu::Cell;

fn open_more(demo: &mut Demo, ctx: &Context) {
    demo.settle(ctx);
    let more = rect_of(ctx, item_id(stream_menu::MORE));
    demo.click(ctx, more.center());
    assert_eq!(demo.state.view(), View::More);
}

/// Everything a stream offers is one press from the row, or under More: no capability is out of reach.
#[test]
fn every_capability_is_on_the_row_or_under_more() {
    for (mut demo, name) in [(Demo::new(), "desktop"), (Demo::tv(), "tv")] {
        let ctx = context();
        demo.available.pc_keyboard = true;
        demo.available.dvr = Some(false);
        demo.available.party_audio = true;
        demo.available.split_screen = true;
        open_more(&mut demo, &ctx);
        let dock = demo.dock();
        assert_eq!(demo_modules(&demo), Module::ALL);
        for page in &dock.pages {
            demo.state.closed();
            let ctx = context();
            open_more(&mut demo, &ctx);
            let tile = rect_of(&ctx, tab_id(page.module));
            demo.click(&ctx, tile.center());
            assert_eq!(
                (demo.state.view(), demo.state.tab),
                (View::Module, page.module),
                "{name}"
            );
            for cell in &page.cards {
                // The bitrate has its slider there instead of a card.
                if let Cell::Tile { id, .. } = cell
                    && *id != stream_menu::SLIDER
                {
                    let card = ctx.read_response(stream_menu::card_id(id));
                    assert!(card.is_some(), "{name}: {id} on {:?}", page.module);
                }
            }
            demo.go_back(&ctx);
            assert_eq!(demo.state.view(), View::More);
            assert_eq!(focused(&ctx), Some(tab_id(page.module)));
            demo.go_back(&ctx);
            assert_eq!(demo.state.view(), View::Row);
        }
        // Every way out the dock knows is on the row.
        let ctx = context();
        demo.settle(&ctx);
        for id in dock.footer.iter().filter(|id| **id != "close") {
            assert!(ctx.read_response(item_id(id)).is_some(), "{name}: {id}");
        }
    }
}

#[test]
fn more_shows_the_modules_that_have_something_three_to_a_row() {
    let (ctx, mut demo) = (context(), split(Side::First));
    demo.available.dvr = Some(false);
    open_more(&mut demo, &ctx);
    assert_eq!(demo_modules(&demo), Module::ALL);
    let place = |tab: Module| rect_of(&ctx, tab_id(tab));
    for row in Module::ALL.chunks(3) {
        for pair in row.windows(2) {
            let (a, b) = (place(pair[0]), place(pair[1]));
            assert!(a.top() == b.top() && a.right() < b.left(), "{pair:?}");
            assert_eq!(a.size(), b.size());
        }
    }
    let first = Module::ALL.chunks(3).map(|row| place(row[0]));
    let first: Vec<Rect> = first.collect();
    assert!(first.windows(2).all(|two| two[0].bottom() < two[1].top()));

    // A plain stream shows neither Audio nor what else it has nothing for.
    let (ctx, mut plain) = (context(), Demo::new());
    plain.available = Available {
        overlay: true,
        quality: true,
        controller_settings: true,
        ..Default::default()
    };
    open_more(&mut plain, &ctx);
    let shown = Module::ALL.into_iter();
    let shown: Vec<Module> = shown
        .filter(|tab| ctx.read_response(tab_id(*tab)).is_some())
        .collect();
    assert_eq!(
        shown,
        [
            Module::Quick,
            Module::Picture,
            Module::Controller,
            Module::Power
        ]
    );
}

/// Settings is the last tile, whole in every language on an iPhone, an iPad and a Duo.
#[test]
fn settings_stands_after_the_modules_and_is_pressed() {
    for lang in Lang::all() {
        for (w, h, form) in [
            (951.0, 669.0, FormFactor::Handheld),
            (669.0, 951.0, FormFactor::Handheld),
            (466.0, 678.0, FormFactor::Phone),
            (393.0, 852.0, FormFactor::Phone),
            (852.0, 393.0, FormFactor::Phone),
            (1180.0, 820.0, FormFactor::Handheld),
        ] {
            let (ctx, mut demo) = (context(), Demo::new());
            (demo.size, demo.form, demo.lang) = (vec2(w, h), form, Some(lang));
            demo.available.dvr = Some(false);
            open_more(&mut demo, &ctx);
            assert!(ctx.read_response(item_id(SETTINGS)).is_none(), "not asked for");
            demo.settings_tile = true;
            demo.settle(&ctx);
            let last = *demo_modules(&demo).last().unwrap();
            ctx.memory_mut(|m| m.request_focus(tab_id(last)));
            demo.settle(&ctx);
            demo.press(&ctx, Key::ArrowRight);
            demo.settle(&ctx);
            let name = format!("{lang:?} {w}x{h}");
            assert_eq!(focused(&ctx), Some(item_id(SETTINGS)), "{name}");
            let (tile, before) = (rect_of(&ctx, item_id(SETTINGS)), rect_of(&ctx, tab_id(last)));
            assert!(tile.top() == before.top() && tile.left() > before.right(), "{name}");
            assert_eq!(tile.size(), before.size(), "{name}");
            demo.click(&ctx, tile.center());
            assert_eq!(demo.pressed, [stream_menu::MORE, SETTINGS], "{name}");
        }
    }
}

#[test]
fn the_arrows_walk_the_grid_and_its_header() {
    for mut demo in [Demo::new(), Demo::tv()] {
        let ctx = context();
        demo.available.dvr = Some(false);
        demo.available.split_screen = true;
        open_more(&mut demo, &ctx);
        let on = |tab: Module| Some(tab_id(tab));
        assert_eq!(focused(&ctx), on(Module::Quick), "the first tile");
        let all = Module::ALL;
        for (k, to) in [
            (Key::ArrowRight, all[1]),
            (Key::ArrowRight, all[2]),
            (Key::ArrowRight, all[2]),
            (Key::ArrowDown, all[5]),
            (Key::ArrowDown, all[8]),
            (Key::ArrowDown, all[8]),
            (Key::ArrowLeft, all[7]),
            (Key::ArrowUp, all[4]),
            (Key::ArrowUp, all[1]),
            (Key::ArrowLeft, all[0]),
            (Key::ArrowLeft, all[0]),
        ] {
            demo.press(&ctx, k);
            assert_eq!(focused(&ctx), on(to), "{k:?}");
        }
        assert_eq!(demo.state.view(), View::More, "moving opens nothing");
        demo.press(&ctx, Key::ArrowUp);
        assert_eq!(focused(&ctx), Some(back_id()));
        demo.press(&ctx, Key::ArrowRight);
        assert_eq!(focused(&ctx), Some(item_id("close")));
        demo.press(&ctx, Key::ArrowDown);
        assert_eq!(focused(&ctx), on(all[2]), "down from the header's end");
        demo.press(&ctx, Key::Enter);
        assert_eq!((demo.state.view(), demo.state.tab), (View::Module, all[2]));
    }
}

/// Ctrl+Tab goes from the row to the pages and through them, as LT and RT go from page to page.
#[test]
fn ctrl_tab_and_the_triggers_step_through_the_modules_and_stop_at_the_ends() {
    let (ctx, mut demo) = (context(), Demo::new());
    demo.settle(&ctx);
    let tab = |demo: &mut Demo, modifiers: Modifiers| {
        demo.frame(&ctx, key(Key::Tab, modifiers));
        demo.settle(&ctx);
        assert!(focused(&ctx).is_some(), "the focus is never lost");
        (demo.state.view(), demo.state.tab)
    };
    let back = Modifiers::CTRL | Modifiers::SHIFT;
    assert_eq!(
        tab(&mut demo, Modifiers::CTRL),
        (View::Module, Module::Quick)
    );
    assert_eq!(
        focused(&ctx),
        Some(stream_menu::card_id("controller_mouse")),
        "the page's first card"
    );
    assert_eq!(
        tab(&mut demo, Modifiers::CTRL),
        (View::Module, Module::Picture)
    );
    assert_eq!(tab(&mut demo, back), (View::Module, Module::Quick));
    assert_eq!(tab(&mut demo, back), (View::Module, Module::Quick));
    let modules = demo_modules(&demo);
    for _ in 0..=modules.len() {
        demo.state.request_step(true);
        demo.frame(&ctx, Vec::new());
    }
    assert_eq!(Some(&demo.state.tab), modules.last());
    // A page a card opened keeps its module while the triggers rest.
    demo.sub_page = Some("Shortcuts");
    demo.state.request_step(false);
    demo.frame(&ctx, key(Key::Tab, back));
    assert_eq!(Some(&demo.state.tab), modules.last());
    // On More they go from tile to tile.
    demo.sub_page = None;
    demo.go_back(&ctx);
    assert_eq!(demo.state.view(), View::Row, "it did not come from More");
    open_more(&mut demo, &ctx);
    for to in [&modules[1], &modules[2]] {
        demo.state.request_step(true);
        demo.settle(&ctx);
        assert_eq!(focused(&ctx), Some(tab_id(*to)));
    }
}

#[test]
fn split_screen_has_its_own_module_at_the_end() {
    let (ctx, mut demo) = (context(), split(Side::First));
    demo.on(&ctx, Module::Split);
    let shapes = demo.settle(&ctx);
    assert_eq!(demo.state.tab, Module::Split);
    let all = texts(&shapes);
    assert!(all.iter().any(|(t, _)| t == "Who plays where"), "{all:?}");
    demo.state.request_step(false);
    demo.settle(&ctx);
    assert_eq!(demo.state.tab, Module::Power);
    // A stream that is not split, with no PC to add, has no such module.
    assert!(!demo_modules(&Demo::new()).contains(&Module::Split));
}

/// The switch stands over a page too, and keeps the page and the selection as the sides swap under it.
#[test]
fn the_switch_keeps_the_page_and_the_selection_as_the_sides_swap() {
    let (ctx, mut demo) = (context(), split(Side::First));
    demo.on(&ctx, Module::Picture);
    demo.settle(&ctx);
    let sides = Side::BOTH.map(side_id);
    for _ in 0..4 {
        if focused(&ctx).is_some_and(|id| sides.contains(&id)) {
            break;
        }
        demo.press(&ctx, Key::ArrowUp);
    }
    let on = focused(&ctx).expect("a selection");
    assert!(sides.contains(&on), "Up from the page reaches the switch");
    show_side(&mut demo, Side::Second);
    demo.settle(&ctx);
    assert_eq!(
        (demo.state.view(), demo.state.tab),
        (View::Module, Module::Picture)
    );
    assert_eq!(focused(&ctx), Some(on), "the selection stays");
    let (way, other) = if on == sides[0] {
        (Key::ArrowRight, sides[1])
    } else {
        (Key::ArrowLeft, sides[0])
    };
    demo.press(&ctx, way);
    assert_eq!(focused(&ctx), Some(other));
}

#[test]
fn party_mix_card_reaches_audio_only_behind_its_gate() {
    let ctx = context();
    let mut demo = Demo::new();
    let on_audio = |demo: &Demo| {
        let dock = demo.dock();
        let page = dock.page(Module::Audio).expect("Audio has a page");
        let mut cards = page.cards.iter();
        cards.any(|cell| matches!(cell, Cell::Tile { id, .. } if *id == "party_mix"))
    };
    assert!(!on_audio(&demo), "off by default");
    demo.available.party_audio = true;
    assert!(on_audio(&demo));
    demo.on(&ctx, Module::Audio);
    let all = texts(&demo.settle(&ctx));
    assert!(all.iter().any(|(text, _)| text == "Party audio"), "{all:?}");
}

#[test]
fn the_header_says_how_the_stream_runs_and_only_picture_has_the_bitrate() {
    let ctx = context();
    let mut demo = Demo::new();
    for tab in demo_modules(&demo) {
        demo.on(&ctx, tab);
        let all = texts(&demo.settle(&ctx));
        assert!(
            all.iter().any(|(text, _)| text == tab_label(tab)),
            "{tab:?}: its name: {all:?}"
        );
        assert!(
            all.iter()
                .any(|(text, _)| text.starts_with("120 fps · 4 ms")),
            "{tab:?}: how the stream runs: {all:?}"
        );
        let expected = usize::from(tab == Module::Picture);
        let headings = all.iter().filter(|(text, _)| text == "Bitrate").count();
        // The editable number and its fixed suffix are separate pieces of text.
        let rates = all
            .windows(2)
            .filter(|pair| pair[0].0 == "40" && pair[1].0 == " Mbps")
            .count();
        assert_eq!((headings, rates), (expected, expected), "{tab:?}: {all:?}");
    }
}

/// Back and Return to stream stand over every page, so no page needs a row of its own for either.
#[test]
fn every_page_has_back_and_return_to_stream_in_its_header() {
    for mut demo in [Demo::new(), Demo::tv()] {
        let ctx = context();
        let modules = demo_modules(&demo);
        for tab in modules {
            demo.on(&ctx, tab);
            demo.resumed = false;
            demo.settle(&ctx);
            let close = rect_of(&ctx, item_id("close"));
            demo.click(&ctx, close.center());
            assert!(demo.resumed, "{tab:?}");
            let back = rect_of(&ctx, back_id());
            demo.click(&ctx, back.center());
            assert_eq!(demo.state.view(), View::Row, "{tab:?}");
        }
        demo.on(&ctx, Module::Pc);
        demo.sub_page = Some("Shortcuts");
        demo.settle(&ctx);
        demo.click(&ctx, rect_of(&ctx, back_id()).center());
        assert_eq!((demo.sub_page, demo.state.view()), (None, View::Module));
    }
}

/// Reconnect, End session, the clipboard actions and an iPhone's Home Screen are done at once, so they are
/// tiles; what opens more keeps its row.
#[test]
fn what_is_done_at_once_is_a_tile() {
    let ctx = context();
    let mut demo = Demo::new();
    demo.available.home_screen = true;
    for (module, ids) in [
        (Module::Power, &["reconnect", "end_host_session"][..]),
        (Module::Pc, &["clipboard_send", "clipboard_receive"]),
        (Module::Quick, &["home_screen"]),
    ] {
        demo.on(&ctx, module);
        demo.settle(&ctx);
        for id in ids {
            let tile = rect_of(&ctx, stream_menu::card_id(id));
            assert_eq!(tile.height(), cards::CARD_H, "{id}");
        }
    }
    for id in ["usb_devices", "controller_settings", "help", "picture"] {
        assert!(stream_menu::row_tile(id).is_none(), "{id}");
    }
}

/// The controller's A is Enter. Choosing one mode returns to the picker,
/// and opening or cancelling it leaves a non-step bitrate alone.
#[test]
fn one_live_bitrate_picker_takes_the_pad_from_auto_to_manual_and_keep() {
    let ctx = context();
    let mut demo = Demo::new();
    demo.on(&ctx, Module::Picture);
    demo.picture_modes = true;
    demo.adaptive_bitrate = true;
    demo.keep_bitrate = false;
    demo.kbps = 12_345;
    let all = texts(&demo.settle(&ctx));
    assert_eq!(all.iter().filter(|(s, _)| s == "Bitrate").count(), 1);
    assert!(all.iter().any(|(s, _)| s == "Auto"));
    assert!(
        !all.iter()
            .any(|(s, _)| s == "Automatic bitrate" || s == "Keep my bitrate")
    );
    let picker = focused(&ctx).unwrap();
    for (down, auto, keep) in [(1, false, false), (2, false, true), (0, true, false)] {
        demo.press(&ctx, Key::Enter);
        assert!(egui::ComboBox::is_open(&ctx, picker));
        for _ in 0..down {
            demo.press(&ctx, Key::ArrowDown);
        }
        demo.press(&ctx, Key::Enter);
        assert_eq!((demo.adaptive_bitrate, demo.keep_bitrate), (auto, keep));
        assert_eq!(focused(&ctx), Some(picker));
    }
    demo.press(&ctx, Key::Enter);
    demo.press(&ctx, Key::ArrowDown);
    demo.press(&ctx, Key::Escape);
    assert_eq!(focused(&ctx), Some(picker));
    assert!(demo.adaptive_bitrate && !demo.keep_bitrate);
    assert_eq!(demo.kbps, 12_345);
    assert!(!crate::stream_overlay_widgets::take_pending_bitrate_slider(
        &ctx
    ));
}

#[test]
fn tapping_auto_on_a_compact_panel_cancels_the_previous_slider_step() {
    let ctx = context();
    let mut demo = Demo::new();
    demo.size = vec2(720.0, 480.0);
    demo.on(&ctx, Module::Picture);
    demo.picture_modes = true;
    demo.keep_bitrate = false;
    demo.settle(&ctx);
    demo.press(&ctx, Key::ArrowDown);
    demo.press(&ctx, Key::ArrowRight);
    assert!(demo.kbps > 40_000, "the D-pad moved the live slider");
    for word in ["Manual", "Auto"] {
        let all = texts_at(&demo.settle(&ctx));
        let (_, at) = all
            .iter()
            .find(|(s, _)| s == word)
            .unwrap_or_else(|| panic!("{word} missing from {all:?}"));
        for events in click(at.center()) {
            demo.frame(&ctx, events);
        }
    }
    demo.settle(&ctx);
    assert!(demo.adaptive_bitrate && !demo.keep_bitrate);
    assert!(!crate::stream_overlay_widgets::take_pending_bitrate_slider(
        &ctx
    ));
}

/// A row right under the bitrate that says what it did once pressed keeps its place and the focus.
#[test]
fn a_row_under_the_bitrate_keeps_the_focus_when_its_words_change() {
    let ctx = context();
    let mut demo = Demo::new();
    demo.on(&ctx, Module::Picture);
    demo.bitrate_row = Some("Start with this bitrate from now on");
    demo.settle(&ctx);
    ctx.memory_mut(|m| m.request_focus(back_id()));
    demo.settle(&ctx);
    // The slider first, then the row.
    let walked = [0, 1].map(|_| {
        demo.press(&ctx, Key::ArrowDown);
        focused(&ctx).expect("a row")
    });
    let (slider, row) = (rect_of(&ctx, walked[0]), rect_of(&ctx, walked[1]));
    assert!(row.height() >= tokens::LAYOUT_TOUCH_MIN && row.top() >= slider.bottom());
    assert!(row.top() - slider.bottom() < tokens::LAYOUT_TOUCH_MIN / 2.0);
    demo.bitrate_row = Some("The next stream starts with 60 Mbps");
    demo.settle(&ctx);
    assert_eq!(focused(&ctx), Some(walked[1]));
    assert_eq!(rect_of(&ctx, walked[1]), row);
}

#[test]
fn the_focus_returns_to_the_card_a_page_was_opened_from() {
    let ctx = context();
    let mut demo = Demo::new();
    demo.on(&ctx, Module::Quick);
    demo.settle(&ctx);
    let shortcuts = stream_menu::card_id("shortcuts");
    assert!(focused(&ctx).is_some_and(|id| id != shortcuts));
    ctx.memory_mut(|m| m.request_focus(shortcuts));
    demo.settle(&ctx);
    assert_eq!(focused(&ctx), Some(shortcuts));
    demo.sub_page = Some("Shortcuts");
    surrender(&ctx);
    demo.settle(&ctx);
    assert!(focused(&ctx).is_some_and(|id| id != shortcuts));
    demo.go_back(&ctx);
    assert_eq!(focused(&ctx), Some(shortcuts));
    // A card that is gone gives the focus to another.
    demo.sub_page = Some("Shortcuts");
    demo.settle(&ctx);
    demo.available.shortcuts = false;
    demo.go_back(&ctx);
    demo.settle(&ctx);
    assert!(focused(&ctx).is_some_and(|id| id != shortcuts));
}

/// Issue #217: in Spanish, German and Japanese, on the panel of a computer, a TV and a phone, no page's words
/// leave it.
#[test]
fn spanish_german_and_japanese_pages_stay_inside_the_panel() {
    for lang in [Lang::Es, Lang::De, Lang::Ja] {
        for (size, form) in [
            (vec2(1280.0, 800.0), FormFactor::Desktop),
            (vec2(720.0, 480.0), FormFactor::Desktop),
            (vec2(960.0, 540.0), FormFactor::Tv),
            (vec2(393.0, 852.0), FormFactor::Phone),
        ] {
            for tab in Module::ALL {
                let ctx = context();
                let mut demo = split(Side::Second);
                (demo.size, demo.form) = (size, form);
                demo.lang = Some(lang);
                demo.on(&ctx, tab);
                demo.picture_modes = true;
                demo.audio_surround_row = true;
                demo.night_mode = false;
                demo.usb_panel = Some(usb_panel());
                demo.controller_settings_note = true;
                demo.available.dvr = Some(false);
                demo.guests = sample_guests();
                let shapes = demo.settle(&ctx);
                let panel = surfaces(&ctx)[0];
                let drawn = texts_at(&shapes);
                assert!(drawn.len() > 3, "{lang:?} {size:?} {tab:?}");
                for (text, at) in drawn.iter().filter(|(text, _)| !text.is_empty()) {
                    assert!(
                        at.left() >= panel.left() - 1.0 && at.right() <= panel.right() + 1.0,
                        "{lang:?} {size:?} {tab:?}: {text:?} leaves {panel:?}: {at:?}"
                    );
                }
            }
        }
    }
}

/// Right from a card reaches the card beside it, and past a row's end the focus stays: never up into the
/// header (nightjar#256, on a TV's 960 × 540).
#[test]
fn left_and_right_stay_in_a_pages_row() {
    let ctx = context();
    let mut demo = Demo::tv();
    demo.on(&ctx, Module::Quick);
    demo.settle(&ctx);
    let first = focused(&ctx).expect("the first card");
    let from = rect_of(&ctx, first);
    demo.press(&ctx, Key::ArrowRight);
    let to = rect_of(&ctx, focused(&ctx).unwrap());
    assert!(to.left() > from.right() - 1.0 && (to.center().y - from.center().y).abs() < 4.0);
    let mut last = focused(&ctx);
    for _ in 0..4 {
        demo.press(&ctx, Key::ArrowRight);
        let now = focused(&ctx);
        let at = rect_of(&ctx, now.unwrap());
        assert!((at.center().y - from.center().y).abs() < 4.0);
        last = now;
    }
    demo.press(&ctx, Key::ArrowRight);
    assert_eq!(focused(&ctx), last);
}

/// On a computer without a finger the rows stand closer.
#[test]
fn a_close_page_has_lower_rows() {
    let (ctx, mut demo) = (context(), Demo::new());
    demo.size = vec2(1920.0, 1080.0);
    let mut heights = |id: &str, tab: Module, close: bool| {
        demo.on(&ctx, tab);
        set_close(&ctx, close);
        demo.settle(&ctx);
        rect_of(&ctx, stream_menu::card_id(id)).height()
    };
    let touch = tokens::LAYOUT_TOUCH_MIN;
    for (id, tab, roomy, close) in [
        (
            "clipboard_send",
            Module::Pc,
            cards::CARD_H,
            cards::CLOSE_CARD_H,
        ),
        ("help", Module::Quick, touch, 40.0),
    ] {
        assert_eq!(heights(id, tab, false), roomy, "{id}, a finger's");
        assert_eq!(heights(id, tab, true), close, "{id}");
    }
}

/// Whatever page is open, its panel is as high as it needs: nothing is left empty, and nothing scrolls before
/// the panel is as high as it may be.
#[test]
fn a_panel_grows_and_shrinks_with_its_page() {
    let mut seen = Vec::new();
    for lang in [Lang::En, Lang::De, Lang::Ja] {
        for close in [false, true] {
            let (ctx, demo) = (context(), Demo::new());
            set_close(&ctx, close);
            let mut demo = demo.full(lang);
            demo.size = vec2(1920.0, 1080.0) / 0.8;
            demo.available.mouse = Some(true);
            demo.audio_surround_row = true;
            demo.guests = sample_guests();
            for tab in demo_modules(&demo) {
                demo.on(&ctx, tab);
                demo.settle(&ctx);
                demo.settle(&ctx);
                let panel = surfaces(&ctx)[0];
                let id = demo.state.page_id(false, close);
                let measured = || ctx.data(|d| d.get_temp::<f32>(id));
                let needed = measured().expect("measured");
                let most = (0.72 * demo.size.y).round();
                assert_eq!(panel.height(), needed.min(most), "{lang:?} {tab:?}");
                assert_eq!(panel.bottom(), demo.size.y - 12.0);
                let before = demo.state.page_area;
                demo.settle(&ctx);
                assert_eq!(demo.state.page_area, before, "{lang:?} {tab:?} moves on");
                assert_eq!(measured(), Some(needed));
                seen.push(needed);
            }
        }
    }
    let least = seen.iter().copied().fold(f32::MAX, f32::min);
    let most = seen.iter().copied().fold(0.0, f32::max);
    assert!(most > 2.0 * least, "{seen:?}");
}

/// The closer rows cut no words in any language that the roomy ones show, and leave none outside.
#[test]
fn a_close_page_cuts_no_words_the_roomy_one_shows() {
    fn walk(shape: &egui::Shape, out: &mut Vec<(String, bool, Rect)>) {
        match shape {
            egui::Shape::Vec(list) => list.iter().for_each(|shape| walk(shape, out)),
            egui::Shape::Text(t) => {
                let at = t.visual_bounding_rect();
                out.push((t.galley.text().to_owned(), t.galley.elided, at));
            }
            _ => {}
        }
    }
    for lang in Lang::all() {
        for tab in Module::ALL {
            let cut = [false, true].map(|close| {
                let (ctx, demo) = (context(), Demo::new());
                set_close(&ctx, close);
                let mut demo = demo.full(lang);
                demo.size = vec2(1920.0, 1080.0) / 0.8;
                demo.on(&ctx, tab);
                demo.available.mouse = Some(true);
                demo.available.party_audio = true;
                demo.available.suspend = Some(true);
                demo.audio_surround_row = true;
                demo.guests = sample_guests();
                demo.host_update = Some("8.2.0");
                let mut drawn = Vec::new();
                for clipped in demo.settle(&ctx) {
                    walk(&clipped.shape, &mut drawn);
                }
                let panel = surfaces(&ctx)[0];
                for (text, _, at) in drawn.iter().filter(|(text, ..)| !text.is_empty()) {
                    assert!(
                        at.left() >= panel.left() - 1.0 && at.right() <= panel.right() + 1.0,
                        "{lang:?} {tab:?}: {text:?} leaves the panel"
                    );
                }
                let cut = drawn.into_iter().filter(|(_, elided, _)| *elided);
                cut.map(|(text, ..)| text).collect::<Vec<_>>()
            });
            let new: Vec<_> = cut[1].iter().filter(|t| !cut[0].contains(t)).collect();
            assert!(new.is_empty(), "{lang:?} {tab:?}: {new:?}");
        }
    }
}

/// Every page renders localized labels, with no raw row keys (`picture`, `export_statistics`,
/// `controller_audio`) and no untranslated `"Video encoder load"` or `"Guests"`.
#[test]
fn all_pages_render_localized_rows_with_no_raw_keys() {
    for lang in [Lang::En, Lang::De, Lang::Es, Lang::Ja] {
        for tab in Module::ALL {
            let ctx = context();
            let mut demo = Demo::new();
            demo.lang = Some(lang);
            demo.on(&ctx, tab);
            demo.picture_modes = true;
            demo.audio_surround_row = true;
            demo.controller_settings_note = true;
            let shapes = demo.settle(&ctx);
            let drawn: Vec<String> = texts(&shapes).into_iter().map(|(t, _)| t).collect();
            // "Guests" is a module's name, in its language.
            let guests = (lang != Lang::En).then_some("Guests");
            for raw in [
                "picture",
                "export_statistics",
                "controller_audio",
                "Video encoder load",
            ]
            .into_iter()
            .chain(guests)
            {
                assert!(
                    !drawn.iter().any(|t| t == raw),
                    "{lang:?} {tab:?}: found raw/untranslated label {raw:?} in {drawn:?}"
                );
            }
        }
    }
}

/// Only a page that is longer than its panel fades at its end, and high contrast fades nothing.
#[test]
fn only_a_page_that_scrolls_fades_at_its_end() {
    fn walk(shape: &egui::Shape, out: &mut Vec<Rect>) {
        match shape {
            egui::Shape::Vec(list) => list.iter().for_each(|s| walk(s, out)),
            egui::Shape::Mesh(mesh) => {
                let colors: Vec<Color32> = mesh.vertices.iter().map(|v| v.color).collect();
                if mesh.vertices.len() == 4
                    && colors.contains(&Color32::TRANSPARENT)
                    && (colors.contains(&ob::DRAWER_PANEL_FILL)
                        || colors.contains(&ob::GLASS_SOLID_FILL))
                {
                    out.push(Rect::from_points(
                        &mesh.vertices.iter().map(|v| v.pos).collect::<Vec<_>>(),
                    ));
                }
            }
            _ => {}
        }
    }
    for look in [Look::Night, Look::HighContrast] {
        for (size, tab, overflows) in [
            (vec2(512.0, 288.0), Module::Quick, true),
            (vec2(720.0, 480.0), Module::Picture, true),
            (vec2(1280.0, 800.0), Module::Pc, false),
            (vec2(1280.0, 560.0), Module::Picture, true),
        ] {
            theme::own_look(look);
            let ctx = Context::default();
            theme::apply(&ctx);
            theme::set_over_video(&ctx, true);
            let mut demo = Demo::new().full(Lang::En);
            demo.size = size;
            demo.on(&ctx, tab);
            demo.notice = Some(
                "The game started at 1920 × 1080: the PC could not switch its display to 2560 × 1440.",
            );
            let shapes = demo.settle(&ctx);
            let mut fades = Vec::new();
            shapes.iter().for_each(|c| walk(&c.shape, &mut fades));
            let expected = overflows && look != Look::HighContrast;
            assert_eq!(!fades.is_empty(), expected, "{look:?} {size:?} {tab:?}");
            let page = demo.state.page_area.expect("the page shows");
            assert!(page.height() >= LEAST_PAGE, "{size:?}: {page:?}");
            assert!(
                fades
                    .iter()
                    .all(|fade| page.expand(0.5).contains_rect(*fade))
            );
        }
    }
    theme::own_palette();
}

/// Down goes through every row of a page that scrolls, those out of sight included, to its end and stays
/// there; Up goes all the way back to the header. egui's own pick weighed a row out of sight where it is laid
/// out: it left the page from the last row in sight.
#[test]
fn down_walks_a_scrolling_page_to_its_end_and_up_back_to_the_header() {
    for size in [vec2(1280.0, 560.0), vec2(960.0, 540.0)] {
        let ctx = context();
        ctx.global_style_mut(|s| s.scroll_animation = egui::style::ScrollAnimation::none());
        let mut demo = Demo::new().full(Lang::De);
        demo.size = size;
        demo.audio_surround_row = true;
        demo.on(&ctx, Module::Picture);
        demo.settle(&ctx);
        let page = demo.state.page_area.expect("the page showed");
        let rows = |ctx: &Context| -> Vec<egui::WidgetRect> {
            ctx.viewport(|v| {
                let layer = egui::LayerId::new(Order::Middle, area_id());
                let widgets = v.prev_pass.widgets.get_layer(layer).copied();
                widgets
                    .filter(|w| {
                        w.sense.is_focusable()
                            && w.enabled
                            && (!w.interact_rect.is_positive()
                                || page.contains(w.interact_rect.center()))
                    })
                    .collect()
            })
        };
        assert!(
            rows(&ctx).iter().any(|w| !w.interact_rect.is_positive()),
            "the page has rows out of sight"
        );
        let walk = |demo: &mut Demo, k: Key| {
            for _ in 0..40 {
                let from = focused(&ctx).expect("something has the focus");
                demo.press(&ctx, k);
                let to = focused(&ctx).expect("something has the focus");
                if to == from {
                    return;
                }
                let at = ctx.read_response(to).unwrap();
                if k == Key::ArrowDown {
                    let ring = at.rect.expand2(vec2(0.0, 4.0));
                    assert!(
                        page.expand(0.5).contains_rect(ring),
                        "{:?} or its ring is cut off in {page:?}",
                        at.rect
                    );
                }
            }
            panic!("it goes round in circles");
        };
        walk(&mut demo, Key::ArrowDown);
        let on = focused(&ctx).unwrap();
        let bottom = |w: &egui::WidgetRect| w.rect.bottom();
        let all = rows(&ctx);
        let last = all.iter().map(bottom).fold(0.0, f32::max);
        let at = all.iter().find(|w| w.id == on).map(bottom);
        assert!(at.is_some_and(|at| at > last - 4.0), "{at:?} of {last}");
        walk(&mut demo, Key::ArrowUp);
        let up = focused(&ctx).unwrap();
        assert!([back_id(), item_id("close")].contains(&up));
    }
}

/// The caller's panel for a page that brings its own ways back keeps its footer under the page, also in a
/// window too low for both.
#[test]
fn a_page_with_a_footer_of_its_own_keeps_it_in_reach() {
    for (size, pinned) in [(vec2(1280.0, 800.0), true), (vec2(640.0, 230.0), false)] {
        let ctx = context();
        let mut state = State::default();
        let demo = Demo::new();
        let dock = demo.dock();
        let id = Id::unique("own-footer");
        for _ in 0..5 {
            let input = egui::RawInput {
                screen_rect: Some(Rect::from_min_size(egui::Pos2::ZERO, size)),
                ..Default::default()
            };
            let mut output = ctx.run_ui(input, |ui| {
                let frame = Frame {
                    title: "Session and graphics",
                    line: "Living Room PC",
                    telemetry_dot: None,
                    surface: Surface::Baked,
                    input: InputSource::Keyboard,
                    sub_page: true,
                    side: None,
                    sides: None,
                };
                show(
                    ui.ctx(),
                    &mut state,
                    &dock,
                    &frame,
                    |ui, _| {
                        for n in 0..30 {
                            menu_style::note(ui, &format!("Line {n}"));
                        }
                    },
                    |ui| {
                        let (_, rect) = ui.allocate_space(vec2(ui.available_width(), 48.0));
                        ui.interact(rect, id, Sense::click());
                    },
                );
            });
            output.textures_delta.clear();
        }
        let page = state.page_area.expect("a page");
        let footer = ctx.read_response(id).expect("the footer");
        let panel = surfaces(&ctx)[0];
        if pinned {
            assert!(footer.rect.top() >= page.bottom() + FOOTER_GAP - 0.5);
            assert!(panel.contains_rect(footer.rect));
        } else {
            assert!(
                !footer.interact_rect.is_positive(),
                "it scrolls with the page"
            );
        }
    }
}

/// The panel clears what the device keeps at its edges.
#[test]
fn the_panel_keeps_clear_of_a_phones_edges() {
    let safe = SafeAreaInsets {
        left: 59.0,
        right: 59.0,
        bottom: 21.0,
        ..SafeAreaInsets::ZERO
    };
    let screen = Rect::from_min_size(egui::Pos2::ZERO, vec2(852.0, 393.0));
    let g = geometry_for(screen, FormFactor::Phone, safe, None);
    assert!(g.panel.right() <= 852.0 - 59.0 && g.panel.bottom() <= 393.0 - 21.0);
    assert!(g.panel.contains_rect(g.content) && g.panel.top() >= 0.0);
}
