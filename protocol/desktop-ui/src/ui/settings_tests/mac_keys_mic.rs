//! Tests and headless screenshots for the macOS Command key and microphone input channel rows.

use super::*;
use crate::config::{Language, MacCommandKey, Theme};
use crate::platform_hooks::AudioInputChannel;
use crate::ui::settings::{draw_mac_rows_preview, mic_input_channel_label};

fn sample_channels() -> Vec<AudioInputChannel> {
    vec![
        AudioInputChannel {
            index: 1,
            name: "Mic 1".to_owned(),
            label: 1,
            loopback: false,
        },
        AudioInputChannel {
            index: 2,
            name: "Mic 2".to_owned(),
            label: 2,
            loopback: false,
        },
        AudioInputChannel {
            index: 3,
            name: "Loopback L".to_owned(),
            label: 0,
            loopback: true,
        },
        AudioInputChannel {
            index: 4,
            name: "Game Audio".to_owned(),
            label: 0,
            loopback: true,
        },
        AudioInputChannel {
            index: 5,
            name: String::new(),
            label: 0,
            loopback: false,
        },
    ]
}

#[test]
fn mic_input_channel_labels_cover_named_loopback_and_nameless_inputs() {
    crate::strings::set(crate::strings::Lang::En);
    let channels = sample_channels();
    assert_eq!(mic_input_channel_label(&channels[0]), "1: Mic 1");
    assert_eq!(mic_input_channel_label(&channels[1]), "2: Mic 2");
    assert_eq!(mic_input_channel_label(&channels[2]), "3: Loopback L");
    assert_eq!(
        mic_input_channel_label(&channels[3]),
        "4: Game Audio (loopback)"
    );
    assert_eq!(mic_input_channel_label(&channels[4]), "Input 5");

    let left_nameless = AudioInputChannel {
        index: 1,
        name: String::new(),
        label: 1,
        loopback: false,
    };
    assert_eq!(mic_input_channel_label(&left_nameless), "Input 1 (left)");

    let left_nameless_lb = AudioInputChannel {
        index: 1,
        name: String::new(),
        label: 1,
        loopback: true,
    };
    assert_eq!(
        mic_input_channel_label(&left_nameless_lb),
        "Input 1 (left) (loopback)"
    );

    crate::strings::set(crate::strings::Lang::De);
    assert_eq!(mic_input_channel_label(&channels[2]), "3: Loopback L");
    assert_eq!(
        mic_input_channel_label(&channels[3]),
        "4: Game Audio (Loopback)"
    );
    assert_eq!(mic_input_channel_label(&channels[4]), "Eingang 5");
    assert_eq!(mic_input_channel_label(&left_nameless), "Eingang 1 (links)");
    crate::strings::set(crate::strings::Lang::En);
}

#[test]
fn mac_keys_mic_rows_draw_on_preview_canvas() {
    let dir = std::env::var_os("NIGHTJAR_SHOTS").map(std::path::PathBuf::from);
    if let Some(ref d) = dir {
        std::fs::create_dir_all(d).unwrap();
    }
    for (name, language, lang, cmd, ch, open_combo) in [
        (
            "en-default",
            Language::English,
            crate::strings::Lang::En,
            MacCommandKey::Default,
            0,
            false,
        ),
        (
            "en-selected",
            Language::English,
            crate::strings::Lang::En,
            MacCommandKey::Ctrl,
            2,
            false,
        ),
        (
            "en-open",
            Language::English,
            crate::strings::Lang::En,
            MacCommandKey::Default,
            0,
            true,
        ),
        (
            "de-default",
            Language::German,
            crate::strings::Lang::De,
            MacCommandKey::Default,
            0,
            false,
        ),
        (
            "de-selected",
            Language::German,
            crate::strings::Lang::De,
            MacCommandKey::Ctrl,
            2,
            false,
        ),
        (
            "de-open",
            Language::German,
            crate::strings::Lang::De,
            MacCommandKey::Default,
            0,
            true,
        ),
    ] {
        let out_path = dir.as_ref().map(|d| d.join(format!("mac-rows-{name}.png")));
        render_rows(language, lang, cmd, ch, open_combo, out_path.as_deref());
    }
}

fn render_rows(
    language: Language,
    lang: crate::strings::Lang,
    command_key: MacCommandKey,
    mic_channel: u32,
    open_combo: bool,
    path: Option<&std::path::Path>,
) {
    let look = crate::theme::Look::of(Theme::Dark, false, false);
    crate::theme::own_look(look);
    crate::strings::set(lang);
    let ctx = egui::Context::default();
    crate::theme::apply(&ctx);
    crate::theme::fonts_for(&ctx, lang);
    let size = if open_combo {
        vec2(920.0, 640.0)
    } else {
        vec2(920.0, 440.0)
    };
    let channels = sample_channels();
    let defaults: &'static Settings = Box::leak(Box::new(Settings::default()));
    let mut settings = Settings {
        language,
        theme: Theme::Dark,
        microphone: true,
        macos_command_key: command_key,
        mic_input_device: "USB Audio Interface".to_owned(),
        mic_input_channel: mic_channel,
        ..Settings::default()
    };
    let mut canvas = path.map(|_| crate::shot::Canvas::new(size.x as usize, size.y as usize));
    let mut open_previews = Vec::new();
    let mut combo_pos = None;
    for pass in 0..6 {
        let mut events = Vec::new();
        if open_combo
            && pass == 2
            && let Some(pos) = combo_pos
        {
            events.push(egui::Event::PointerMoved(pos));
            events.push(egui::Event::PointerButton {
                pos,
                button: egui::PointerButton::Primary,
                pressed: true,
                modifiers: egui::Modifiers::NONE,
            });
            events.push(egui::Event::PointerButton {
                pos,
                button: egui::PointerButton::Primary,
                pressed: false,
                modifiers: egui::Modifiers::NONE,
            });
        }
        let input = egui::RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, size)),
            time: Some(f64::from(pass) * 0.05),
            events,
            ..Default::default()
        };
        let mut out = ctx.run_ui(input, |ui| {
            egui::CentralPanel::default()
                .frame(
                    egui::Frame::new()
                        .fill(*crate::theme::SURFACE_LOWEST)
                        .inner_margin(egui::Margin::same(32)),
                )
                .show(ui, |ui| {
                    let header = match lang {
                        crate::strings::Lang::De => "Mac · Tastatur & Mikrofon",
                        _ => "Mac · Keyboard & microphone",
                    };
                    ui.label(
                        egui::RichText::new(header)
                            .size(crate::ui::design_tokens::TYPE_TITLE_SIZE)
                            .strong()
                            .color(*crate::theme::ON_SURFACE),
                    );
                    ui.add_space(16.0);

                    egui::Frame::new()
                        .fill(*crate::theme::SURFACE)
                        .corner_radius(egui::CornerRadius::same(crate::theme::radius::PANEL))
                        .inner_margin(egui::Margin::symmetric(20, 14))
                        .show(ui, |ui| {
                            ui.set_width(ui.available_width());
                            let before = ui.cursor().top();
                            draw_mac_rows_preview(
                                ui,
                                &mut settings,
                                &channels,
                                defaults,
                                &mut open_previews,
                            );
                            let after = ui.cursor().top();
                            if open_combo && pass == 1 {
                                combo_pos = Some(Pos2::new(
                                    size.x - 140.0,
                                    before + (after - before) * 0.72,
                                ));
                            }
                        });
                });
        });
        if let Some(c) = canvas.as_mut() {
            c.update_textures(&out.textures_delta);
            if pass == 5 {
                let primitives = ctx.tessellate(out.shapes, out.pixels_per_point);
                c.paint(&primitives, out.pixels_per_point);
            }
        }
        out.textures_delta.clear();
    }
    if let (Some(c), Some(p)) = (canvas, path) {
        c.save(p);
    }
    crate::strings::set(crate::strings::Lang::En);
}
