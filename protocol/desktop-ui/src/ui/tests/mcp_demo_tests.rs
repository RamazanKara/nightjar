//! Renders Nightjar Desktop's real `stream_hud::agent_banner()` driven by `AgentGuard`
//! over captured Rubylight Console library frames for the README MCP takeover demo.

use std::path::{Path, PathBuf};

use egui::{ColorImage, Context, Pos2, Rect, TextureHandle, TextureOptions, Vec2};
use rubylight_native_api::mcp_ipc::{AgentGuard, AgentGuardConfig, AgentState};
use serde_json::Value;

use crate::config::Theme;
use crate::shot::Canvas;
use crate::strings::Lang;
use crate::ui::stream_hud;

struct Timeline {
    width: usize,
    height: usize,
    frames: Vec<TimelineFrame>,
}

struct TimelineFrame {
    file: String,
    phase: String,
    duration_ms: u64,
}

fn parse_timeline(raw: &str) -> Timeline {
    let v: Value = serde_json::from_str(raw).expect("parse mcp timeline.json");
    let width = v["width"].as_u64().expect("timeline width") as usize;
    let height = v["height"].as_u64().expect("timeline height") as usize;
    let frames = v["frames"]
        .as_array()
        .expect("timeline frames array")
        .iter()
        .map(|item| TimelineFrame {
            file: item["file"].as_str().expect("frame file").to_owned(),
            phase: item["phase"].as_str().expect("frame phase").to_owned(),
            duration_ms: item["duration_ms"].as_u64().expect("frame duration_ms"),
        })
        .collect();
    Timeline {
        width,
        height,
        frames,
    }
}

fn load_color_image(path: &Path) -> ColorImage {
    let rgba = image::open(path)
        .unwrap_or_else(|e| panic!("failed to open {}: {e}", path.display()))
        .to_rgba8();
    let size = [rgba.width() as usize, rgba.height() as usize];
    ColorImage::from_rgba_unmultiplied(size, rgba.as_raw())
}

fn render_hud_frame(
    ctx: &Context,
    texture: &TextureHandle,
    size: Vec2,
    hud: &rubylight_native_api::mcp_ipc::AgentHudSnapshot,
    feed_open: &mut bool,
    time: f64,
    scale: f32,
) -> (egui::TexturesDelta, Vec<egui::epaint::ClippedPrimitive>) {
    let mut input = egui::RawInput {
        screen_rect: Some(Rect::from_min_size(Pos2::ZERO, size)),
        time: Some(time),
        focused: true,
        ..Default::default()
    };
    input
        .viewports
        .entry(egui::ViewportId::ROOT)
        .or_default()
        .native_pixels_per_point = Some(scale);
    let mut delta = egui::TexturesDelta::default();
    let mut shapes = Vec::new();
    // Settle layout over two passes when switching banner state or feed visibility.
    for _ in 0..2 {
        let output = ctx.run_ui(input.clone(), |ui| {
            crate::ui::demo::paint_still(ctx, ui.painter(), texture);
            let _ = stream_hud::supervised_banner(
                ctx,
                hud,
                feed_open,
                12.0,
                None,
                Some(&stream_hud::StreamConsent {
                    request: 1,
                    reason: "Fill in the test form.".into(),
                    minutes_left: 46,
                }),
            );
        });
        delta.append(output.textures_delta);
        shapes = output.shapes;
    }
    let primitives = ctx.tessellate(shapes, scale);
    (delta, primitives)
}

fn render_synthetic_mcp_screenshots(out_root: Option<&Path>) {
    // A whole window, and one so narrow that the badge's buttons stand below its words.
    let (whole, narrow) = (Vec2::new(1280.0, 720.0), Vec2::new(412.0, 398.0));
    for (window, size, scale, theme_name, theme) in [
        ("desktop", whole, 1.5, "dark", Theme::Dark),
        ("desktop", whole, 1.5, "light", Theme::Light),
        ("narrow", narrow, 2.0, "dark", Theme::Dark),
    ] {
        let look = crate::theme::Look::of(theme, false, false);
        crate::theme::own_look(look);
        let language = if std::env::var_os("NIGHTJAR_SHOTS_DE").is_some() {
            Lang::De
        } else {
            Lang::En
        };
        crate::strings::set(language);

        let ctx = Context::default();
        crate::theme::set_theme_look(&ctx, look, true);
        crate::theme::fonts_for(&ctx, language);

        let mut guard = AgentGuard::new(AgentGuardConfig {
            enabled: true,
            require_session_approval: true,
            panic_hotkey: "Ctrl+Alt+Esc".to_owned(),
            human_takeover_cooldown_ms: 5_000,
            max_actions_per_sec: 10,
            stuck_key_timeout_ms: 5_000,
            prefer_spectator_virtual_display: true,
        });
        assert_eq!(
            guard.request_control(1_000, Some("Set the graphics to High")),
            Ok(AgentState::AwaitingApproval)
        );
        assert_eq!(guard.approve_session(1_500), Ok(AgentState::Active));
        guard
            .authorize_action(2_000, "session_status", "1280x720 @ 1.0x spectator")
            .expect("session_status allowed");
        guard
            .authorize_action(2_600, "screen_capture", "1280x720 webp (diff 100%)")
            .expect("screen_capture allowed");
        guard
            .authorize_action(3_000, "mouse_action", "click Options (412, 388)")
            .expect("mouse_action allowed");
        guard
            .authorize_action(3_400, "keyboard_type", "\"High\"")
            .expect("keyboard_type allowed");
        guard
            .authorize_action(3_800, "wait_for_visual_change", "diff 34.2% in 180 ms")
            .expect("wait_for_visual_change allowed");

        let texture = crate::ui::demo::video_still(&ctx);
        let mut canvas = Canvas::new((size.x * scale) as usize, (size.y * scale) as usize);

        let mut feed_open = true;
        let active_hud = guard.hud_snapshot(4_000);
        assert_eq!(active_hud.recent_actions.len(), 5);
        let (mut delta, primitives) = render_hud_frame(
            &ctx,
            &texture,
            size,
            &active_hud,
            &mut feed_open,
            4.0,
            scale,
        );
        canvas.update_textures(&delta);
        delta.clear();
        canvas.paint(&primitives, scale);
        if let Some(dir) = out_root {
            canvas.save(&dir.join(format!("{window}-mcp-active-{theme_name}.png")));
        }

        let _ = guard.note_human_input(4_500);
        assert_eq!(guard.state(4_500), AgentState::HumanPaused);
        // The last click racing with a human takeover must fail and be named.
        assert!(
            guard
                .authorize_action(4_500, "mouse_action", "Click")
                .is_err()
        );
        let paused_hud = guard.hud_snapshot(4_500);
        assert!(paused_hud.paused);
        assert!(paused_hud.cooldown_remaining_ms > 0);
        let (mut delta, primitives) = render_hud_frame(
            &ctx,
            &texture,
            size,
            &paused_hud,
            &mut feed_open,
            4.5,
            scale,
        );
        canvas.update_textures(&delta);
        delta.clear();
        canvas.paint(&primitives, scale);
        if let Some(dir) = out_root {
            canvas.save(&dir.join(format!("{window}-mcp-paused-{theme_name}.png")));
        }
    }
}

#[test]
#[ignore = "renders README MCP takeover stills and sequence frames (uses NIGHTJAR_MCP_FRAMES or synthetic backdrop)"]
fn mcp_takeover_screenshots() {
    let Some(frames_root) = std::env::var_os("NIGHTJAR_MCP_FRAMES").map(PathBuf::from) else {
        let out_dir = std::env::var_os("NIGHTJAR_SHOTS").map(PathBuf::from);
        if let Some(dir) = &out_dir {
            std::fs::create_dir_all(dir).expect("create NIGHTJAR_SHOTS");
        }
        render_synthetic_mcp_screenshots(out_dir.as_deref());
        return;
    };
    let out_root = std::env::var_os("NIGHTJAR_MCP_OUT")
        .map(PathBuf::from)
        .unwrap_or_else(|| frames_root.join("../desktop-mcp"));
    std::fs::create_dir_all(&out_root).expect("create NIGHTJAR_MCP_OUT");

    for (theme_name, theme) in [("dark", Theme::Dark), ("light", Theme::Light)] {
        let theme_dir = frames_root.join(theme_name);
        let timeline_raw = std::fs::read_to_string(theme_dir.join("timeline.json"))
            .unwrap_or_else(|e| panic!("missing timeline.json in {}: {e}", theme_dir.display()));
        let timeline = parse_timeline(&timeline_raw);
        assert!(
            !timeline.frames.is_empty(),
            "mcp timeline ({theme_name}) must contain frames"
        );

        let look = crate::theme::Look::of(theme, false, false);
        crate::theme::own_look(look);
        crate::strings::set(Lang::En);

        let ctx = Context::default();
        crate::theme::set_theme_look(&ctx, look, true);
        crate::theme::fonts_for(&ctx, Lang::En);
        let size = Vec2::new(timeline.width as f32, timeline.height as f32);

        let seq_dir = out_root.join("mcp-seq").join(theme_name);
        std::fs::create_dir_all(&seq_dir).expect("create mcp-seq directory");

        // Drive the real AgentGuard state machine (disabled by default; enabled here for demo).
        let mut guard = AgentGuard::new(AgentGuardConfig {
            enabled: true,
            require_session_approval: true,
            panic_hotkey: "Ctrl+Alt+Esc".to_owned(),
            human_takeover_cooldown_ms: 5_000,
            max_actions_per_sec: 10,
            stuck_key_timeout_ms: 5_000,
            prefer_spectator_virtual_display: true,
        });
        assert_eq!(
            guard.request_control(1_000, Some("Find Redline")),
            Ok(AgentState::AwaitingApproval)
        );
        assert_eq!(guard.approve_session(1_500), Ok(AgentState::Active));
        guard
            .authorize_action(2_000, "session_status", "1280x720 @ 1.0x spectator")
            .expect("session_status allowed");
        guard
            .authorize_action(2_600, "screen_capture", "1280x720 webp (diff 100%)")
            .expect("screen_capture allowed");

        let mut logged_click = false;
        let mut logged_type = false;
        let mut logged_wait = false;
        let mut preempted = false;
        let mut saved_active = false;
        let mut saved_paused = false;

        let mut clock_ms: u64 = 3_000;
        let mut feed_open = false;
        let mut concat_lines = Vec::new();
        let mut canvas = Canvas::new(timeline.width, timeline.height);
        let mut tex_handle: Option<TextureHandle> = None;

        for (idx, frame) in timeline.frames.iter().enumerate() {
            if frame.phase == "agent_click_search" && !logged_click {
                guard
                    .authorize_action(clock_ms, "mouse_action", "click search (842, 42)")
                    .expect("mouse_action allowed");
                logged_click = true;
            } else if frame.phase == "agent_type_r" && !logged_type {
                guard
                    .authorize_action(clock_ms, "keyboard_type", "\"Redline\"")
                    .expect("keyboard_type allowed");
                logged_type = true;
            } else if frame.phase == "agent_filtered" && !logged_wait {
                guard
                    .authorize_action(clock_ms, "wait_for_visual_change", "diff 34.2% in 180 ms")
                    .expect("wait_for_visual_change allowed");
                logged_wait = true;
            } else if frame.phase == "agent_actions_open" {
                feed_open = true;
            } else if frame.phase == "human_takeover_start" && !preempted {
                let _ = guard.note_human_input(clock_ms);
                assert_eq!(guard.state(clock_ms), AgentState::HumanPaused);
                preempted = true;
            }

            let hud = guard.hud_snapshot(clock_ms);
            if frame.phase == "agent_actions_open" {
                assert_eq!(
                    hud.recent_actions.len(),
                    5,
                    "expected 5 genuine audit entries in active HUD snapshot"
                );
            }
            if frame.phase == "human_takeover_start" {
                assert!(hud.paused);
                assert!(hud.cooldown_remaining_ms > 0);
            }

            let img = load_color_image(&theme_dir.join(&frame.file));
            match &mut tex_handle {
                Some(handle) => handle.set(img, TextureOptions::LINEAR),
                None => {
                    tex_handle = Some(ctx.load_texture("mcp-bg", img, TextureOptions::LINEAR));
                }
            }
            let handle = tex_handle.as_ref().expect("background texture loaded");
            let (mut delta, primitives) = render_hud_frame(
                &ctx,
                handle,
                size,
                &hud,
                &mut feed_open,
                clock_ms as f64 / 1000.0,
                1.0,
            );
            // Persistent canvas retains the egui font atlas; the opaque full-screen frame image
            // repaints every pixel before stream_hud::agent_banner draws over it.
            canvas.update_textures(&delta);
            delta.clear();
            canvas.paint(&primitives, 1.0);

            let out_name = format!("frame-{idx:04}.png");
            canvas.save(&seq_dir.join(&out_name));
            concat_lines.push(format!("file '{out_name}'"));
            concat_lines.push(format!(
                "duration {:.4}",
                (frame.duration_ms as f64 / 1000.0).max(0.01)
            ));

            if frame.phase == "agent_actions_open" && !saved_active {
                canvas.save(&out_root.join(format!("desktop-mcp-active-{theme_name}.png")));
                saved_active = true;
            } else if frame.phase == "human_takeover_start" && !saved_paused {
                canvas.save(&out_root.join(format!("desktop-mcp-paused-{theme_name}.png")));
                saved_paused = true;
            }

            clock_ms += frame.duration_ms;
        }

        if let Some(last) = timeline.frames.last() {
            let last_name = format!("frame-{:04}.png", timeline.frames.len() - 1);
            concat_lines.push(format!("file '{last_name}'"));
            let _ = last;
        }
        std::fs::write(
            seq_dir.join("frames.txt"),
            format!("{}\n", concat_lines.join("\n")),
        )
        .expect("write frames.txt");
        assert!(saved_active, "missing active still for {theme_name}");
        assert!(saved_paused, "missing paused still for {theme_name}");
    }
}
