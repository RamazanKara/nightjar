//! The launcher's tests: what each page and dialog draws, its focus and its commands.

use std::sync::Arc;
use std::sync::atomic::Ordering;

use super::*;
use crate::config::{HomeSort, HostRecord};
use crate::host_page::CheckState;
use crate::host_page::tests::{FakeProbe, info as host_answer};
use crate::pads_view::PadsView;
use rubylight_native_api::usb::UsbHostState;

mod fixtures;
mod harness;
use fixtures::*;
use harness::*;

#[path = "settings_tests.rs"]
mod settings_tests;

mod cards_and_hover_tests;
mod chrome_and_home_tests;
mod coast_tests;
mod destination_tests;
mod first_run_and_focus_tests;
mod first_run_scan_tests;
mod from_moonlight_tests;
mod game_page_tests;
mod hero_stage_tests;
mod host_actions_and_details_tests;
mod host_checks_and_pairing_tests;
mod host_details_limiter_tests;
mod launch_monitor_tests;
mod launch_scene_tests;
mod layout_and_dialog_tests;
mod library_and_demo_tests;
mod library_states_tests;
mod mcp_demo_tests;
mod modal_accessibility_tests;
mod pad_links_and_pin_tests;
mod pairing_panel_tests;
mod pc_capsule_and_focus_tests;
mod picture_tests;
mod plugin_tests;
mod polish_and_override_tests;
mod queue_and_navigation_tests;
mod responsive_and_a11y_tests;
pub(super) mod scene_shots;
mod settings_keys_and_fit_tests;
mod split_screen_tests;
mod stage_shots;
mod tip_tests;
mod touch_feedback_tests;
mod tvos_focus_recovery_tests;
pub(super) mod usb_devices_tests;
mod wake_and_play_tests;
mod work_tests;
