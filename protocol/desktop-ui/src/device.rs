//! What the device Nightjar runs on lacks, for the parts of the interface that would offer it.
//! An Apple TV has no files to pick or share, no pasteboard, no microphone, and is driven by a
//! remote or a controller rather than a keyboard. Links still show: they fall back to the address,
//! to open on another device (`sdl::open_url`).

/// Files can be picked, saved, shared or browsed (transfers, shared folders, logs, import/export).
pub const HAS_FILES: bool = !cfg!(target_os = "tvos");
/// A system clipboard to read and write.
pub const HAS_CLIPBOARD: bool = !cfg!(target_os = "tvos");
/// A microphone to forward to the PC.
pub const HAS_MICROPHONE: bool = !cfg!(target_os = "tvos");
/// USB devices plugged in here can be handed to a PC.
pub const HAS_USB_DEVICES: bool = !cfg!(any(target_os = "ios", target_os = "tvos"));
/// Whether a web page can open here: an Apple TV has no browser, so its guides are the Help page
/// and a PC's web UI is an address to open elsewhere.
pub const HAS_BROWSER: bool = !cfg!(target_os = "tvos");
/// Windows beside the app's own, which Work opens for every program: SDL gives an iPhone, iPad or
/// Apple TV one window per screen and refuses the next.
pub const HAS_WINDOWS: bool = !cfg!(any(target_os = "ios", target_os = "tvos"));
/// The system has a settings page of this app that holds its Local Network permission and that the
/// app may open (iPhone and iPad). A Mac keeps the permission in a list of all apps.
pub const HAS_APP_SETTINGS: bool = cfg!(target_os = "ios");
/// Driven from a keyboard often enough that its shortcuts are worth listing.
pub const KEYBOARD_FIRST: bool = !cfg!(target_os = "tvos");
