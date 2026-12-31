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
/// The app may open the system's settings where its Local Network permission is: an iPhone or iPad
/// has a page of the app's own, a Mac a list of all apps under Privacy & Security.
pub const HAS_APP_SETTINGS: bool = cfg!(any(target_os = "ios", target_os = "macos"));
/// Driven from a keyboard often enough that its shortcuts are worth listing.
pub const KEYBOARD_FIRST: bool = !cfg!(target_os = "tvos");
