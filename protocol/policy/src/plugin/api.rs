//! Shared value types. Java uses the same keys through NightjarPolicyJni.plugin.

use super::*;
use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, Default, PartialEq, Eq, Deserialize, Serialize)]
#[serde(default)]
pub struct Choice {
    /// Empty is Nightjar's own look. A saved display name survives a missing file.
    pub id: String,
    pub palette: String,
    pub name: String,
}

#[derive(Clone, Debug, Default, Deserialize, Serialize)]
#[serde(default)]
pub struct Options {
    pub form: Form,
    pub language: String,
    pub day: bool,
    pub oled: bool,
    pub high_contrast: bool,
    pub reduced_motion: bool,
    pub muted: bool,
    pub library: Option<Library>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
pub struct Colors {
    pub canvas: Rgb,
    pub surface: Rgb,
    pub control: Rgb,
    pub selected: Rgb,
    pub text: Rgb,
    pub quiet: Rgb,
    pub faint: Rgb,
    pub accent: Rgb,
    pub on_accent: Rgb,
    pub accent_ink: Rgb,
    pub accent_soft: Rgb,
    pub line: Rgb,
    pub danger: Rgb,
    pub danger_soft: Rgb,
    pub ok: Rgb,
    pub ring: Rgb,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
pub struct Correction {
    pub field: &'static str,
    pub from: Rgb,
    pub to: Rgb,
}

#[derive(Clone, Debug, Serialize)]
pub struct Look {
    pub choice: Choice,
    pub day: bool,
    pub always_dark: bool,
    /// None means use Nightjar's built-in high-contrast palette.
    pub colors: Option<Colors>,
    pub parts: Parts,
    pub spacing: f32,
    pub control_min: u8,
    pub bar_min: u8,
    pub row_height: u8,
    pub muted: bool,
    pub corrections: Vec<Correction>,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct Trial {
    pub choice: Choice,
    pub last_input_ms: u64,
}

/// The launcher keeps this in memory, including across Android activity recreation.
/// Only the choice goes in backups. Guard is local to this installation.
#[derive(Clone, Debug, Default, Deserialize, Serialize)]
#[serde(default)]
pub struct State {
    pub saved: Choice,
    pub trial: Option<Trial>,
    pub guard: Guard,
}

#[derive(Clone, Debug, Default, Deserialize, Serialize)]
#[serde(default)]
pub struct Guard {
    pub id: String,
    pub failures: u8,
    pub started_ms: Option<u64>,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(tag = "action", rename_all = "snake_case")]
pub enum Event {
    Start,
    Try { choice: Choice },
    Use { choice: Choice },
    Input,
    Tick,
    Keep,
    Back,
    Own,
    Healthy,
    Exit,
}

#[derive(Clone, Debug, Serialize)]
pub struct Notice {
    pub reason: Reason,
    pub name: String,
}
