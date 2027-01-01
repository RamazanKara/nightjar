//! Pictures of what stands over a stream outside the Control Center's own modules, for a look at them
//! side by side: `NIGHTJAR_SHOTS=<dir> cargo test -p nightjar-desktop-ui --lib overlay_screenshots --
//! --ignored`.

use egui::{Align2, Color32, Context, Rect, Ui, vec2};
use nightjar_policy::control_center::{Dock, Surface};
use rubylight_native_api::mcp_ipc::{
    AgentActionEntry, AgentActionOutcome, AgentHudSnapshot, AgentState,
};

use super::*;
use crate::input_source::InputSource;
use crate::theme::{self, Look};
use crate::ui::control_center as center;

fn folder() -> Option<std::path::PathBuf> {
    let dir = std::path::PathBuf::from(std::env::var_os("NIGHTJAR_SHOTS")?);
    std::fs::create_dir_all(&dir).expect("the folder for the screenshots");
    Some(dir)
}

/// Draws `add` over a flat picture of `video`'s colour and saves it as `name`.
fn shoot(name: &str, size: egui::Vec2, look: Look, video: Color32, mut add: impl FnMut(&Context)) {
    let Some(dir) = folder() else {
        return;
    };
    theme::own_look(look);
    let ctx = Context::default();
    theme::apply(&ctx);
    theme::set_over_video(&ctx, true);
    // A dialog that still fades in would look dim.
    ctx.global_style_mut(|style| style.animation_time = 0.0);
    let scale = crate::shot::scale();
    let (mut shapes, mut textures) = (Vec::new(), egui::TexturesDelta::default());
    for _ in 0..5 {
        let mut input = egui::RawInput {
            screen_rect: Some(Rect::from_min_size(egui::Pos2::ZERO, size)),
            ..Default::default()
        };
        let window = input.viewports.entry(egui::ViewportId::ROOT).or_default();
        window.native_pixels_per_point = Some(scale);
        let output = ctx.run_ui(input, |ui| {
            let ctx = ui.ctx().clone();
            ui.painter().rect_filled(ctx.content_rect(), 0, video);
            add(&ctx);
        });
        textures.append(output.textures_delta);
        shapes = output.shapes;
    }
    let primitives = ctx.tessellate(shapes, scale);
    let pixels = size * scale;
    let mut canvas = crate::shot::Canvas::new(pixels.x as usize, pixels.y as usize);
    canvas.update_textures(&textures);
    canvas.paint(&primitives, scale);
    textures.clear();
    canvas.save(&dir.join(format!("{name}.png")));
    theme::own_palette();
}

/// `add` as a page one level down in the Control Center.
fn page(ctx: &Context, title: &str, state: &mut center::State, add: impl FnOnce(&mut Ui)) {
    let frame = center::Frame {
        title,
        line: "Open World · Living Room PC",
        telemetry_dot: None,
        surface: Surface::Baked,
        input: InputSource::Pad(crate::glyphs::Style::Xbox),
        sub_page: true,
        side: None,
        sides: None,
    };
    center::show(
        ctx,
        state,
        &Dock::default(),
        &frame,
        |ui, _| add(ui),
        |ui| {
            crate::menu_style::primary(ui, tr("Return to stream"), Some("B"));
        },
    );
}

const GRAY: Color32 = Color32::from_gray(150);
const CASES: [(&str, Look, Color32); 4] = [
    ("bright", Look::Night, Color32::WHITE),
    ("dark", Look::Night, Color32::from_gray(18)),
    ("day", Look::Day, GRAY),
    ("contrast", Look::HighContrast, GRAY),
];

#[test]
#[ignore = "writes PNGs; set NIGHTJAR_SHOTS"]
fn access_notice_screenshots() {
    let size = vec2(1280.0, 720.0);
    shoot("desktop-warning", size, Look::Night, GRAY, |ctx| {
        toast(
            ctx,
            "Save your game. Access to this PC ends in 5 minutes or less.",
        );
    });
}

#[test]
#[ignore = "writes PNGs; set NIGHTJAR_SHOTS"]
fn hud_overlay_screenshots() {
    let line = "DEMO · 120 fps · 4 ms · HEVC";
    let lines: Vec<(String, String)> = [
        ("fps", "119.9 shown · 120.0 received"),
        ("Video", "58.2 Mbps · 71.0 on the wire"),
        ("Network", "4 ms ±1 · 0.00% loss"),
        ("Client", "1.80 ms decode · 0.42 render"),
        ("PC GPU", "61% · 58 °C · 231 W · encoder 23%"),
    ]
    .map(|(key, value)| (key.to_owned(), value.to_owned()))
    .to_vec();
    let health = [0x69, 0xdb, 0x7c];
    for (name, look, video) in CASES {
        shoot(
            &format!("hud-{name}"),
            vec2(1280.0, 720.0),
            look,
            video,
            |ctx| {
                let compact = Stats::Compact {
                    mark: "●",
                    health,
                    text: line,
                    notice: None,
                };
                stats(
                    ctx,
                    Align2::LEFT_TOP,
                    vec2(12.0, 12.0),
                    compact,
                    StatsLook::default(),
                );
                toast(ctx, "The game started at 1920 × 1080.");
                sw_decode_badge(ctx, "");
                prompt(ctx, "prompt-shot", |ui| {
                    heading(ui, "Remote Input connected");
                    super::line(ui, "Keyboard, mouse and controllers control the PC.");
                });
                floating_orb(ctx, &mut FloatingOrbState::default());
            },
        );
        shoot(
            &format!("hud-lines-{name}"),
            vec2(640.0, 240.0),
            look,
            video,
            |ctx| {
                let what = Stats::Lines {
                    title: "DEMO · 2560 × 1440 120 fps, HEVC · 10-bit",
                    lines: &lines,
                };
                let look = StatsLook::default();
                stats(ctx, Align2::LEFT_TOP, vec2(12.0, 12.0), what, look);
            },
        );
        shoot(
            &format!("hud-micro-{name}"),
            vec2(640.0, 120.0),
            look,
            video,
            |ctx| {
                let what = Stats::Micro {
                    mark: "●",
                    health,
                    text: "DEMO · 120 · 4ms · 0%",
                    notice: Some("The PC lowered the bitrate"),
                };
                let look = StatsLook::default();
                stats(ctx, Align2::LEFT_TOP, vec2(12.0, 12.0), what, look);
            },
        );
    }
}

/// The round button at rest and under the pointer, or with the menu open, over pictures it has to stay
/// readable on.
#[test]
#[ignore = "writes PNGs; set NIGHTJAR_SHOTS"]
fn round_button_screenshots() {
    let videos = [
        ("white", Color32::WHITE),
        ("sky", Color32::from_rgb(120, 170, 220)),
        ("grass", Color32::from_rgb(90, 120, 60)),
        ("dark", Color32::from_rgb(30, 30, 34)),
        ("black", Color32::BLACK),
        ("red", Color32::from_rgb(190, 30, 40)),
    ];
    for (tag, look) in [("night", Look::Night), ("contrast", Look::HighContrast)] {
        for (name, video) in videos {
            shoot(&format!("orb-{tag}-{name}"), vec2(300.0, 120.0), look, video, |ctx| {
                egui::Area::new(egui::Id::unique("orbs"))
                    .fixed_pos(egui::Pos2::ZERO)
                    .fade_in(false)
                    .show(ctx, |ui| {
                        for (x, size, lit) in [(20.0, 40.0, false), (80.0, 40.0, true), (150.0, 80.0, false)] {
                            let place = Rect::from_min_size(egui::pos2(x, 20.0), vec2(size, size));
                            paint_orb(ui.painter(), place, lit);
                        }
                    });
            });
        }
    }
}

/// The performance overlay alone in the corner of whole screens: once over white and once over black,
/// from which a script puts it over any picture. The files are named by screen, Interface scale,
/// mode, size and opacity.
#[test]
#[ignore = "writes PNGs; set NIGHTJAR_SHOTS"]
fn size_overlay_screenshots() {
    use crate::ui::viewport_scale::{Screen, overlay_size_on, zoom_percent};
    let lines = |lines: &[(&str, &str)]| -> Vec<(String, String)> {
        let own = |(key, value): &(&str, &str)| ((*key).to_owned(), (*value).to_owned());
        lines.iter().map(own).collect()
    };
    let statistics = lines(&STATISTICS);
    let debug = lines(&DEBUG);
    let stream = "DEMO · 3840 × 2160 120 fps, AV1";
    let heading = format!("{stream} · 10-bit");
    for (screen, points, height, scale) in [
        ("4k-200", 2.0, 1080.0, 0),
        ("4k-200-ui85", 2.0, 1080.0, 85),
        ("4k-100", 1.0, 2160.0, 0),
        ("1440p", 1.0, 1440.0, 0),
        ("1080p", 1.0, 1080.0, 0),
    ] {
        let interface = zoom_percent(scale, Some(height), points) as f32;
        let on = overlay_size_on(interface, &Screen::new(Some(height), points));
        for (mode, what) in [
            (
                "compact",
                Stats::Compact {
                    mark: "●",
                    health: [0x69, 0xdb, 0x7c],
                    text: "DEMO · 119.9 fps · 1 ms RTT · 0.0% loss",
                    notice: None,
                },
            ),
            (
                "micro",
                Stats::Micro {
                    mark: "●",
                    health: [0x69, 0xdb, 0x7c],
                    text: "DEMO · 120 · 1ms · 0%",
                    notice: None,
                },
            ),
            (
                "statistics",
                Stats::Lines {
                    title: &heading,
                    lines: &statistics,
                },
            ),
            (
                "debug",
                Stats::Lines {
                    title: stream,
                    lines: &debug,
                },
            ),
        ] {
            for (size, opacity) in [(0, 80), (0, 100), (100, 80)] {
                for (ground, video) in [("white", Color32::WHITE), ("black", Color32::BLACK)] {
                    let name = format!("overlay-{screen}-{mode}-{size}-{opacity}-{ground}");
                    let pixels = vec2(1400.0, 1400.0);
                    shoot_at(&name, pixels, points, interface / 100.0, video, |ctx| {
                        let look = StatsLook::sized(opacity, size, on, ctx);
                        stats(ctx, Align2::LEFT_TOP, vec2(16.0, 16.0), what, look);
                    });
                }
            }
        }
    }
}

/// What `stream::overlay::statistics` and `hardware` write for a 4K stream at 120 fps.
const STATISTICS: [(&str, &str); 7] = [
    ("fps", "119.9 shown · 120.0 received"),
    ("Video", "98.3 Mbps · 118.2 on the wire"),
    ("Network", "1 ms ±0 · 0.00% loss"),
    ("Host", "4.4 ms · 6.8 incl. send · 2.1 capture"),
    ("Client", "0.15 ms decode · 0.42 render"),
    ("PC CPU", "23%"),
    ("PC GPU", "61% · 58 °C · 231 W · encoder 23%"),
];

/// Debug's lines for the same stream, without the first, which is the heading.
const DEBUG: [(&str, &str); 26] = [
    ("Picture", "10-bit 4:2:0, HDR10"),
    ("Decoder", "Vulkan Video (AV1)"),
    ("Frames", "120 in, 120 decoded, 120 shown"),
    ("Network", "1.1 ms RTT (±0.3), 0.0% frames lost"),
    ("Receive", "2.6 ms first packet to frame"),
    ("Decode", "0.15 ms"),
    ("Render", "0.42 ms"),
    ("Present wait", "0.31 ms (GPU, display, compositor)"),
    ("Display wait", "1.20 ms (its turn and the present wait)"),
    ("Pacing", "PC frame times, tear-free, hold 1.8 ms, 0 late"),
    ("Mouse", "automatic, captured"),
    ("Host processing", "4.4 ms"),
    ("Host to network", "6.8 ms present to send, 2.3 ms encode"),
    (
        "Latency",
        "14.3 ms (±1.1 ms) · p95 16.8 ms capture to display",
    ),
    (
        "Audio",
        "Opus · 0.512 Mbps · stereo · 48 kHz · 32-bit float, 18 ms buffered",
    ),
    ("Bitrate", "111.0 Mbps, automatic"),
    ("Screen", "120 Hz"),
    ("On the wire", "118.2 Mbps with FEC and audio"),
    ("PC CPU", "23.4%"),
    (
        "PC sample",
        "1791712800000 ms since Unix epoch · Interval: 1000 ms",
    ),
    ("GPU 0", "AMD Radeon RX 9070 XT"),
    (
        "Usage",
        "61.0% · GPU clock: 2400 MHz · Memory clock: 2500 MHz",
    ),
    ("Video encoder", "23.0%"),
    (
        "Temperatures",
        "GPU: 58.0 °C · Hotspot: 71.0 °C · Memory: 80.0 °C",
    ),
    ("Power", "GPU: 231.0 W · Board: 268.0 W"),
    ("VRAM", "9120 MB (55.7%)"),
];

/// [`shoot`] on a screen of `points` pixels to a point, with the pass at `zoom`; `pixels` is the part
/// of it that is saved.
fn shoot_at(
    name: &str,
    pixels: egui::Vec2,
    points: f32,
    zoom: f32,
    video: Color32,
    mut add: impl FnMut(&Context),
) {
    let Some(dir) = folder() else {
        return;
    };
    theme::own_look(Look::Night);
    let ctx = Context::default();
    theme::apply(&ctx);
    theme::set_over_video(&ctx, true);
    ctx.set_zoom_factor(zoom);
    let (mut shapes, mut textures) = (Vec::new(), egui::TexturesDelta::default());
    for _ in 0..4 {
        let mut input = egui::RawInput {
            screen_rect: Some(Rect::from_min_size(
                egui::Pos2::ZERO,
                pixels / (points * zoom),
            )),
            ..Default::default()
        };
        let viewport = input.viewports.entry(egui::ViewportId::ROOT).or_default();
        viewport.native_pixels_per_point = Some(points);
        let output = ctx.run_ui(input, |ui| {
            let ctx = ui.ctx().clone();
            ui.painter().rect_filled(ctx.content_rect(), 0, video);
            add(&ctx);
        });
        textures.append(output.textures_delta);
        shapes = output.shapes;
    }
    assert!(
        (ctx.pixels_per_point() - points * zoom).abs() < 0.001,
        "{name}"
    );
    let primitives = ctx.tessellate(shapes, ctx.pixels_per_point());
    let mut canvas = crate::shot::Canvas::new(pixels.x as usize, pixels.y as usize);
    canvas.update_textures(&textures);
    canvas.paint(&primitives, points * zoom);
    textures.clear();
    canvas.save(&dir.join(format!("{name}.png")));
    theme::own_palette();
}

#[test]
#[ignore = "writes PNGs; set NIGHTJAR_SHOTS"]
fn agent_overlay_screenshots() {
    let entry = |summary: &str, outcome| AgentActionEntry {
        timestamp_ms: 12_000,
        tool: "mouse_action".into(),
        summary: summary.into(),
        outcome,
    };
    let actions = vec![
        entry("move 640, 360", AgentActionOutcome::Allowed),
        entry("click", AgentActionOutcome::Denied),
    ];
    for (name, look, video) in CASES {
        for state in [
            AgentState::Active,
            AgentState::HumanPaused,
            AgentState::AwaitingApproval,
            AgentState::Killed,
        ] {
            let hud = AgentHudSnapshot {
                enabled: true,
                active: state == AgentState::Active,
                paused: state == AgentState::HumanPaused,
                state,
                takeover_hotkey: "Ctrl+Alt+Shift+K".into(),
                cooldown_remaining_ms: 2_400,
                recent_actions: actions.clone(),
            };
            let mut feed = state == AgentState::Active;
            shoot(
                &format!("agent-{state:?}-{name}"),
                vec2(1280.0, 260.0),
                look,
                video,
                |ctx| {
                    agent_banner(ctx, &hud, &mut feed);
                },
            );
        }
    }
}

#[test]
#[ignore = "writes PNGs; set NIGHTJAR_SHOTS"]
fn party_audio_overlay_screenshots() {
    use rubylight_native_api::party_audio::{
        DuckingLevel, HostOutputMode, HostOutputState, OwnMix, PartyAudioState, SlotMix,
    };
    let slot = |slot_id, name: &str, owner, speaking| SlotMix {
        slot_id,
        device_name: name.into(),
        is_owner: owner,
        is_self: owner,
        mic_active: speaking,
        speaking,
        muted_for_me: false,
        volume_pct: 100,
        pan: if owner { 0 } else { -40 },
    };
    let state = PartyAudioState {
        revision: 3,
        active: true,
        reason: None,
        caller_slot_id: 1,
        caller_is_owner: true,
        host_output: HostOutputState {
            mode: HostOutputMode::RemoteOnly,
            configurable: true,
            endpoint_name: Some("Speakers (Realtek)".into()),
            reason: None,
            message: None,
        },
        own_mix: OwnMix {
            game_volume_pct: 85,
            voice_volume_pct: 120,
            ducking: DuckingLevel::Subtle,
            muted: false,
        },
        slots: vec![
            slot(1, "Living Room PC", true, false),
            slot(2, "Mika’s laptop", false, true),
        ],
    };
    for (name, look, video) in CASES {
        let mut center = center::State::default();
        let title = tr("Party audio");
        shoot(
            &format!("party-audio-{name}"),
            vec2(1280.0, 1000.0),
            look,
            video,
            |ctx| {
                page(ctx, title, &mut center, |ui| {
                    crate::ui::party_audio::show(ui, Some(&state), false, None, false);
                });
            },
        );
    }
}

#[test]
#[ignore = "writes PNGs; set NIGHTJAR_SHOTS"]
fn editor_overlay_screenshots() {
    use crate::ui::{numpad, onscreen_pad as pad};
    use nightjar_policy::onscreen_pad::{ControlId, PadBounds, PadLayout};
    for (name, look, video) in CASES {
        let mut layout = PadLayout::default_landscape();
        let mut editor = pad::EditorState {
            active: true,
            selected: Some(ControlId::LeftStick),
            ..Default::default()
        };
        shoot(
            &format!("pad-editor-{name}"),
            vec2(951.0, 669.0),
            look,
            video,
            |ctx| {
                let bounds = PadBounds {
                    below_mm: 0.,
                    x: 0.0,
                    y: 0.0,
                    w: 951.0,
                    h: 669.0,
                };
                pad::draw_editor(
                    ctx,
                    bounds,
                    &mut layout,
                    1.0,
                    65,
                    pad::FaceGlyphStyle::Xbox,
                    false,
                    &mut editor,
                );
            },
        );
        for (place, size) in [("tv", vec2(960.0, 540.0)), ("deck", vec2(1280.0, 800.0))] {
            let mut open = true;
            shoot(
                &format!("numpad-{place}-{name}"),
                size,
                look,
                video,
                |ctx| {
                    if std::mem::take(&mut open) {
                        let owner = Id::unique("numpad-shot");
                        numpad::open(ctx, owner, 120.0, 10.0, 500.0, 1.0, true);
                    }
                    numpad::show(ctx);
                },
            );
        }
        let mut center = center::State::default();
        let mut saved = crate::shortcuts::Shortcuts::default();
        let mut draft = crate::stream_menu::Draft {
            name: "Snip".into(),
            keys: vec!["WIN".into(), "SHIFT".into(), "S".into()],
            ..Default::default()
        };
        shoot(
            &format!("shortcut-editor-{name}"),
            vec2(1280.0, 800.0),
            look,
            video,
            |ctx| {
                page(ctx, tr("New shortcut"), &mut center, |ui| {
                    crate::stream_menu::editor(ui, &mut draft, &mut saved, false);
                });
            },
        );
    }
}
