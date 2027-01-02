//! The launch curtain over a stream: while a game starts on the PC, the launch scene stands over the
//! stream's video (the game's art, the game, its PC and one stage word) instead of the PC's desktop,
//! store windows and splash screens. When a launcher or Windows wants the player, the lines say what
//! (`nightjar_policy::launch_curtain::Attention`). Show PC screen, once the picture runs, and
//! Cancel sit under the words. The app decides when the curtain is down and what a press does
//! (`nightjar_policy::launch_curtain::Curtain`); this draws it in the layer it is given, opaque
//! from edge to edge, under the Control Center and the toasts. Night-locked like the stream's HUD,
//! since it draws over video.

use nightjar_policy::launch_curtain::{Attention, DOWNLOADED, HINT, SHOW_SCREEN, View};

use super::launch_scene::front;
use super::launch_scene::{
    Lead, Line, Placed, Under, Words, curtain_words, stage_button, words_column,
};
use super::stage::{self, Picture, Sharp};
use super::*;
use crate::strings::fill;

/// Between a button and the next, past the hint of its key: as on every stage.
const BUTTON_GAP: f32 = super::stage::ACTION_GAP;
/// What a key's hint takes beside its button.
const HINT_W: f32 = 44.0;

/// What the curtain names and shows.
pub struct Scene<'a> {
    /// The game, or empty for a stream without one.
    pub game: &'a str,
    /// The PC.
    pub pc: &'a str,
    /// The PC and game its cover is kept under (`Host::art`).
    pub host_id: u64,
    pub app_id: i32,
    /// The cover, when the launcher has it; the game's tile otherwise.
    pub art: Option<&'a Art>,
    /// The launcher's start kept its stage: the curtain goes on the same way, with the game's wide art if there is some.
    pub kept: Option<&'a KeptStart>,
    pub wide: Option<&'a Art>,
    pub view: &'a View,
    /// Active input-device hints for Show PC screen and Cancel (`InputSource::go` / `back`).
    pub go_hint: &'a [crate::glyphs::Piece],
    pub cancel_hint: &'a [crate::glyphs::Piece],
}

impl Scene<'_> {
    /// What the cover's tile and the first line name: the game, else the PC.
    fn title(&self) -> &str {
        if self.game.trim().is_empty() {
            self.pc
        } else {
            self.game
        }
    }
}

/// A button the player pressed on the curtain.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Pressed {
    ShowScreen,
    Cancel,
}

fn local_size(amount: &str) -> String {
    if crate::strings::current().decimal_comma() {
        amount.replace('.', ",")
    } else {
        amount.to_owned()
    }
}

/// The card's line in the user's language, with the launcher's name in it.
pub fn attention_line(attention: &Attention) -> String {
    let line = curtain_words(attention.words);
    if let Some(size) = &attention.progress
        && size.done.is_empty()
    {
        return format!("{line} · {}", local_size(&size.total));
    }
    match attention.launcher {
        Some(name) => fill(line, &[&name]),
        None => line.to_owned(),
    }
}

/// How much of an update is here, where the launcher says so.
fn downloaded(attention: &Attention) -> Option<String> {
    let size = attention.progress.as_ref()?;
    (!size.done.is_empty()).then(|| {
        fill(
            curtain_words(DOWNLOADED),
            &[&local_size(&size.done), &local_size(&size.total)],
        )
    })
}

/// The stage word under the game's name: the host's, or the connection's own before its first.
pub fn stage_word(view: &View) -> &'static str {
    view.stage.map_or_else(|| tr("Connecting"), curtain_words)
}

/// The curtain over the whole window, painted in `ui`'s layer; the button pressed this frame.
pub fn show(ui: &mut Ui, scene: &Scene<'_>) -> Option<Pressed> {
    let ctx = ui.ctx().clone();
    let screen = ctx.content_rect();
    if let Some(kept) = scene.kept {
        return kept.draw(|| on_stage(ui, scene, kept));
    }
    ui.painter().add(ground(screen));
    let faces = faces(scene);
    let (across, _) = words_column(&ctx);
    let rows = rows(ui, &faces, across.span());
    let actions_h = rows.last().map_or(0.0, |last| last.bottom());
    let game = Id::unique(("stage", scene.host_id, scene.app_id as u32));
    let under = Under {
        id: Id::unique("curtain-stage"),
        game,
        picture: picture(
            &ctx,
            scene,
            Id::unique(("cover-in", scene.host_id, scene.app_id as u32)),
        ),
    };
    let placed = words(scene, ui, under, actions_h);
    let mut pressed = None;
    for ((face, id, hint, press), row) in faces.into_iter().zip(rows) {
        let rect = row.translate(placed.actions.min.to_vec2());
        let face = face.on_art(placed.over_art);
        let button = button_in(ui, rect, Id::unique(id), face, true);
        if !hint.is_empty() {
            let at = pos2(rect.right() + space::S, rect.center().y);
            crate::glyphs::paint(ui, at, hint);
        }
        if button.clicked() {
            pressed = Some(press);
        }
    }
    pressed
}

/// The curtain as [`front`] shows a start. The app does what the keys say, a pointer presses them here.
fn on_stage(ui: &mut Ui, scene: &Scene<'_>, kept: &KeptStart) -> Option<Pressed> {
    let ctx = ui.ctx().clone();
    ui.painter().add(ground(ctx.content_rect()));
    let id = Id::unique(("cover-in", scene.host_id, scene.app_id as u32));
    let picture = match scene.wide {
        Some(Art::Ready(art)) => Picture::Wide {
            art: art.clone(),
            soft: crate::ambient::soft_texture(&ctx, art.id()),
        },
        _ => picture(&ctx, scene, id),
    };
    let asked = scene.view.attention.as_ref();
    let asks = asked.map(attention_line);
    let starting = if scene.game.trim().is_empty() {
        tr("Connecting")
    } else {
        tr("Starting game")
    };
    let word = asks.as_deref().unwrap_or(starting);
    let line = |words, rows| front::Under {
        words,
        ink: *ON_SURFACE_VARIANT,
        rows,
        spare: false,
    };
    let amount = asked.and_then(downloaded);
    let lines = match asked {
        Some(asked) if asked.is_download() => vec![line(amount.as_deref().unwrap_or(""), 2)],
        Some(asked) => {
            let window = front::Under {
                spare: true,
                ..line(asked.title.as_str(), 1)
            };
            vec![window, line(curtain_words(HINT), 3)]
        }
        None => vec![line(stage_word(scene.view), 1)],
    };
    let show = front::KeyHint {
        id: Id::unique("curtain-show-screen"),
        pieces: scene.go_hint,
        does: curtain_words(SHOW_SCREEN),
    };
    let cancel = front::KeyHint {
        id: Id::unique("curtain-cancel"),
        pieces: scene.cancel_hint,
        does: tr("Cancel"),
    };
    let (shows, cancels) = (show.id, cancel.id);
    let keys: Vec<_> = scene
        .view
        .dismissible
        .then_some(show)
        .into_iter()
        .chain([cancel])
        .collect();
    let ink = if asked.is_some() { *WARN } else { *OK };
    let pressed = front::Start {
        look: &kept.look,
        before: kept.before.as_ref(),
        host: scene.host_id,
        app: scene.app_id as u32,
        picture,
        status: stage::Line::new(scene.pc, Color32::from_gray(230)).dot(ink),
        title: scene.title(),
        word,
        lines: lines
            .into_iter()
            .filter(|line| !line.words.is_empty() && line.words != word)
            .collect(),
        ring: if asked.is_some() {
            front::Ring::Waits
        } else {
            front::Ring::Turning(None)
        },
        keys: &keys,
    }
    .show(ui);
    match pressed {
        Some(id) if id == shows => Some(Pressed::ShowScreen),
        Some(id) if id == cancels => Some(Pressed::Cancel),
        _ => None,
    }
}

/// A solid ground keeps all video behind the curtain until the user can see it.
fn ground(screen: Rect) -> egui::Shape {
    egui::Shape::rect_filled(screen.expand(2.0), 0.0, *NIGHT)
}

/// The game's cover and its colours, or its tile.
fn picture(ctx: &egui::Context, scene: &Scene<'_>, id: Id) -> Picture {
    let title = scene.title().to_owned();
    let sharp = Sharp {
        id,
        art: scene.art.cloned(),
        title,
    };
    match scene.art {
        Some(Art::Ready(texture)) => Picture::Cover {
            soft: crate::ambient::soft_texture(ctx, texture.id()),
            sharp,
        },
        Some(Art::Loading | Art::Dropped) => Picture::Cover { soft: None, sharp },
        Some(Art::Missing) | None => {
            use nightjar_policy::tile::{tile_pair, title_hash};
            let hue = tile_pair(title_hash(&sharp.title));
            Picture::Tile { hue, sharp }
        }
    }
}

/// The PC, the game and the stage word, or who wants the player and what to do about it.
fn words(scene: &Scene<'_>, ui: &Ui, under: Under, actions_h: f32) -> Placed {
    let quiet = *ON_SURFACE_VARIANT;
    let line = |words, rows| Line {
        words,
        ink: quiet,
        rows,
    };
    let asked = scene.view.attention.as_ref();
    let asks = asked.map(attention_line);
    let (lead, status) = match &asks {
        Some(asks) => (Lead::Dot(*WARN), asks.as_str()),
        None if scene.game.trim().is_empty() => (Lead::Turning, tr("Connecting")),
        None => (Lead::Turning, scene.pc),
    };
    let amount = asked.and_then(downloaded);
    let lines = match asked {
        Some(asked) if asked.is_download() => amount
            .as_deref()
            .map(|text| line(text, 2))
            .into_iter()
            .collect(),
        Some(asked) => {
            let window = Some(asked.title.as_str()).filter(|title| !title.is_empty());
            let window = window.map(|title| line(title, 2));
            window
                .into_iter()
                .chain([line(curtain_words(HINT), 4)])
                .collect()
        }
        None => vec![line(stage_word(scene.view), 2)],
    };
    let words = Words {
        lead,
        status,
        title: scene.title(),
        lines,
        done: None,
    };
    words.show(ui, under, actions_h)
}

type Button<'a> = (
    Face<'static>,
    &'static str,
    &'a [crate::glyphs::Piece],
    Pressed,
);

fn faces<'a>(scene: &Scene<'a>) -> Vec<Button<'a>> {
    let cancel = Face::new(None, tr("Cancel"), Tone::Quiet, Size::STAGE);
    let show = Face::new(None, curtain_words(SHOW_SCREEN), Tone::Primary, Size::STAGE);
    let show = scene.view.dismissible.then_some((
        show,
        "curtain-show-screen",
        scene.go_hint,
        Pressed::ShowScreen,
    ));
    show.into_iter()
        .chain([(cancel, "curtain-cancel", scene.cancel_hint, Pressed::Cancel)])
        .collect()
}

/// Where the buttons go from the start of their room: beside each other, or one under the other
/// where `room` is too narrow for that.
fn rows(ui: &Ui, faces: &[Button<'_>], room: f32) -> Vec<Rect> {
    let height = Size::STAGE.height;
    let one = Rect::from_min_size(Pos2::ZERO, vec2(room, height));
    let mut at = Pos2::ZERO;
    faces
        .iter()
        .map(|(face, _, hint, _)| {
            let size = stage_button(ui, one, face).size();
            let taken = size.x + if hint.is_empty() { 0.0 } else { HINT_W };
            if at.x > 0.0 && at.x + taken > room {
                at = pos2(0.0, at.y + height + BUTTON_GAP);
            }
            let rect = Rect::from_min_size(at, size);
            at.x += taken + BUTTON_GAP;
            rect
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::strings::{Lang, with_lang};
    use crate::theme::{self, Look};
    use egui::{Event, PointerButton, Shape};
    use nightjar_policy::launch_curtain::{OPENING, SIGN_IN, UAC};

    struct Drawn {
        texts: Vec<String>,
        /// When the last frame wants the next one.
        next: std::time::Duration,
        pressed: Option<Pressed>,
        canvas: crate::shot::Canvas,
    }

    /// The curtain over a white frame for a few frames at 1280×800, as the stream's overlay draws
    /// it; `click` names a button to press and release on the way.
    fn draw(view: &View, click: Option<&str>) -> Drawn {
        draw_with_hints(view, click, &[], &[], Lang::En, None)
    }

    fn draw_with_hints(
        view: &View,
        click: Option<&str>,
        go_hint: &[crate::glyphs::Piece],
        cancel_hint: &[crate::glyphs::Piece],
        lang: Lang,
        kept: Option<KeptStart>,
    ) -> Drawn {
        theme::own_look(Look::Night);
        let ctx = egui::Context::default();
        theme::apply(&ctx);
        theme::set_over_video(&ctx, true);
        let screen = Rect::from_min_size(Pos2::ZERO, vec2(1280.0, 800.0));
        let scene = Scene {
            game: "Open World",
            pc: "Living Room PC",
            host_id: 7,
            app_id: 3,
            art: None,
            kept: kept.as_ref(),
            wide: None,
            view,
            go_hint,
            cancel_hint,
        };
        let (mut target, mut pressed) = (None, None);
        let mut next = std::time::Duration::ZERO;
        let (mut shapes, mut textures) = (Vec::new(), egui::TexturesDelta::default());
        for frame in 0..6 {
            let button = |down| Event::PointerButton {
                pos: target.unwrap_or_default(),
                button: PointerButton::Primary,
                pressed: down,
                modifiers: Default::default(),
            };
            let events = match (target, frame) {
                (Some(at), 3) => vec![Event::PointerMoved(at), button(true)],
                (Some(_), 4) => vec![button(false)],
                _ => Vec::new(),
            };
            let input = egui::RawInput {
                screen_rect: Some(screen),
                events,
                time: Some(f64::from(frame) / 60.0),
                ..Default::default()
            };
            let output = with_lang(lang, || {
                ctx.run_ui(input, |ui| {
                    ui.painter().rect_filled(screen, 0, Color32::WHITE);
                    pressed = pressed.or(show(ui, &scene));
                })
            });
            if target.is_none()
                && let Some(id) = click
            {
                target = ctx.read_response(Id::unique(id)).map(|r| r.rect.center());
            }
            next = output.viewport_output[&egui::ViewportId::ROOT].repaint_delay;
            textures.append(output.textures_delta);
            shapes = output.shapes;
        }
        let mut texts = Vec::new();
        fn walk(shape: &Shape, out: &mut Vec<String>) {
            match shape {
                Shape::Vec(list) => list.iter().for_each(|shape| walk(shape, out)),
                Shape::Text(text) => out.push(text.galley.text().to_owned()),
                _ => {}
            }
        }
        shapes
            .iter()
            .for_each(|clipped| walk(&clipped.shape, &mut texts));
        let primitives = ctx.tessellate(shapes, 1.0);
        let mut canvas = crate::shot::Canvas::new(1280, 800);
        canvas.update_textures(&textures);
        canvas.paint(&primitives, 1.0);
        textures.clear();
        theme::own_palette();
        Drawn {
            texts,
            next,
            pressed,
            canvas,
        }
    }

    fn has(drawn: &Drawn, text: &str) -> bool {
        drawn.texts.iter().any(|t| t == text)
    }

    /// The curtain covers the start of a stream, and an LG TV draws as often as it is asked to.
    #[test]
    fn the_turning_ring_asks_for_sixty_frames_a_second_and_no_more() {
        let view = View {
            stage: Some(OPENING),
            attention: None,
            dismissible: true,
        };
        let next = draw(&view, None).next.as_secs_f64();
        assert!((next - 1.0 / 60.0).abs() < 1e-6, "{next}");
    }

    #[test]
    fn the_curtain_hides_the_picture_and_names_the_game_its_pc_and_the_stage() {
        let view = View {
            stage: Some(OPENING),
            attention: None,
            dismissible: true,
        };
        let drawn = draw(&view, None);
        for text in [
            "Open World",
            "Living Room PC",
            "Opening window",
            "Show PC screen",
            "Cancel",
        ] {
            assert!(has(&drawn, text), "{text} in {:?}", drawn.texts);
        }
        // The white frame under it shows nowhere: not at a corner, nor between cover and words.
        for (x, y) in [(2, 2), (1277, 797), (640, 40), (900, 790)] {
            let seen = drawn.canvas.pixel(x, y);
            assert!(
                seen[..3].iter().all(|c| *c < 0.3) && seen[3] > 0.99,
                "dark and opaque at {x},{y}: {seen:?}"
            );
        }
    }

    #[test]
    fn show_pc_screen_waits_for_the_picture_and_cancel_is_always_there() {
        let view = View {
            stage: None,
            attention: None,
            dismissible: false,
        };
        let drawn = draw(&view, Some("curtain-cancel"));
        assert!(
            has(&drawn, "Connecting") && !has(&drawn, "Show PC screen"),
            "{:?}",
            drawn.texts
        );
        assert_eq!(drawn.pressed, Some(Pressed::Cancel));

        let view = View {
            stage: Some(OPENING),
            attention: None,
            dismissible: true,
        };
        assert_eq!(
            draw(&view, Some("curtain-show-screen")).pressed,
            Some(Pressed::ShowScreen)
        );
        assert_eq!(
            draw(&view, None).pressed,
            None,
            "nothing is pressed without a click"
        );
    }

    #[test]
    fn the_card_says_who_wants_the_player_with_the_window_and_the_hint() {
        let attention = Attention {
            progress: None,
            words: SIGN_IN,
            launcher: Some("Steam"),
            title: "Steam Guard - Computer Authorization Required".into(),
        };
        let view = View {
            stage: Some(nightjar_policy::launch_curtain::STARTING),
            attention: Some(attention),
            dismissible: true,
        };
        let drawn = draw(&view, None);
        for text in [
            "Steam wants you to sign in",
            "Steam Guard - Computer Authorization Required",
            HINT.en,
            "Show PC screen",
            "Cancel",
        ] {
            assert!(has(&drawn, text), "{text} in {:?}", drawn.texts);
        }
        assert!(
            !has(&drawn, "Starting game"),
            "the card stands in the stage word's place"
        );
    }

    #[test]
    fn the_cards_line_fills_the_launchers_name_in_the_users_language() {
        let named = Attention {
            progress: None,
            words: SIGN_IN,
            launcher: Some("Epic Games"),
            title: String::new(),
        };
        assert_eq!(
            with_lang(Lang::En, || attention_line(&named)),
            "Epic Games wants you to sign in"
        );
        let german = with_lang(Lang::De, || attention_line(&named));
        assert!(
            german.contains("Epic Games") && german != "Epic Games wants you to sign in",
            "{german}"
        );
        let windows = Attention {
            progress: None,
            words: UAC,
            launcher: None,
            title: String::new(),
        };
        assert_eq!(with_lang(Lang::En, || attention_line(&windows)), UAC.en);
    }

    #[test]
    fn button_hints_follow_active_input_source() {
        use crate::glyphs::Piece;
        let view = View {
            stage: Some(OPENING),
            attention: None,
            dismissible: true,
        };
        let go = [Piece::Face("A")];
        let back = [Piece::Face("B")];
        let drawn = draw_with_hints(&view, None, &go, &back, Lang::En, None);
        assert!(has(&drawn, "Show PC screen") && has(&drawn, "Cancel"));
        assert!(has(&drawn, "A") && has(&drawn, "B"), "{:?}", drawn.texts);
    }

    use rubylight_protocol::launch_curtain::DownloadState;

    fn steam_view(state: DownloadState) -> View {
        use rubylight_protocol::launch_curtain::{CurtainState, Download, Phase};
        let now = std::time::Instant::now();
        let mut curtain = nightjar_policy::launch_curtain::Curtain::new(now);
        curtain.picture(now);
        curtain.heard(
            now,
            CurtainState {
                phase: Phase::StartingApp,
                download: Some(Download {
                    state,
                    done: if state == DownloadState::Paused {
                        3_435_973_837
                    } else {
                        0
                    },
                    total: 8_697_308_774,
                }),
                ..Default::default()
            },
        );
        curtain.view()
    }

    #[test]
    fn steam_shows_downloaded_bytes_instead_of_prompt_instructions() {
        let drawn = draw(&steam_view(DownloadState::Updating), None);
        assert!(has(&drawn, "Steam is updating this game first · 8.1 GB"));
        let queued = draw(&steam_view(DownloadState::Waiting), None);
        assert!(has(&queued, "Steam update queued · 8.1 GB"));
        assert!(!has(&drawn, HINT.en));
        let german = draw_with_hints(
            &steam_view(DownloadState::Paused),
            None,
            &[],
            &[],
            Lang::De,
            None,
        );
        assert!(has(&german, "3,2 von 8,1 GB heruntergeladen"));
    }

    /// On a look whose start keeps its stage the curtain hides the picture as well, and says and does the same.
    #[test]
    fn a_kept_stages_curtain_says_and_does_what_the_other_one_does() {
        let kept = || Some(KeptStart::showcase());
        let mut view = View {
            stage: Some(OPENING),
            attention: None,
            dismissible: false,
        };
        let drawn = draw_with_hints(&view, Some("curtain-cancel"), &[], &[], Lang::En, kept());
        for text in [
            "Open World",
            "Living Room PC",
            "Starting game",
            "Opening window",
            "Cancel",
        ] {
            assert!(has(&drawn, text), "{text} in {:?}", drawn.texts);
        }
        assert!(!has(&drawn, "Show PC screen"));
        assert_eq!(drawn.pressed, Some(Pressed::Cancel));
        for (x, y) in [(2, 2), (1277, 797), (640, 40), (900, 790)] {
            let seen = drawn.canvas.pixel(x, y);
            assert!(seen[..3].iter().all(|c| *c < 0.6) && seen[3] > 0.99);
        }

        view.dismissible = true;
        view.attention = Some(Attention {
            progress: None,
            words: SIGN_IN,
            launcher: Some("Steam"),
            title: "Steam Guard".into(),
        });
        let drawn = draw_with_hints(
            &view,
            Some("curtain-show-screen"),
            &[],
            &[],
            Lang::En,
            kept(),
        );
        for text in ["Steam wants you to sign in", "Steam Guard", HINT.en] {
            assert!(has(&drawn, text), "{text} in {:?}", drawn.texts);
        }
        assert_eq!(drawn.pressed, Some(Pressed::ShowScreen));
        let paused = steam_view(DownloadState::Paused);
        let drawn = draw_with_hints(&paused, None, &[], &[], Lang::De, kept());
        assert!(has(&drawn, "3,2 von 8,1 GB heruntergeladen"));
        assert!(
            crate::theme::plugin::active().is_none(),
            "the stream keeps its own look"
        );
    }

    /// The curtain's stage and its card over a white frame, for the eye:
    /// `NIGHTJAR_SHOTS=<dir> cargo test -p nightjar-desktop-ui --lib launch_curtain_screenshots -- --ignored`.
    #[test]
    #[ignore = "writes PNGs; set NIGHTJAR_SHOTS"]
    fn launch_curtain_screenshots() {
        let Some(dir) = std::env::var_os("NIGHTJAR_SHOTS").map(std::path::PathBuf::from) else {
            return;
        };
        std::fs::create_dir_all(&dir).expect("the folder for the screenshots");
        let sign_in = Attention {
            progress: None,
            words: SIGN_IN,
            launcher: Some("Steam"),
            title: "Steam Guard - Computer Authorization Required".into(),
        };
        let cases = [
            ("curtain-steam", steam_view(DownloadState::Updating)),
            ("curtain-steam-queued", steam_view(DownloadState::Waiting)),
            (
                "curtain-opening",
                View {
                    stage: Some(OPENING),
                    attention: None,
                    dismissible: true,
                },
            ),
            (
                "curtain-waiting",
                View {
                    stage: None,
                    attention: None,
                    dismissible: false,
                },
            ),
            (
                "curtain-sign-in",
                View {
                    stage: Some(nightjar_policy::launch_curtain::STARTING),
                    attention: Some(sign_in),
                    dismissible: true,
                },
            ),
            (
                "curtain-uac",
                View {
                    stage: None,
                    attention: Some(Attention {
                        progress: None,
                        words: UAC,
                        launcher: None,
                        title: String::new(),
                    }),
                    dismissible: true,
                },
            ),
        ];
        draw_with_hints(
            &steam_view(DownloadState::Paused),
            None,
            &[],
            &[],
            Lang::De,
            None,
        )
        .canvas
        .save(&dir.join("curtain-steam-paused-de.png"));
        for (name, view) in cases {
            draw(&view, None)
                .canvas
                .save(&dir.join(format!("{name}.png")));
            let key = |name: &str| [crate::glyphs::Piece::Key(name.into())];
            let kept = Some(KeptStart::showcase());
            draw_with_hints(&view, None, &key("OK"), &key("Back"), Lang::En, kept)
                .canvas
                .save(&dir.join(format!("{name}-kept.png")));
        }
    }
}
