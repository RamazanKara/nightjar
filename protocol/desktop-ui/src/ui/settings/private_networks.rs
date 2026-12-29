//! Device-wide membership management alongside Play over the internet.

use super::*;
use crate::platform_hooks::{PRIVATE_NETWORKS, PrivateNetworks, login_generation};
use serde_json::Value;
use std::sync::{Arc, OnceLock};

const TAILSCALE: &str = "Tailscale";
const ZEROTIER: &str = "ZeroTier";
// Mirrors the membership limit in traverse::overlay.
const PROFILE_LIMIT: usize = 8;

fn route_label(zerotier: bool) -> &'static str {
    if zerotier {
        tr("Accept advertised subnet routes")
    } else {
        tr("Accept subnet routes")
    }
}

struct Edit {
    adding: bool,
    result: OnceLock<Result<(), String>>,
}

#[derive(Clone)]
struct SignIn {
    profile: String,
    tv: bool,
    result: Arc<OnceLock<Result<String, String>>>,
}

#[derive(Clone)]
struct LoginCode {
    profile: String,
    link: String,
    image: egui::TextureHandle,
    pass: u64,
    generation: usize,
}

impl LoginCode {
    fn new(ctx: &egui::Context, profile: &str, link: &str) -> Option<Self> {
        use qrcodegen::{QrCode, QrCodeEcc};
        if !link.starts_with("https://") {
            return None;
        }
        let qr = QrCode::encode_binary(link.as_bytes(), QrCodeEcc::Low).ok()?;
        // One texel per module, with a four-module quiet zone on every side.
        let side = qr.size() as usize + 8;
        let mut pixels = egui::ColorImage::filled([side, side], egui::Color32::WHITE);
        for y in 0..qr.size() {
            for x in 0..qr.size() {
                if qr.get_module(x, y) {
                    pixels[(x as usize + 4, y as usize + 4)] = egui::Color32::BLACK;
                }
            }
        }
        Some(Self {
            profile: profile.to_owned(),
            link: link.to_owned(),
            image: ctx.load_texture("sign in", pixels, egui::TextureOptions::NEAREST),
            pass: ctx.cumulative_pass_nr(),
            generation: login_generation(),
        })
    }

    fn show(&mut self, ui: &mut Ui) -> egui::Response {
        self.pass = ui.ctx().cumulative_pass_nr();
        ui.label(tr("Scan this code with your phone to sign in."));
        let module = self.image.size_vec2().x / ui.pixels_per_point();
        let side = (ui.available_width().min(300.0) / module).floor().max(1.0) * module;
        ui.image((self.image.id(), egui::Vec2::splat(side)))
    }
}

#[derive(Clone, Default)]
struct Form {
    open: bool,
    zerotier: bool,
    advanced: bool,
    network: String,
    routes: bool,
    confirm: Option<String>,
    error: Option<String>,
    pending: Option<Arc<Edit>>,
    sign_in: Option<SignIn>,
    code: Option<LoginCode>,
    saved: bool,
    profiles: Arc<Vec<Value>>,
    refresh_at: f64,
}

pub(super) fn show(ui: &mut Ui, settings: &mut Settings, rows: &mut Rows<'_>) {
    let Some(hooks) = PRIVATE_NETWORKS.get() else {
        return;
    };
    let id = ui.make_persistent_id("private-networks");
    let mut form = ui.data(|d| d.get_temp::<Form>(id)).unwrap_or_else(|| Form {
        zerotier: !hooks.tailscale,
        saved: !hooks.tailscale && !hooks.zerotier && (hooks.status)() != "[]",
        ..Form::default()
    });
    if hooks.tailscale || hooks.zerotier || form.saved || form.open {
        rows.action("private_networks");
        let row = setting_row(
            ui,
            settings,
            rows,
            &[],
            en("Private networks"),
            en(
                "Turn on Play over the internet on both devices and join the same network. In Nightjar, add the PC by its Tailscale name or IP address.",
            ),
            |ui, _| {
                let button = quiet_button(
                    ui,
                    if form.open {
                        en("Close")
                    } else {
                        en("Configure")
                    },
                );
                if button.clicked() {
                    form.open = !form.open;
                    form.advanced = form.routes || (!form.zerotier && !form.network.is_empty());
                    form.confirm = None;
                    form.profiles = Arc::default();
                    form.refresh_at = 0.0;
                }
                button
            },
        );
        if row.is_some() && form.open {
            panel(ui, hooks, &mut form, rows.tv, &mut settings.internet_play);
        } else {
            form.code = None;
        }
    }
    ui.data_mut(|d| d.insert_temp(id, form));
}

fn panel(ui: &mut Ui, hooks: &PrivateNetworks, form: &mut Form, tv: bool, internet: &mut bool) {
    // On webOS an idle launcher needs a deadline even while an edit is pending.
    ui.ctx()
        .request_repaint_after(std::time::Duration::from_secs(1));
    let mut removed = false;
    if let Some(edit) = &form.pending {
        let Some(result) = edit.result.get() else {
            group_row(ui, |ui| {
                ui.label(tr("Applying…"));
            });
            return;
        };
        removed = !edit.adding && result.is_ok();
        form.error = result.as_ref().err().cloned();
        if result.is_ok() && edit.adding {
            form.advanced = false;
            form.network.clear();
            form.routes = false;
        }
        form.pending = None;
        form.refresh_at = 0.0;
    }
    if let Some(pending) = &form.sign_in {
        if let Some(result) = pending.result.get() {
            let profile = pending.profile.clone();
            let tv = pending.tv;
            let result = result.clone();
            let ctx = ui.ctx().clone();
            form.sign_in = None;
            form.refresh_at = 0.0;
            match result {
                Ok(url) if tv => {
                    form.code = LoginCode::new(&ctx, &profile, &url);
                    form.error = form
                        .code
                        .is_none()
                        .then(|| tr("Could not open the link").to_owned());
                }
                Ok(url) => {
                    form.error = (hooks.sign_in)(&url)
                        .is_err()
                        .then(|| tr("Could not open the link").to_owned());
                }
                Err(_) => form.error = Some(tr("Could not open the link").to_owned()),
            }
        } else {
            ui.ctx()
                .request_repaint_after(std::time::Duration::from_millis(100));
        }
    }
    let now = ui.input(|i| i.time);
    if now >= form.refresh_at {
        form.profiles = Arc::new(serde_json::from_str(&(hooks.status)()).unwrap_or_default());
        form.saved = !form.profiles.is_empty();
        form.refresh_at = now + 1.0;
        if !form.saved && !hooks.tailscale && !hooks.zerotier && form.error.is_none() {
            form.open = false;
            return;
        }
    }
    // A code authorizes this TV. Require another click after leaving the page,
    // after authorization, or when the provider replaces a pending link.
    if let Some(code) = &form.code
        && (code.generation != login_generation()
            || ui.ctx().cumulative_pass_nr() > code.pass + 1
            || !form.profiles.iter().any(|p| {
                p["id"] == code.profile && p["state"] == "login" && p["detail"] == code.link
            }))
    {
        form.code = None;
    }
    group_row(ui, |ui| {
        if hooks.tailscale || hooks.zerotier {
            ui.checkbox(internet, tr("Play over the internet"));
            let advanced = form.add(ui, hooks, *internet, tv);
            // The focused Remove button disappeared. Avoid landing on another
            // destructive action or stealing focus if the user moved on.
            if tv && removed && ui.memory(|m| m.focused().is_none()) {
                advanced.request_focus();
            }
        }
        if let Some(error) = &form.error {
            ui.colored_label(*WARN, tr(error));
        }
        for profile in form.profiles.clone().iter() {
            form.profile(ui, hooks, profile, tv);
        }
    });
}

impl Form {
    // Removing a membership waits for its SDK worker to flush its identity. A new
    // membership can wait for that same lock, so keep both edits off the UI thread.
    fn edit(
        &mut self,
        ctx: &egui::Context,
        adding: bool,
        action: impl FnOnce() -> Result<(), String> + Send + 'static,
    ) {
        let edit = Arc::new(Edit {
            adding,
            result: OnceLock::new(),
        });
        let worker = edit.clone();
        let ctx = ctx.clone();
        match std::thread::Builder::new()
            .name("network membership".into())
            .spawn(move || {
                let _ = worker.result.set(action());
                ctx.request_repaint();
            }) {
            Ok(_) => self.pending = Some(edit),
            Err(error) => self.error = Some(error.to_string()),
        }
    }

    fn request_login(&mut self, ctx: &egui::Context, hooks: &PrivateNetworks, id: &str, tv: bool) {
        let login = hooks.login_again;
        let profile = id.to_owned();
        let result = Arc::new(OnceLock::new());
        let written = Arc::clone(&result);
        let ctx = ctx.clone();
        self.error = None;
        match std::thread::Builder::new()
            .name("network sign in".into())
            .spawn(move || {
                let _ = written.set(login(&profile));
                ctx.request_repaint();
            }) {
            Ok(_) => {
                self.sign_in = Some(SignIn {
                    profile: id.to_owned(),
                    tv,
                    result,
                });
            }
            Err(error) => self.error = Some(error.to_string()),
        }
    }

    fn limit(&self) -> Option<&'static str> {
        if self.profiles.len() >= PROFILE_LIMIT {
            Some(tr("Remove a network before adding another"))
        } else if self.zerotier
            && self.valid_id()
            && self.profiles.iter().any(|p| {
                p["provider"] == "zerotier"
                    && p["network"]
                        .as_str()
                        .is_some_and(|id| id.eq_ignore_ascii_case(&self.network))
            })
        {
            Some(tr("Network already added"))
        } else {
            None
        }
    }

    fn valid_id(&self) -> bool {
        self.network.len() == 16
            && self.network.bytes().all(|c| c.is_ascii_hexdigit())
            && self.network != "0000000000000000"
            && !self.network[..2].eq_ignore_ascii_case("ff")
    }

    fn add(
        &mut self,
        ui: &mut Ui,
        hooks: &PrivateNetworks,
        internet: bool,
        tv: bool,
    ) -> egui::Response {
        let before = self.zerotier;
        ui.horizontal_wrapped(|ui| {
            if hooks.tailscale {
                ui.radio_value(&mut self.zerotier, false, TAILSCALE);
            }
            if hooks.zerotier {
                ui.radio_value(&mut self.zerotier, true, ZEROTIER);
            }
        });
        if before != self.zerotier {
            self.network.clear();
            self.routes = false;
            self.advanced = false;
            self.error = None;
        }
        let limit = self.limit();
        if self.zerotier {
            let label = ui.label(tr("Network ID (16 hex digits)"));
            let input = ui
                .add(egui::TextEdit::singleline(&mut self.network).id_salt("zerotier-id"))
                .labelled_by(label.id);
            if !before && !tv && limit.is_none() {
                input.request_focus();
            }
            if input.changed() {
                self.network.retain(|c| !c.is_whitespace() && c != '-');
            }
        }
        let icon = if self.advanced { Icon::Up } else { Icon::Down };
        let advanced = button(ui, Some(icon), tr("Advanced"), Tone::Quiet, Size::CONTROL);
        if advanced.clicked() {
            self.advanced = !self.advanced;
        }
        if self.advanced {
            if !self.zerotier {
                let label = ui.label(tr("Control server (HTTPS, optional)"));
                ui.add(egui::TextEdit::singleline(&mut self.network).id_salt("tailscale-server"))
                    .labelled_by(label.id);
            }
            ui.checkbox(&mut self.routes, route_label(self.zerotier));
        }
        let valid = !self.zerotier || self.valid_id();
        if let Some(reason) = limit {
            ui.label(reason);
        } else if !valid && !self.network.is_empty() {
            ui.colored_label(*WARN, tr("Enter a managed 16-digit ZeroTier network ID"));
        }
        let enabled = internet && limit.is_none() && valid;
        if ui
            .add_enabled_ui(enabled, |ui| quiet_button(ui, en("Add")))
            .inner
            .clicked()
        {
            let provider = if self.zerotier {
                "zerotier"
            } else {
                "tailscale"
            };
            let configure = hooks.configure;
            let network = self.network.trim().to_owned();
            let routes = self.routes;
            self.edit(ui.ctx(), true, move || {
                configure(provider, &network, routes)
            });
        }
        advanced
    }

    fn profile(&mut self, ui: &mut Ui, hooks: &PrivateNetworks, profile: &Value, tv: bool) {
        let Some(id) = profile["id"].as_str() else {
            return;
        };
        let provider = if profile["provider"] == "tailscale" {
            TAILSCALE
        } else {
            ZEROTIER
        };
        let network = profile["network"].as_str().unwrap_or_default();
        let name = format!("{provider} {network}");
        let detail = profile["detail"].as_str().unwrap_or_default();
        ui.push_id(id, |ui| {
            ui.separator();
            ui.strong(name.trim());
            let mut accept = profile["acceptRoutes"] == true;
            if provider == ZEROTIER
                && let Some(&set_routes) = crate::platform_hooks::PRIVATE_NETWORK_ROUTES.get()
            {
                if ui.checkbox(&mut accept, route_label(true)).changed() {
                    let id = id.to_owned();
                    self.edit(ui.ctx(), false, move || set_routes(&id, accept));
                }
            } else if accept {
                ui.label(route_label(provider == ZEROTIER));
            }
            match profile["state"].as_str().unwrap_or_default() {
                "login" if tv => {
                    let again = profile["again"] == true;
                    let shown = self.code.as_ref().is_some_and(|code| code.profile == id);
                    let waiting = self.sign_in.as_ref().is_some_and(|s| s.profile == id);
                    let label = if shown {
                        en("Close")
                    } else if again {
                        en("Sign in again")
                    } else {
                        en("Sign in")
                    };
                    let button = quiet_button(ui, label);
                    if button.clicked() && !waiting {
                        if shown {
                            self.code = None;
                        } else {
                            self.request_login(ui.ctx(), hooks, id, true);
                        }
                    }
                    if let Some(code) = self.code.as_mut().filter(|code| code.profile == id) {
                        let image = code.show(ui);
                        if button.clicked() {
                            image.scroll_to_me(None);
                        }
                    }
                }
                "login" => {
                    let again = profile["again"] == true;
                    let waiting = self.sign_in.as_ref().is_some_and(|s| s.profile == id);
                    let label = if again {
                        en("Sign in again")
                    } else {
                        en("Sign in")
                    };
                    if quiet_button(ui, label).clicked() && !waiting {
                        self.request_login(ui.ctx(), hooks, id, false);
                    }
                }
                "approve" => {
                    ui.label(tr("Approve this device in the network console."));
                    ui.label(detail);
                }
                "online" => {
                    ui.label(format!("{} · {detail}", tr("Online")));
                }
                "error" => {
                    ui.colored_label(*WARN, trf("Failed: {}", &[&tr(detail)]));
                }
                _ => {
                    ui.label(tr("Connecting"));
                }
            }
            ui.horizontal_wrapped(|ui| {
                let confirming = self.confirm.as_deref() == Some(id);
                if confirming {
                    ui.label(trf("Remove {}?", &[&name.trim()]));
                }
                // Keep focus on the same safe action when the question appears.
                let action = ui.make_persistent_id("remove-or-cancel");
                if button_with(
                    ui,
                    Some(action),
                    None,
                    if confirming {
                        tr("Cancel")
                    } else {
                        tr("Remove")
                    },
                    None,
                    Tone::Quiet,
                    Size::CONTROL,
                )
                .clicked()
                {
                    self.confirm = (!confirming).then(|| id.to_owned());
                }
                if confirming {
                    let confirm = danger_button(ui, en("Remove"));
                    if confirm.clicked() {
                        confirm.surrender_focus();
                        let remove = hooks.remove;
                        let id = id.to_owned();
                        self.edit(ui.ctx(), false, move || remove(&id));
                        self.confirm = None;
                    }
                }
            });
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn position(frame: &egui::FullOutput, text: &str) -> Option<egui::Pos2> {
        frame.shapes.iter().find_map(|s| match &s.shape {
            egui::Shape::Text(t) if t.galley.text() == text => Some(t.pos + t.galley.size() * 0.5),
            _ => None,
        })
    }

    fn click(pos: egui::Pos2) -> Vec<egui::Event> {
        let button = |pressed| egui::Event::PointerButton {
            pos,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: Default::default(),
        };
        vec![egui::Event::PointerMoved(pos), button(true), button(false)]
    }

    #[test]
    fn provider_controls_and_add_follow_internet_play_and_the_id() {
        let hooks = PrivateNetworks {
            tailscale: true,
            zerotier: true,
            status: || "[]".into(),
            configure: |provider, id, routes| {
                assert_eq!(
                    (provider, id, routes),
                    ("zerotier", "0123456789aBcDeF", true)
                );
                Ok(())
            },
            ..pending_login()
        };
        let ctx = egui::Context::default();
        let mut form = Form::default();
        let mut internet = false;
        let draw = |form: &mut Form, internet: &mut bool, events| {
            let mut frame = ctx.run_ui(
                egui::RawInput {
                    events,
                    ..Default::default()
                },
                |ui| panel(ui, &hooks, form, false, internet),
            );
            frame.textures_delta.clear();
            frame
        };
        let mut frame = draw(&mut form, &mut internet, vec![]);
        let server = tr("Control server (HTTPS, optional)");
        let routes = tr("Accept subnet routes");
        assert!(position(&frame, server).is_none() && position(&frame, routes).is_none());
        assert!(!ctx.egui_wants_keyboard_input());
        macro_rules! press {
            ($text:expr) => {{
                let pos = position(&frame, $text).expect($text);
                draw(&mut form, &mut internet, click(pos));
                frame = draw(&mut form, &mut internet, vec![]);
            }};
        }
        press!(tr("Add"));
        assert!(form.pending.is_none());
        press!(tr("Play over the internet"));
        assert!(internet);
        press!(tr("Advanced"));
        assert!(position(&frame, server).is_some());
        press!(routes);
        assert!(form.routes);
        press!(ZEROTIER);
        assert!(!form.routes && position(&frame, routes).is_none());
        assert!(position(&frame, server).is_none());
        assert!(position(&frame, route_label(true)).is_none());
        assert!(position(&frame, tr("Network ID (16 hex digits)")).is_some());
        assert!(!form.valid_id());
        assert!(ctx.egui_wants_keyboard_input());
        frame = draw(
            &mut form,
            &mut internet,
            vec![egui::Event::Paste(" 0123-4567 89aB-cDeF ".into())],
        );
        assert_eq!(form.network, "0123456789aBcDeF");
        assert!(form.valid_id());
        press!(tr("Advanced"));
        assert!(position(&frame, routes).is_none());
        press!(route_label(true));
        assert!(form.routes);
        let pos = position(&frame, tr("Add")).unwrap();
        draw(&mut form, &mut internet, click(pos));
        let edit = form.pending.as_ref().unwrap();
        let until = std::time::Instant::now() + std::time::Duration::from_secs(2);
        while edit.result.get().is_none() && std::time::Instant::now() < until {
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        assert_eq!(edit.result.get(), Some(&Ok(())));
        for id in [
            "1234",
            "0123456789abcdeg",
            "0123456789abcdef0",
            "0000000000000000",
            "Ff123456789abcde",
        ] {
            form.network = id.into();
            assert!(!form.valid_id(), "{id}");
        }
    }

    #[test]
    fn membership_limits_leave_provider_selection_and_removal_available() {
        let hooks = PrivateNetworks {
            tailscale: true,
            zerotier: true,
            ..pending_login()
        };
        let ctx = egui::Context::default();
        for count in [1, PROFILE_LIMIT] {
            let profiles = (0..count)
                .map(|id| {
                    serde_json::json!({
                        "provider": if id == 0 { "zerotier" } else { "tailscale" },
                        "id": id.to_string(), "state": "online", "network":"0123456789ABCDEF"
                    })
                })
                .collect();
            let mut form = Form {
                profiles: Arc::new(profiles),
                refresh_at: f64::MAX,
                network: "0123456789abcdef".into(),
                zerotier: true,
                ..Default::default()
            };
            if count == 1 {
                form.network = "1123456789abcdef".into();
                assert!(form.limit().is_none());
                form.network = "0123456789abcdef".into();
            }
            let mut draw = |events| {
                let mut frame = ctx.run_ui(
                    egui::RawInput {
                        events,
                        ..Default::default()
                    },
                    |ui| panel(ui, &hooks, &mut form, true, &mut true),
                );
                frame.textures_delta.clear();
                frame
            };
            let frame = draw(vec![]);
            let reason = if count == 1 {
                tr("Network already added")
            } else {
                tr("Remove a network before adding another")
            };
            assert!(position(&frame, reason).is_some());
            assert!(position(&frame, tr("Remove")).is_some());
            draw(click(position(&frame, tr("Add")).unwrap()));
            draw(click(position(&frame, TAILSCALE).unwrap()));
            assert!(form.pending.is_none());
            assert!(!form.zerotier);
            assert_eq!(form.limit().is_some(), count == PROFILE_LIMIT);
        }
    }

    #[test]
    fn tv_dpad_crosses_collapsed_advanced_and_returns_there_after_removal() {
        let hooks = PrivateNetworks {
            tailscale: true,
            status: || "[]".into(),
            remove: |id| {
                assert_eq!(id, "a");
                Ok(())
            },
            ..pending_login()
        };
        let mut form = Form {
            profiles: Arc::new(vec![
                serde_json::json!({"id":"a","provider":"tailscale","state":"online"}),
            ]),
            refresh_at: f64::MAX,
            ..Default::default()
        };
        let ctx = egui::Context::default();
        let draw = |form: &mut Form, key: Option<Key>| {
            let events = key
                .into_iter()
                .flat_map(|key| {
                    [true, false].map(|pressed| egui::Event::Key {
                        key,
                        pressed,
                        repeat: false,
                        physical_key: None,
                        modifiers: Default::default(),
                    })
                })
                .collect();
            let mut frame = ctx.run_ui(
                egui::RawInput {
                    events,
                    ..Default::default()
                },
                |ui| panel(ui, &hooks, form, true, &mut true),
            );
            frame.textures_delta.clear();
            frame
        };
        let focused = |frame: &egui::FullOutput, text: &str| {
            let id = ctx.memory(|m| m.focused()).expect(text);
            let area = ctx.read_response(id).unwrap().rect;
            let at = position(frame, text).expect(text);
            assert!(
                area.contains(at),
                "expected focus on {text} at {at:?}, got {area:?}"
            );
        };
        draw(&mut form, None);
        draw(&mut form, Some(Key::Tab));
        for text in [TAILSCALE, tr("Advanced"), tr("Add"), tr("Remove")] {
            draw(&mut form, Some(Key::ArrowDown));
            focused(&draw(&mut form, None), text);
        }
        draw(&mut form, Some(Key::Enter));
        // The confirmation moves the button. Let egui update the previous
        // pass's hit rectangles before comparing focus with the new label.
        draw(&mut form, None);
        focused(&draw(&mut form, None), tr("Cancel"));
        draw(&mut form, Some(Key::ArrowRight));
        focused(&draw(&mut form, None), tr("Remove"));
        draw(&mut form, Some(Key::Enter));
        let until = std::time::Instant::now() + std::time::Duration::from_secs(2);
        while form.pending.is_some() && std::time::Instant::now() < until {
            draw(&mut form, None);
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        assert!(form.profiles.is_empty());
        focused(&draw(&mut form, None), tr("Advanced"));
        draw(&mut form, Some(Key::ArrowDown));
        focused(&draw(&mut form, None), tr("Add"));
    }

    #[test]
    fn sdk_edits_leave_the_ui_thread() {
        let (send, receive) = std::sync::mpsc::channel();
        let mut form = Form::default();
        form.edit(&egui::Context::default(), false, move || {
            send.send(std::thread::current().id()).unwrap();
            Ok(())
        });
        let worker = receive
            .recv_timeout(std::time::Duration::from_secs(5))
            .unwrap();
        assert_ne!(worker, std::thread::current().id());
    }

    fn pending_login() -> PrivateNetworks {
        PrivateNetworks {
            tailscale: false,
            zerotier: false,
            status: || {
                r#"[{"provider":"tailscale","state":"login","detail":"https://example.invalid/once","id":"a"}]"#.to_owned()
            },
            sign_in: |_| panic!(),
            login_again: |id| {
                assert_eq!(id, "a");
                Ok("https://example.invalid/once".into())
            },
            configure: |_, _, _| panic!(),
            remove: |_| panic!(),
        }
    }

    #[test]
    fn a_tv_reveals_only_the_requested_code_until_the_link_changes() {
        let hooks = pending_login();
        let ctx = egui::Context::default();
        let mut form = Form::default();
        let draw = |form: &mut Form, events| {
            let input = egui::RawInput {
                events,
                ..Default::default()
            };
            let mut frame = ctx.run_ui(input, |ui| panel(ui, &hooks, form, true, &mut true));
            frame.textures_delta.clear();
            frame
        };
        let frame = draw(&mut form, vec![]);
        assert!(form.code.is_none());
        let pos = frame
            .shapes
            .iter()
            .find_map(|s| match &s.shape {
                egui::Shape::Text(t) if t.galley.text() == tr("Sign in") => {
                    Some(t.pos + t.galley.size() * 0.5)
                }
                _ => None,
            })
            .unwrap();
        let button = |pressed| egui::Event::PointerButton {
            pos,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: Default::default(),
        };
        draw(
            &mut form,
            vec![egui::Event::PointerMoved(pos), button(true), button(false)],
        );
        let until = std::time::Instant::now() + std::time::Duration::from_secs(2);
        while form.code.is_none() && std::time::Instant::now() < until {
            draw(&mut form, vec![]);
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        assert!(form.code.is_some());
        crate::platform_hooks::hide_network_login();
        draw(&mut form, vec![]);
        assert!(form.code.is_none());
        draw(&mut form, vec![button(true), button(false)]);
        let until = std::time::Instant::now() + std::time::Duration::from_secs(2);
        while form.code.is_none() && std::time::Instant::now() < until {
            draw(&mut form, vec![]);
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        assert!(form.code.is_some());
        Arc::make_mut(&mut form.profiles)[0]["detail"] = "https://example.invalid/replaced".into();
        draw(&mut form, vec![]);
        assert!(form.code.is_none());
        assert!(LoginCode::new(&ctx, "a", "http://example.invalid").is_none());
        let long = format!("https://example.invalid/{}", "a".repeat(8192));
        assert!(LoginCode::new(&ctx, "a", &long).is_none());
    }

    #[test]
    fn a_tv_keeps_the_fresh_code_when_login_again_replaces_an_expired_link() {
        static DETAIL: std::sync::Mutex<&'static str> = std::sync::Mutex::new("");
        *DETAIL.lock().unwrap() = "";
        let hooks = PrivateNetworks {
            tailscale: false,
            zerotier: false,
            status: || {
                let detail = *DETAIL.lock().unwrap();
                format!(
                    r#"[{{"provider":"tailscale","state":"login","again":true,"detail":"{detail}","id":"a"}}]"#
                )
            },
            sign_in: |_| panic!(),
            login_again: |id| {
                assert_eq!(id, "a");
                *DETAIL.lock().unwrap() = "https://example.invalid/fresh";
                Ok("https://example.invalid/fresh".into())
            },
            configure: |_, _, _| panic!(),
            remove: |_| panic!(),
        };
        let ctx = egui::Context::default();
        let mut form = Form::default();
        let draw = |form: &mut Form, time: f64, events| {
            let input = egui::RawInput {
                time: Some(time),
                events,
                ..Default::default()
            };
            let mut frame = ctx.run_ui(input, |ui| panel(ui, &hooks, form, true, &mut true));
            frame.textures_delta.clear();
            frame
        };
        // Initial draw polls status at t = 0.0 (sets refresh_at = 1.0) with an empty expired detail.
        let frame = draw(&mut form, 0.0, vec![]);
        assert!(form.code.is_none());
        let pos = frame
            .shapes
            .iter()
            .find_map(|s| match &s.shape {
                egui::Shape::Text(t) if t.galley.text() == tr("Sign in again") => {
                    Some(t.pos + t.galley.size() * 0.5)
                }
                _ => None,
            })
            .unwrap();
        let button = |pressed| egui::Event::PointerButton {
            pos,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: Default::default(),
        };
        draw(
            &mut form,
            0.05,
            vec![egui::Event::PointerMoved(pos), button(true), button(false)],
        );
        // Poll within the 1.0 s refresh window (now < form.refresh_at) until the background sign-in finishes.
        let until = std::time::Instant::now() + std::time::Duration::from_secs(2);
        while form.sign_in.is_some() && std::time::Instant::now() < until {
            draw(&mut form, 0.1, vec![]);
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        assert!(form.sign_in.is_none());
        assert_eq!(
            form.code.as_ref().map(|code| code.link.as_str()),
            Some("https://example.invalid/fresh")
        );
        assert_eq!(form.error, None);
    }

    #[test]
    fn pending_edits_schedule_a_repaint_on_an_idle_tv() {
        let hooks = pending_login();
        let ctx = egui::Context::default();
        let mut form = Form {
            pending: Some(Arc::new(Edit {
                adding: true,
                result: OnceLock::new(),
            })),
            ..Default::default()
        };
        for _ in 0..4 {
            let mut frame = ctx.run_ui(Default::default(), |ui| {
                panel(ui, &hooks, &mut form, true, &mut true)
            });
            frame.textures_delta.clear();
            let delay = frame.viewport_output[&egui::ViewportId::ROOT].repaint_delay;
            assert!(delay <= std::time::Duration::from_secs(1));
        }
    }

    #[test]
    fn a_missing_provider_still_allows_removal_and_never_draws_the_login_url() {
        let hooks = pending_login();
        let ctx = egui::Context::default();
        let mut form = Form::default();
        for _ in 0..2 {
            let mut frame = ctx.run_ui(Default::default(), |ui| {
                panel(ui, &hooks, &mut form, false, &mut true);
            });
            frame.textures_delta.clear();
            let text = frame
                .shapes
                .iter()
                .filter_map(|s| match &s.shape {
                    egui::Shape::Text(t) => Some(t.galley.text()),
                    _ => None,
                })
                .collect::<Vec<_>>()
                .join(" ");
            assert!(text.contains(tr("Remove")), "{text}");
            assert!(text.contains(tr("Sign in")), "{text}");
            assert!(!text.contains("example.invalid"));
            assert!(!text.contains(tr("Add")));
        }
    }
}
