//! Device-wide membership management alongside Play over the internet.

use super::*;
use crate::platform_hooks::{PRIVATE_NETWORKS, PrivateNetworks};
use serde_json::Value;
use std::sync::{Arc, OnceLock};

const TAILSCALE: &str = "Tailscale";
const ZEROTIER: &str = "ZeroTier";

struct Edit {
    adding: bool,
    result: OnceLock<Result<(), String>>,
}

#[derive(Clone, Default)]
struct Form {
    open: bool,
    zerotier: bool,
    network: String,
    routes: bool,
    confirm: Option<String>,
    error: Option<String>,
    pending: Option<Arc<Edit>>,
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
                "Join the same network as your PC for Nightjar only. Turn on internet play on both devices and pair at home.",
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
                    form.confirm = None;
                    form.profiles = Arc::default();
                    form.refresh_at = 0.0;
                }
                button
            },
        );
        if row.is_some() && form.open {
            panel(ui, hooks, &mut form);
        }
    }
    ui.data_mut(|d| d.insert_temp(id, form));
}

fn panel(ui: &mut Ui, hooks: &PrivateNetworks, form: &mut Form) {
    if let Some(edit) = &form.pending {
        let Some(result) = edit.result.get() else {
            group_row(ui, |ui| {
                ui.label(tr("Applying…"));
            });
            return;
        };
        form.error = result.as_ref().err().cloned();
        if result.is_ok() && edit.adding {
            form.network.clear();
            form.routes = false;
        }
        form.pending = None;
        form.refresh_at = 0.0;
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
    ui.ctx()
        .request_repaint_after(std::time::Duration::from_secs(1));
    group_row(ui, |ui| {
        if hooks.tailscale || hooks.zerotier {
            form.add(ui, hooks);
        }
        if let Some(error) = &form.error {
            ui.colored_label(*WARN, error);
        }
        for profile in form.profiles.clone().iter() {
            form.profile(ui, hooks, profile);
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

    fn add(&mut self, ui: &mut Ui, hooks: &PrivateNetworks) {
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
            self.error = None;
        }
        let label = if self.zerotier {
            tr("Network ID (16 hex digits)")
        } else {
            tr("Control server (HTTPS, optional)")
        };
        let field = ui.label(label);
        ui.text_edit_singleline(&mut self.network)
            .labelled_by(field.id);
        ui.checkbox(&mut self.routes, tr("Accept subnet routes"));
        if quiet_button(ui, en("Add")).clicked() {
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
    }

    fn profile(&mut self, ui: &mut Ui, hooks: &PrivateNetworks, profile: &Value) {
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
            if profile["acceptRoutes"] == true {
                ui.label(tr("Accept subnet routes"));
            }
            match profile["state"].as_str().unwrap_or_default() {
                "login" => {
                    if quiet_button(ui, en("Sign in")).clicked() {
                        self.error = (!detail.starts_with("https://")
                            || (hooks.sign_in)(detail).is_err())
                        .then(|| tr("Could not open the link").to_owned());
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
                    ui.colored_label(*WARN, trf("Failed: {}", &[&detail]));
                }
                _ => {
                    ui.label(tr("Connecting"));
                }
            }
            ui.horizontal_wrapped(|ui| {
                if self.confirm.as_deref() == Some(id) {
                    ui.label(trf("Remove {}?", &[&name.trim()]));
                    if quiet_button(ui, en("Cancel")).clicked() {
                        self.confirm = None;
                    }
                    if danger_button(ui, en("Remove")).clicked() {
                        let remove = hooks.remove;
                        let id = id.to_owned();
                        self.edit(ui.ctx(), false, move || remove(&id));
                        self.confirm = None;
                    }
                } else if quiet_button(ui, en("Remove")).clicked() {
                    self.confirm = Some(id.to_owned());
                }
            });
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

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

    #[test]
    fn a_missing_provider_still_allows_removal_and_never_draws_the_login_url() {
        let hooks = PrivateNetworks {
            tailscale: false,
            zerotier: false,
            status: || {
                r#"[{"provider":"tailscale","state":"login","detail":"https://example.invalid/once","id":"a"}]"#.to_owned()
            },
            sign_in: |_| panic!(),
            configure: |_, _, _| panic!(),
            remove: |_| panic!(),
        };
        let ctx = egui::Context::default();
        let mut form = Form::default();
        for _ in 0..2 {
            let mut frame = ctx.run_ui(Default::default(), |ui| {
                panel(ui, &hooks, &mut form);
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
