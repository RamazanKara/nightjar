//! Protocol-independent session, media queues, device services and native host API.
//! Applications use the nightjar-core facade.

pub mod audio;
pub mod backup;
pub mod color;
pub mod connect;
pub mod connectivity;
pub mod control;
pub mod frame_gen;
pub mod frame_warp;
pub mod frame_warp_v2;
pub mod motion_cover;
pub use nightjar_policy::full_chroma;
pub mod hang;
pub mod host_loss;
pub mod hosts;
pub mod http;
pub mod input;
pub mod internet;
pub mod mdns;
pub mod pin_lock;
pub mod priority;
pub mod report;
pub mod reprojection;
pub mod route;
pub mod session;
pub mod sharp_color;
pub mod stream_settings;
pub mod stun;
pub use nightjar_policy::tile;
pub mod timing_record;
pub mod update;
pub mod usb;
pub mod video;
pub mod wol;
pub mod work_audio;
pub mod work_clipboard;
pub mod work_connection;
pub mod work_files;
pub mod work_input;
pub mod work_picture;
pub mod work_webauthn;
#[doc(hidden)]
pub mod work_consent;
