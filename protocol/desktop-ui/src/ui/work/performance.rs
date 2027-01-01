//! Work's Performance: the quality modes and resource profiles the PC lets this device choose, what
//! the workstation uses, and how the connection is with its recovery steps.

use egui::{Id, Ui};

use crate::strings::{tr, trf};
use crate::theme::space;
use crate::ui::widgets::flush_group_run;

use super::WorkUiState;
use super::model::{
    CustomResourceCaps, LosslessCompatibility, WorkHostState, WorkIntent, WorkQualityMode,
    WorkResourceProfile, WorkTelemetry,
};
use super::rows::{self, Act, Line};

pub const BATTERY_SAVER_ID: &str = "work-perf-battery-saver";
pub const APPLY_CAPS_ID: &str = "work-perf-apply-caps";
pub const RUN_DIAGNOSTICS_ID: &str = "work-perf-run-diagnostics";

pub fn show(
    state: &mut WorkUiState,
    ui: &mut Ui,
    work: &WorkHostState,
    intents: &mut Vec<WorkIntent>,
) {
    rows::columns(ui, |ui, side| {
        if side == 0 {
            show_quality(ui, work, intents);
            rows::section_gap(ui);
            show_resources(state, ui, work, intents);
        } else {
            show_telemetry(ui, work.telemetry.as_ref());
            rows::section_gap(ui);
            show_connection(ui, work, intents);
        }
    });
}

fn show_quality(ui: &mut Ui, work: &WorkHostState, intents: &mut Vec<WorkIntent>) {
    rows::heading(ui, tr("Quality"), &[]);
    if !work.capabilities.host_quality_controls {
        rows::note_row(
            ui,
            tr("Host quality profile switching is not yet supported by this host."),
        );
        return;
    }
    for mode in WorkQualityMode::ALL {
        let mut lines = vec![Line::facts(tr(mode.description()))];
        let mut compatible = true;
        if mode == WorkQualityMode::LosslessDesktop
            && let LosslessCompatibility::Incompatible { reason } = &work.lossless_compat
        {
            compatible = false;
            lines.push(Line::bad(if reason.is_empty() {
                tr("Incompatible").to_owned()
            } else {
                format!("{} · {}", tr("Incompatible"), tr(reason))
            }));
        }
        let selected = work.quality_mode == mode;
        let used = rows::choice_row(
            ui,
            Id::unique(mode.key()),
            tr(mode.label()),
            &lines,
            selected,
            work.grants.can_control() && compatible,
        );
        if used && !selected {
            intents.push(WorkIntent::SetQualityMode(mode));
        }
    }
    flush_group_run(ui.ctx());
    ui.add_space(crate::theme::plugin_metrics::gap(space::L));
    let about = tr("Reduces background activity and keeps your chosen quality.");
    let used = rows::switch_row(
        ui,
        Id::unique(BATTERY_SAVER_ID),
        tr("Battery-saving policy"),
        &[Line::facts(about)],
        work.battery_saver,
        true,
    );
    if used {
        intents.push(WorkIntent::SetBatterySaver(!work.battery_saver));
    }
}

fn show_resources(
    state: &mut WorkUiState,
    ui: &mut Ui,
    work: &WorkHostState,
    intents: &mut Vec<WorkIntent>,
) {
    rows::heading(ui, tr("Resource profile"), &[]);
    if let Some((profile, fps, kbps)) = work.video_limits {
        rows::value_row(
            ui,
            tr(profile.label()),
            &Line::facts(format!("≤ {fps} fps · {:.1} Mbps", kbps as f32 / 1000.0)),
        );
        return;
    }
    if !work.capabilities.host_resource_controls {
        rows::note_row(
            ui,
            tr("Host resource profile enforcement is not yet supported by this host."),
        );
        return;
    }
    let usable = work.grants.can_control();
    for profile in WorkResourceProfile::ALL {
        let selected = work.resource_profile == profile;
        let used = rows::choice_row(
            ui,
            Id::unique(profile.key()),
            tr(profile.label()),
            &[Line::facts(tr(profile.description()))],
            selected,
            usable,
        );
        if used && !selected {
            intents.push(WorkIntent::SetResourceProfile(profile));
        }
    }
    if work.resource_profile == WorkResourceProfile::Custom {
        flush_group_run(ui.ctx());
        ui.add_space(crate::theme::plugin_metrics::gap(space::L));
        show_caps(ui, &mut state.custom_caps_draft, usable, intents);
    }
}

fn show_caps(
    ui: &mut Ui,
    caps: &mut CustomResourceCaps,
    usable: bool,
    intents: &mut Vec<WorkIntent>,
) {
    let cpu = &mut caps.cpu_cap_pct;
    rows::slider_row(ui, tr("CPU cap (%)"), cpu, 20..=100, 1.0, "", usable);
    let rate = &mut caps.bandwidth_mbps;
    let name = tr("Bandwidth cap (Mbps)");
    rows::slider_row(ui, name, rate, 5..=200, 1.0, "", usable);
    let fps = &mut caps.max_fps;
    rows::slider_row(
        ui,
        tr("Max frame rate (fps)"),
        fps,
        15..=120,
        1.0,
        "",
        usable,
    );
    // A GPU cap only where the host's provider enforces it.
    if caps.can_enforce_gpu_cap {
        let mut gpu = caps.gpu_cap_pct.unwrap_or(50);
        if rows::slider_row(ui, tr("GPU cap (%)"), &mut gpu, 15..=100, 1.0, "", usable) {
            caps.gpu_cap_pct = Some(gpu);
        }
    } else {
        rows::note_row(
            ui,
            tr(
                "GPU cap is unavailable because this provider cannot enforce per-session GPU quotas.",
            ),
        );
    }
    flush_group_run(ui.ctx());
    ui.add_space(crate::theme::plugin_metrics::gap(space::L));
    let apply = Act::new(Id::unique(APPLY_CAPS_ID), tr("Apply custom caps")).enabled(usable);
    if rows::acts(ui, &[apply], false).is_some() {
        let mut caps = *caps;
        if !caps.can_enforce_gpu_cap {
            caps.gpu_cap_pct = None;
        }
        intents.push(WorkIntent::ApplyCustomResourceCaps(caps));
    }
}

fn memory(used: Option<u32>, total: Option<u32>) -> Option<String> {
    let used = used?;
    Some(match total {
        Some(total) => format!("{used} / {total} MiB"),
        None => format!("{used} MiB"),
    })
}

/// What the workstation uses, as far as the PC reports it.
fn show_telemetry(ui: &mut Ui, telemetry: Option<&WorkTelemetry>) {
    rows::heading(ui, tr("Statistics"), &[]);
    let Some(tel) = telemetry else {
        rows::note_row(ui, tr("Performance details appear while the second desktop is running."));
        return;
    };
    let percent = |value: Option<f32>| value.map(|v| format!("{v:.1}%"));
    let video = match tel.encode_ms {
        Some(ms) => format!("{:.1} fps · {ms:.1} ms", tel.video_fps),
        None => format!("{:.1} fps", tel.video_fps),
    };
    let rate = format!("{:.1} Mbps", tel.bandwidth_kbps as f32 / 1000.0);
    let age = trf("{} ms", &[&tel.sample_age_ms.to_string()]);
    for (name, value) in [
        (tr("CPU"), percent(tel.cpu_pct)),
        (tr("GPU"), percent(tel.gpu_pct)),
        (
            tr("Video memory (VRAM)"),
            memory(tel.vram_used_mib, tel.vram_total_mib),
        ),
        (
            tr("Memory (RAM)"),
            memory(tel.ram_used_mib, tel.ram_total_mib),
        ),
        (tr("Bandwidth"), Some(rate)),
        (tr("Video / Encode"), Some(video)),
        (tr("Isolation sample age"), Some(age)),
    ] {
        if let Some(value) = value {
            rows::value_row(ui, name, &Line::facts(value));
        }
    }
    let scope = if tel.scope_label.is_empty() {
        tr("Second desktop session")
    } else {
        tr(&tel.scope_label)
    };
    let mut lines = vec![Line::facts(scope)];
    if tel.contention_throttled {
        lines.push(Line::state(false, tr("Protecting local gaming")));
    }
    rows::row(ui, "", &lines, &[]);
}

fn show_connection(ui: &mut Ui, work: &WorkHostState, intents: &mut Vec<WorkIntent>) {
    rows::heading(ui, tr("Connection"), &[]);
    let diagnostics = &work.diagnostics;
    let healthy = diagnostics.healthy;
    let path = if diagnostics.path_label.is_empty() {
        tr("Paired TLS 1.3 (rubylight-work/1)")
    } else {
        tr(&diagnostics.path_label)
    };
    let state = if healthy {
        tr("Healthy")
    } else {
        tr("Action needed")
    };
    let summary = if !diagnostics.summary.is_empty() {
        tr(&diagnostics.summary)
    } else if healthy {
        tr("Second desktop is reachable on the PC")
    } else {
        tr("Second desktop isn’t ready on the PC")
    };
    let lines = [Line::state(healthy, state), Line::facts(summary)];
    rows::row(ui, path, &lines, &[]);

    let mut steps: Vec<&str> = diagnostics.recovery_steps.iter().map(|s| tr(s)).collect();
    if steps.is_empty() && !healthy {
        steps = vec![
            tr("Confirm the PC has a verified second desktop provider and active grant for this device."),
            tr("Check Second desktop on the PC, then refresh."),
        ];
    }
    if !steps.is_empty() {
        let steps: Vec<Line> = steps
            .iter()
            .enumerate()
            .map(|(n, step)| Line::facts(format!("{}. {step}", n + 1)))
            .collect();
        rows::row(ui, tr("Safe recovery steps"), &steps, &[]);
    }
    flush_group_run(ui.ctx());
    ui.add_space(crate::theme::plugin_metrics::gap(space::L));
    let run = Act::new(
        Id::unique(RUN_DIAGNOSTICS_ID),
        tr("Run connection diagnostics"),
    );
    if rows::acts(ui, &[run], false).is_some() {
        intents.push(WorkIntent::RunConnectionDiagnostics);
    }
}
