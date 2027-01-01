//! Library modules for `nightjar-kodi` (CoreELEC Amlogic decoder, HDR10 sysfs control,
//! input handling, backend detection, and headless mock runner).

pub mod amcodec;
pub mod amhdr;
pub mod backend;
pub mod keys;
pub mod kodi_mock;
pub mod libreelec;
pub mod options;
pub mod probe;
#[cfg(feature = "protocol")]
pub mod session_bridge;
