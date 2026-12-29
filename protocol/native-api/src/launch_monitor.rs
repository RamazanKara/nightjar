//! The monitors a stream can start on (`GET /session/launch-monitors`), while the host lists
//! [`crate::feature::LAUNCH_MONITOR`].
//!
//! A device reads the list before it launches and names its choice on `/launch` or `/resume` with
//! [`LAUNCH_OPTION`]. The choice holds for that launch alone: the stream's first frame already shows
//! the monitor, and no setting on the host changes. [`crate::monitor_switch`] is its counterpart for
//! a stream that runs.
use serde::{Deserialize, Serialize};

/// The launch parameter that carries a [`LaunchMonitor::id`]. Absent means the host's own choice.
pub const LAUNCH_OPTION: &str = "rlLaunchMonitor";

/// `GET /session/launch-monitors` response.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct LaunchMonitors {
    /// The physical monitors that are on, in the order of `Ctrl + Alt + Shift + F1`–`F12`.
    pub monitors: Vec<LaunchMonitor>,
    /// What a launch streams that leaves the display to the host.
    pub display: LaunchDisplay,
    /// The apps for which that is something else.
    pub apps: Vec<AppDisplay>,
}

impl LaunchMonitors {
    /// What a launch of the app `app_id` streams that leaves the display to the host.
    pub fn display_of(&self, app_id: u32) -> LaunchDisplay {
        self.apps
            .iter()
            .find(|app| app.app_id == app_id)
            .map_or(self.display, |app| app.display)
    }
}

/// One physical monitor a launch can name.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct LaunchMonitor {
    /// What [`LAUNCH_OPTION`] carries. It stays the same when the monitors are plugged in again.
    pub id: String,
    /// 1-based place among the displays that are on, as in
    /// [`crate::monitor_switch::StreamDisplayInfo::index`].
    pub index: u8,
    /// Display device name (e.g. `\\.\DISPLAY1`).
    pub name: String,
    /// The monitor's own name, empty when it tells none.
    pub friendly_name: String,
    /// Desktop size in pixels (0 when unknown).
    pub width: u32,
    pub height: u32,
    /// Refresh rate in millihertz (0 when unknown).
    pub refresh_millihz: u32,
    /// Whether this is the PC's primary monitor.
    pub primary: bool,
}

/// An app whose launch streams something else than most.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct AppDisplay {
    pub app_id: u32,
    pub display: LaunchDisplay,
}

/// What a launch streams that leaves the display to the host.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LaunchDisplay {
    /// One of the PC's monitors: a launch may name which.
    Monitor,
    /// A virtual display. A launch may name a monitor only when it asks for the PC's own display.
    Virtual,
    /// What the host or the app fixes, such as a window or a background desktop: a launch names none.
    Fixed,
    /// A kind from a newer host. Clients offer no choice.
    #[default]
    #[serde(other)]
    Unknown,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_app_may_differ_and_a_newer_kind_is_no_choice() {
        let list: LaunchMonitors = serde_json::from_str(
            r#"{"monitors":[{"id":"a","colour":"red"}],"display":"monitor",
                "apps":[{"app_id":7,"display":"virtual"},{"app_id":8,"display":"hologram"}]}"#,
        )
        .unwrap();
        assert_eq!(list.display_of(1), LaunchDisplay::Monitor);
        assert_eq!(list.display_of(7), LaunchDisplay::Virtual);
        assert_eq!(list.display_of(8), LaunchDisplay::Unknown);
        assert_eq!(list.monitors[0].id, "a");
        let bare: LaunchMonitors = serde_json::from_str("{}").unwrap();
        assert!(bare.monitors.is_empty());
        assert_eq!(bare.display_of(1), LaunchDisplay::Unknown);
    }
}
