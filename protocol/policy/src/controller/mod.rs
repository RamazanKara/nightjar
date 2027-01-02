//! Pure Android/Nightjar controller policy extracted from `ControllerHandler`:
//! stick/trigger deadzone and normalization (`deadzone`), key/button remapping
//! and emulated combos (`mapping`), arrival/capability/Steam-Controls rules
//! (`arrival`), controller slot reservation & multi-context input fusion
//! (`slots`), a PC's and a game's remaps over the main ones (`map_layers`),
//! the button that lets the gyro through (`gyro_button`),
//! whether somebody is playing with one (`play`),
//! which controller is which player (`player_order`),
//! combos/GuideHold/mouse/menu-capture state machines (`state_machine`),
//! controller combos that send a keyboard shortcut (`pad_shortcut`),
//! user-defined button combinations that hold a PC button (`pad_combo`),
//! and rumble/sensor/gyro/battery/Steam-haptics policies (`haptics_sensor`,
//! `steam_haptics`).

pub mod arrival;
pub mod combos;
pub mod deadzone;
pub mod gyro_button;
pub mod haptics_sensor;
pub mod map_layers;
pub mod mapping;
pub mod maps;
pub mod menu_combo;
pub mod pad_combo;
pub mod pad_shortcut;
pub mod play;
pub mod player_order;
pub mod slots;
pub mod state_machine;
pub mod steam_haptics;

pub use arrival::resolve_emulated_controller;
pub use maps::{lenient_connect_as, valid_connect_as};

/// Maximum number of controller slots tracked in the 16-bit active gamepad mask.
pub const MAX_GAMEPADS: usize = 16;

/// Wire controller types (`MoonBridge.LI_CTYPE_*`).
pub mod controller_type {
    pub const UNKNOWN: u8 = 0x00;
    pub const XBOX: u8 = 0x01;
    pub const PS: u8 = 0x02;
    pub const NINTENDO: u8 = 0x03;
    pub const STEAM: u8 = rubylight_protocol::steam_controller::LI_CTYPE_STEAM;
}
