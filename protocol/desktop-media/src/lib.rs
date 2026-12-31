//! Nightjar desktop media decode, GPU presentation, streaming pipeline, SDL3 runtime, USB
//! forwarding, controller input and audio modules, without `egui` or `nightjar-desktop-ui`.

#![allow(clippy::not_unsafe_ptr_arg_deref, reason = "SDL3 raw pointers are valid only on the UI thread by crate contract")]

pub use nightjar_desktop_config::{
    app_types, config, controller_layers, gamepad_types, hosts_types, latency_bench_state, network_types, pads_view,
    pin_lock, power_types, shortcuts, stream_types, strings, version_name, window_place_types,
    wol_types, VERSION,
};
pub use hosts_types as hosts;

#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
pub mod amd_decode;
mod av1_join;
pub mod client_commands;
pub mod clipboard;
pub mod clipboard_files;
pub mod controller_audio;
pub mod controller_mouse;
pub mod dmabuf;
pub mod dualsense_bt_audio;
pub mod full_chroma;
pub mod gamepad;
#[cfg(windows)]
pub mod gpu_adapters;
pub mod handheld;
#[cfg(any(windows, test))]
pub mod hdr_switch;
pub mod ios_bridge;
pub mod keymap;
pub mod kms;
pub mod latency_bench;
#[cfg(any(target_os = "linux", test, feature = "test-support"))]
pub mod linux_diagnosis;
#[cfg(any(target_os = "linux", test, feature = "test-support"))]
pub mod linux_video;
#[cfg(target_os = "macos")]
pub mod mac_color_space;
#[cfg(any(
    target_os = "macos",
    target_os = "ios",
    target_os = "tvos",
    test,
    feature = "test-support"
))]
#[cfg_attr(
    not(any(target_os = "macos", target_os = "ios", target_os = "tvos")),
    allow(dead_code)
)]
pub mod mac_display;
#[cfg(any(target_os = "macos", target_os = "ios"))]
pub mod mac_layer;
pub mod media;
pub mod motion_search;
pub mod mp4;
pub mod native_decode;
pub mod network;
pub mod render_device;
pub mod screen_rest;
pub mod sdl;
pub mod second_screen;
pub mod shortcuts_runtime;
// Only Apple TV feeds it; every platform compiles and tests its queue.
#[cfg_attr(not(target_os = "tvos"), allow(dead_code))]
pub mod siri_remote;
pub mod steam_controller_2026;
pub mod stream;
pub mod timing_csv;
#[cfg(not(any(target_os = "ios", target_os = "tvos")))]
pub mod usb;
#[cfg(any(target_os = "ios", target_os = "tvos"))]
#[path = "usb_ios.rs"]
pub mod usb;
pub mod usb_arbitration;
#[cfg(any(target_os = "macos", test))]
pub mod usb_macos;
#[cfg(target_os = "macos")]
pub mod usb_macos_root;
#[cfg(any(windows, test))]
pub mod usb_windows;
#[cfg(target_os = "linux")]
pub mod usb_linux;
#[cfg(any(windows, test, feature = "test-support"))]
pub mod usb_winusb;
// Unix (Linux, macOS, iOS) plus tests/test-support: Linux Vulkan video decode (stubbed outside Linux).
#[cfg(any(unix, test, feature = "test-support"))]
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
pub mod vulkan_video;
pub mod workstation;
