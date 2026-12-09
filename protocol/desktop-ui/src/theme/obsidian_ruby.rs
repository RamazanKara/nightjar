//! Nightjar 7.0 "Obsidian Ruby" palette and liquid-glass Smoked Obsidian material tokens for Desktop.
//!
//! Mirrors the Rubylight host console's Obsidian Ruby palette (`rust/web/src/styles/tokens.css`):
//! - Smoked Obsidian / Alabaster Mineral surfaces with crisp 1 px specular rims and subtle top
//!   catchlight sheens on launcher glass surfaces.
//! - Rubylight Ruby (`#CE1E49` / `#AB153B` dark, `#C81942` light, `#FF7596` text-on-dark accent,
//!   `#2F141E` ruby soft, `#5C2236` ruby hairline) reserved for Play CTAs, active toggles, sliders,
//!   and selected tabs.
//! - Crisp luminous focus ring (`#F5F7FA` dark/OLED, `#111318` day, `4 px #FFFFFF` high contrast)
//!   for 3 m TV and handheld legibility.
//! - Visually isolated outlined soft-danger treatment for destructive actions (`Quit game`,
//!   `Delete`, `Unpair`, `Remove PC`).
//! - Stream-time surfaces (`MENU_*`, `SURFACE_HUD_*`, `DRAWER_*`) are opaque/translucent fills
//!   only with zero blur, zero sheen, and zero backdrop reads.

use egui::Color32;

use crate::ui::design_tokens as t;

const fn rgb(hex: u32) -> Color32 {
    Color32::from_rgb((hex >> 16) as u8, (hex >> 8) as u8, hex as u8)
}

const fn pm(c: u8, a: u8) -> u8 {
    ((c as u16 * a as u16 + 127) / 255) as u8
}

const fn rgba(r: u8, g: u8, b: u8, a: u8) -> Color32 {
    // Premultiplied alpha as egui meshes expect.
    Color32::from_rgba_premultiplied(pm(r, a), pm(g, a), pm(b, a), a)
}

// ---------------------------------------------------------------------------
// Core Night (Smoked Obsidian) palette
// ---------------------------------------------------------------------------
pub const NIGHT_CANVAS: Color32 = rgb(0x090A0D);
pub const NIGHT_SURFACE_LOWEST: Color32 = rgb(0x050608);
pub const NIGHT_SURFACE_LOW: Color32 = rgb(0x0E1015);
pub const NIGHT_SURFACE: Color32 = rgb(0x111319);
pub const NIGHT_SURFACE_HIGH: Color32 = rgb(0x181B24);
pub const NIGHT_SURFACE_HIGHEST: Color32 = rgb(0x212533);
pub const NIGHT_SURFACE_BRIGHT: Color32 = rgb(0x2C3244);

pub const NIGHT_ON_SURFACE: Color32 = rgb(0xF5F7FA);
pub const NIGHT_ON_SURFACE_VARIANT: Color32 = rgb(0xC8CEDB);
pub const NIGHT_OUTLINE: Color32 = rgb(0x9AA3B5);
pub const NIGHT_OUTLINE_VARIANT: Color32 = rgb(0x363E52);
pub const NIGHT_HAIRLINE: Color32 = rgb(0x232836);

// Rubylight Ruby accent roles (Night / OLED)
pub const RUBY_FILL: Color32 = rgb(0xCE1E49);
pub const RUBY_FILL_STRONG: Color32 = rgb(0xAB153B);
pub const RUBY_ON_FILL: Color32 = rgb(0xFFFFFF);
pub const RUBY_TEXT: Color32 = rgb(0xFF7596);
pub const RUBY_SOFT: Color32 = rgb(0x2F141E);
pub const RUBY_HAIRLINE: Color32 = rgb(0x5C2236);
pub const RUBY_GLOW: Color32 = rgba(0xCE, 0x1E, 0x49, 0x56);

// Outlined soft-danger roles (Night / OLED), reconciled onto design tokens
pub const NIGHT_ERROR: Color32 = t::COLOR_ERROR;
pub const NIGHT_DANGER_SOFT: Color32 = rgb(0x331416);
pub const NIGHT_DANGER_LINE: Color32 = rgb(0x66282B);

// Status roles (Night / OLED), reconciled onto design tokens
pub const NIGHT_OK: Color32 = t::COLOR_OK;
pub const NIGHT_WARN: Color32 = t::COLOR_WARN;
pub const NIGHT_OFFLINE: Color32 = rgb(0x6C7589);
pub const NIGHT_PAPER: Color32 = rgb(0xF5F7FA);

// ---------------------------------------------------------------------------
// Core Day (Alabaster Mineral + Rubylight Ruby) palette
// ---------------------------------------------------------------------------
pub const DAY_CANVAS: Color32 = rgb(0xF3F4F7);
pub const DAY_SURFACE_LOWEST: Color32 = rgb(0xFFFFFF);
pub const DAY_SURFACE_LOW: Color32 = rgb(0xF7F8FA);
pub const DAY_SURFACE: Color32 = rgb(0xECEEF3);
pub const DAY_SURFACE_HIGH: Color32 = rgb(0xE5E8F0);
pub const DAY_SURFACE_HIGHEST: Color32 = rgb(0xDDE1EB);
pub const DAY_SURFACE_BRIGHT: Color32 = rgb(0xD3D8E4);

pub const DAY_ON_SURFACE: Color32 = rgb(0x111318);
pub const DAY_ON_SURFACE_VARIANT: Color32 = rgb(0x383E4A);
pub const DAY_OUTLINE: Color32 = rgb(0x525A6B);
pub const DAY_OUTLINE_VARIANT: Color32 = rgb(0xAEB5C2);

// Rubylight Ruby accent roles (Day)
pub const DAY_RUBY_FILL: Color32 = rgb(0xC81942);
pub const DAY_RUBY_FILL_STRONG: Color32 = rgb(0xA11033);
pub const DAY_RUBY_ON_FILL: Color32 = rgb(0xFFFFFF);
pub const DAY_RUBY_TEXT: Color32 = rgb(0xB5153B);
pub const DAY_RUBY_SOFT: Color32 = rgb(0xFDE7ED);
pub const DAY_RUBY_HAIRLINE: Color32 = rgb(0xF2B6C5);
pub const DAY_RUBY_GLOW: Color32 = rgba(0xC8, 0x19, 0x42, 0x3D);

// Outlined soft-danger roles (Day)
pub const DAY_ERROR: Color32 = rgb(0xBD2428);
pub const DAY_DANGER_SOFT: Color32 = rgb(0xFCE7E8);
pub const DAY_DANGER_LINE: Color32 = rgb(0xF0B8BA);

// Status roles (Day)
pub const DAY_OK: Color32 = rgb(0x106E3A);
pub const DAY_WARN: Color32 = rgb(0x8F5000);
pub const DAY_OFFLINE: Color32 = rgb(0x6F7788);
pub const DAY_PAPER: Color32 = rgb(0x111318);

// ---------------------------------------------------------------------------
// Core OLED Black palette (surfaces only; accents follow Night)
// ---------------------------------------------------------------------------
pub const OLED_CANVAS: Color32 = rgb(0x000000);
pub const OLED_SURFACE_HIGH: Color32 = rgb(0x12141B);
pub const OLED_SURFACE_HIGHEST: Color32 = rgb(0x1C202B);
pub const OLED_SURFACE_BRIGHT: Color32 = rgb(0x282E3D);

// ---------------------------------------------------------------------------
// Core High-Contrast palette (>= 7:1 WCAG AAA + 4 px pure-white focus ring)
// ---------------------------------------------------------------------------
pub const HC_CANVAS: Color32 = rgb(0x000000);
pub const HC_SURFACE_LOWEST: Color32 = rgb(0x000000);
pub const HC_SURFACE_LOW: Color32 = rgb(0x0A0B0E);
pub const HC_SURFACE: Color32 = rgb(0x101218);
pub const HC_SURFACE_HIGH: Color32 = rgb(0x1A1D26);
pub const HC_SURFACE_HIGHEST: Color32 = rgb(0x242834);
pub const HC_SURFACE_BRIGHT: Color32 = rgb(0x303545);

pub const HC_ON_SURFACE: Color32 = rgb(0xFFFFFF);
pub const HC_RIM: Color32 = rgb(0xC4C8D6);
pub const HC_RUBY_FILL: Color32 = rgb(0x9E0D32);
pub const HC_RUBY_TEXT: Color32 = rgb(0xFFA3B9);
pub const HC_RUBY_SOFT: Color32 = rgb(0x4D0A1D);
pub const HC_ERROR: Color32 = rgb(0xFFC7C7);
pub const HC_OK: Color32 = rgb(0x7CF0A8);
pub const HC_WARN: Color32 = rgb(0xFFE08A);

// ---------------------------------------------------------------------------
// Crisp luminous focus ring (3 m TV / handheld legibility)
// ---------------------------------------------------------------------------
pub const FOCUS_RING_WIDTH: f32 = 3.0;
pub const FOCUS_GAP: f32 = 2.0;
pub const FOCUS_HALO_BLUR: f32 = 12.0;

pub const HC_FOCUS_RING_WIDTH: f32 = 4.0;
pub const HC_FOCUS_GAP: f32 = 2.0;
pub const HC_FOCUS_RING_COLOR: Color32 = rgb(0xFFFFFF);

pub const NIGHT_FOCUS_RING: Color32 = rgb(0xF5F7FA);
pub const NIGHT_FOCUS_RING_ON_PLAY: Color32 = rgb(0xFFFFFF);
pub const NIGHT_FOCUS_GAP: Color32 = rgba(0x05, 0x06, 0x08, 0xEB);
pub const NIGHT_FOCUS_HALO: Color32 = rgba(0xF5, 0xF7, 0xFA, 0x3D);

pub const DAY_FOCUS_RING: Color32 = rgb(0x111318);
pub const DAY_FOCUS_RING_ON_PLAY: Color32 = rgb(0x111318);
pub const DAY_FOCUS_GAP: Color32 = rgba(0xFF, 0xFF, 0xFF, 0xF0);
pub const DAY_FOCUS_HALO: Color32 = rgba(0x11, 0x13, 0x18, 0x28);

// ---------------------------------------------------------------------------
// Tinted controls, groups, lifts, and stage backdrop tones
// ---------------------------------------------------------------------------
pub const NIGHT_HOVER_LIFT: Color32 = rgba(0xFF, 0xFF, 0xFF, 0x12);
pub const NIGHT_PRESS_LIFT: Color32 = rgba(0xFF, 0xFF, 0xFF, 0x1F);
pub const NIGHT_FOCUS_LIFT: Color32 = rgba(0xFF, 0xFF, 0xFF, 0x0F);

pub const DAY_HOVER_LIFT: Color32 = rgba(0x11, 0x13, 0x18, 0x0F);
pub const DAY_PRESS_LIFT: Color32 = rgba(0x11, 0x13, 0x18, 0x1A);
pub const DAY_FOCUS_LIFT: Color32 = rgba(0x11, 0x13, 0x18, 0x0A);

pub const NIGHT_TINT_GROUP_FILL: Color32 = rgba(0x15, 0x18, 0x24, 0xD8);
pub const NIGHT_TINT_GROUP_ON_ART: Color32 = rgba(0x15, 0x18, 0x24, 0xCE);
pub const NIGHT_TINT_GROUP_ON_SKY: Color32 = rgba(0x16, 0x1A, 0x26, 0xD4);
pub const NIGHT_TINT_CONTROL_FILL: Color32 = rgba(0x1D, 0x22, 0x32, 0xC8);
pub const NIGHT_TINT_SEG_ON: Color32 = rgba(0x25, 0x2B, 0x3D, 0xEC);
pub const NIGHT_TINT_RIM_TOP: Color32 = rgba(0xFF, 0xFF, 0xFF, 0x44);
pub const NIGHT_TINT_RIM_MID: Color32 = rgba(0xFF, 0xFF, 0xFF, 0x16);
pub const NIGHT_TINT_RIM_BOTTOM: Color32 = rgba(0xFF, 0xFF, 0xFF, 0x20);
pub const NIGHT_SEPARATOR: Color32 = rgba(0xFF, 0xFF, 0xFF, 0x14);
pub const NIGHT_TRACK_FILL: Color32 = rgba(0x2B, 0x32, 0x45, 0xEC);

pub const DAY_TINT_GROUP_FILL: Color32 = rgba(0xFF, 0xFF, 0xFF, 0xF0);
pub const DAY_TINT_GROUP_ON_ART: Color32 = rgba(0xFF, 0xFF, 0xFF, 0xF2);
pub const DAY_TINT_GROUP_ON_SKY: Color32 = rgba(0xFF, 0xFF, 0xFF, 0xEB);
pub const DAY_TINT_CONTROL_FILL: Color32 = rgba(0xFF, 0xFF, 0xFF, 0xE6);
pub const DAY_TINT_SEG_ON: Color32 = rgba(0xE5, 0xE8, 0xF0, 0xF5);
pub const DAY_TINT_RIM: Color32 = rgba(0xD8, 0xDC, 0xE4, 0xEB);
pub const DAY_TINT_RIM_STRONG: Color32 = rgba(0xAE, 0xB5, 0xC2, 0xD8);
pub const DAY_SEPARATOR: Color32 = rgba(0xD8, 0xDC, 0xE4, 0xEB);
pub const DAY_TRACK_FILL: Color32 = rgba(0xD8, 0xDC, 0xE4, 0xF2);

pub const OLED_TINT_GROUP_FILL: Color32 = rgba(0x0E, 0x10, 0x15, 0xF0);
pub const OLED_TINT_GROUP_ON_SKY: Color32 = rgba(0x11, 0x13, 0x19, 0xF2);

pub const NIGHT_SKY_TOP: Color32 = rgb(0x10131C);
pub const NIGHT_SKY_MID: Color32 = rgb(0x090A0D);
pub const NIGHT_SKY_BOTTOM: Color32 = rgb(0x090A0D);
pub const NIGHT_SKY_GLOW: Color32 = rgba(0x52, 0x62, 0x82, 0x64);
pub const NIGHT_SKY_RING: Color32 = rgba(0xFF, 0x75, 0x96, 0x1E);
pub const NIGHT_FADE: Color32 = rgb(0x090A0D);

pub const DAY_SKY_TOP: Color32 = rgb(0xFFFFFF);
pub const DAY_SKY_MID: Color32 = rgb(0xF5F6F9);
pub const DAY_SKY_BOTTOM: Color32 = rgb(0xF3F4F7);
pub const DAY_SKY_GLOW: Color32 = rgba(0xFF, 0xFF, 0xFF, 0x55);
pub const DAY_SKY_RING: Color32 = rgba(0xC8, 0x19, 0x42, 0x1E);
pub const DAY_FADE: Color32 = rgb(0xF3F4F7);

pub const OLED_SKY_TOP: Color32 = rgb(0x040507);
pub const OLED_SKY_MID: Color32 = rgb(0x000000);
pub const OLED_SKY_BOTTOM: Color32 = rgb(0x000000);
pub const OLED_FADE: Color32 = rgb(0x000000);

pub const NIGHT_PAGE_DIM: Color32 = rgba(0x05, 0x06, 0x08, 0xAD);
pub const DAY_PAGE_DIM: Color32 = rgba(0x11, 0x13, 0x18, 0x66);

pub const PLAY_RIM_TOP: Color32 = rgba(0xFF, 0xFF, 0xFF, 0x58);
pub const NIGHT_PLAY_RIM_BOTTOM: Color32 = rgba(0x00, 0x00, 0x00, 0x44);
pub const DAY_PLAY_RIM_BOTTOM: Color32 = rgba(0x00, 0x00, 0x00, 0x26);
pub const PLAY_GLOW_BLUR: f32 = 26.0;

pub const NIGHT_COVER_RIM_TOP: Color32 = rgba(0xFF, 0xFF, 0xFF, 0x3A);
pub const NIGHT_COVER_RIM_BOTTOM: Color32 = rgba(0xFF, 0xFF, 0xFF, 0x14);
pub const DAY_COVER_RIM_TOP: Color32 = rgba(0xFF, 0xFF, 0xFF, 0x66);
pub const DAY_COVER_RIM_BOTTOM: Color32 = rgba(0x11, 0x13, 0x18, 0x26);
pub const NIGHT_COVER_SHADOW: Color32 = rgba(0x00, 0x00, 0x00, 0x8C);
pub const DAY_COVER_SHADOW: Color32 = rgba(0x11, 0x13, 0x18, 0x2A);
pub const NIGHT_COVER_PLACEHOLDER: Color32 = rgb(0x181B24);
pub const DAY_COVER_PLACEHOLDER: Color32 = rgb(0xE5E8F0);
pub const OLED_COVER_PLACEHOLDER: Color32 = rgb(0x12141B);

// ---------------------------------------------------------------------------
// Smoked Obsidian / Alabaster Mineral liquid-glass material recipes
// (Luminous 1 px specular top catchlight + subtle top sheen on launcher glass;
// strictly zero blur and zero sheen on stream-time menus)
// ---------------------------------------------------------------------------
pub const GLASS_NIGHT_CHROME_LIVE_FILL: Color32 = rgba(0x16, 0x1A, 0x26, 0xA8);
pub const GLASS_NIGHT_CHROME_BAKED_FILL: Color32 = rgba(0x16, 0x1A, 0x26, 0xBC);
pub const GLASS_NIGHT_PANEL_LIVE_FILL: Color32 = rgba(0x14, 0x18, 0x24, 0xCE);
pub const GLASS_NIGHT_PANEL_BAKED_FILL: Color32 = rgba(0x15, 0x19, 0x25, 0xDC);
pub const GLASS_NIGHT_MENU_FILL: Color32 = rgba(0x11, 0x13, 0x19, 0xF4);
pub const GLASS_NIGHT_CHIP_FILL: Color32 = rgba(0x1A, 0x20, 0x30, 0xB8);
pub const GLASS_NIGHT_SHEEN_TOP: Color32 = rgba(0xFF, 0xFF, 0xFF, 0x20);
pub const GLASS_NIGHT_RIM_TOP: Color32 = rgba(0xFF, 0xFF, 0xFF, 0x4E);
pub const GLASS_NIGHT_RIM_BODY: Color32 = rgba(0xFF, 0xFF, 0xFF, 0x16);
pub const GLASS_NIGHT_RIM_BOTTOM: Color32 = rgba(0xFF, 0xFF, 0xFF, 0x22);
pub const GLASS_NIGHT_SHADOW: Color32 = rgba(0x00, 0x00, 0x00, 0xA8);

pub const GLASS_DAY_CHROME_LIVE_FILL: Color32 = rgba(0xFF, 0xFF, 0xFF, 0xDE);
pub const GLASS_DAY_CHROME_BAKED_FILL: Color32 = rgba(0xFF, 0xFF, 0xFF, 0xEB);
pub const GLASS_DAY_PANEL_LIVE_FILL: Color32 = rgba(0xFF, 0xFF, 0xFF, 0xEB);
pub const GLASS_DAY_PANEL_BAKED_FILL: Color32 = rgba(0xFF, 0xFF, 0xFF, 0xF5);
pub const GLASS_DAY_CHIP_FILL: Color32 = rgba(0xFF, 0xFF, 0xFF, 0xEB);
pub const GLASS_DAY_SHEEN_TOP: Color32 = rgba(0xFF, 0xFF, 0xFF, 0x24);
pub const GLASS_DAY_RIM_TOP: Color32 = rgba(0xFF, 0xFF, 0xFF, 0xD8);
pub const GLASS_DAY_RIM_BODY: Color32 = rgba(0xD8, 0xDC, 0xE4, 0xCC);
pub const GLASS_DAY_HAIRLINE: Color32 = rgba(0xD8, 0xDC, 0xE4, 0xEB);
pub const GLASS_DAY_SHADOW: Color32 = rgba(0x11, 0x13, 0x18, 0x24);

pub const GLASS_SOLID_FILL: Color32 = rgb(0x000000);
pub const GLASS_SOLID_RIM: Color32 = HC_RIM;

// ---------------------------------------------------------------------------
// Stream-time HUD & Control Center Drawer (night-locked, zero blur)
// ---------------------------------------------------------------------------
pub const SURFACE_HUD_FILL: Color32 = rgba(0x11, 0x13, 0x19, 0xD8);
pub const SURFACE_HUD_RIM: Color32 = rgba(0xFF, 0xFF, 0xFF, 0x24);
pub const SURFACE_HUD_LABEL: Color32 = NIGHT_ON_SURFACE;

pub const DRAWER_PANEL_FILL: Color32 = rgba(0x11, 0x13, 0x19, 0xF4);
pub const DRAWER_PANEL_RIM: Color32 = rgba(0xFF, 0xFF, 0xFF, 0x22);
pub const DRAWER_PANEL_RIM_TOP: Color32 = rgba(0xFF, 0xFF, 0xFF, 0x30);
pub const DRAWER_CARD_FILL: Color32 = NIGHT_SURFACE_HIGH;
pub const DRAWER_CARD_RIM: Color32 = rgba(0xFF, 0xFF, 0xFF, 0x18);
pub const DRAWER_CARD_ACTIVE_FILL: Color32 = RUBY_SOFT;
pub const DRAWER_CARD_ACTIVE_RIM: Color32 = RUBY_HAIRLINE;
pub const DRAWER_TAB_BAR_FILL: Color32 = NIGHT_SURFACE_LOW;
pub const DRAWER_LABEL: Color32 = NIGHT_ON_SURFACE;
pub const DRAWER_LABEL_SECONDARY: Color32 = NIGHT_ON_SURFACE_VARIANT;
pub const DRAWER_SCRIM: Color32 = rgba(0x05, 0x06, 0x08, 0x52);
