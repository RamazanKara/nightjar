//! Which of the PC's monitors a stream can start on, and which one a launch names
//! (`session.launch_monitor`, `rlLaunchMonitor`).
use crate::http::HostDisplay;
use rubylight_native_api::launch_monitor::{LaunchDisplay, LaunchMonitor, LaunchMonitors};

/// What decides on the monitor besides the PC's list.
#[derive(Clone, Copy, Debug)]
pub struct Ask {
    pub app_id: u32,
    /// The "Host display" and "Host virtual display" settings the game starts with.
    pub host_display: HostDisplay,
    pub virtual_display: bool,
}

/// The monitors to choose from before this launch; none while there is nothing to choose: one
/// monitor, a virtual display, or a picture the PC fixes.
pub fn choices(list: &LaunchMonitors, ask: Ask) -> &[LaunchMonitor] {
    let shows_a_monitor = match list.display_of(ask.app_id) {
        LaunchDisplay::Monitor => !ask
            .host_display
            .requests_virtual_display(ask.virtual_display),
        LaunchDisplay::Virtual => ask.host_display == HostDisplay::Physical,
        LaunchDisplay::Fixed | LaunchDisplay::Unknown => false,
    };
    if shows_a_monitor && list.monitors.len() > 1 {
        &list.monitors
    } else {
        &[]
    }
}

/// Which of [`choices`] is `picked`. `None`: the PC's own choice, also while the monitor is off.
pub fn chosen<'a>(choices: &'a [LaunchMonitor], picked: Option<&str>) -> Option<&'a LaunchMonitor> {
    let picked = picked?;
    choices.iter().find(|monitor| monitor.id == picked)
}

/// The monitor this launch names, of the one the user `picked` for the PC. Without a list the PC
/// decides whether the monitor is there.
pub fn sent<'a>(
    picked: Option<&'a str>,
    list: Option<&LaunchMonitors>,
    ask: Ask,
) -> Option<&'a str> {
    let picked = picked?;
    match list {
        Some(list) => chosen(choices(list, ask), Some(picked)).map(|_| picked),
        None => Some(picked),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rubylight_native_api::launch_monitor::AppDisplay;

    fn monitor(id: &str) -> LaunchMonitor {
        LaunchMonitor {
            id: id.into(),
            ..Default::default()
        }
    }

    fn list(monitors: &[&str]) -> LaunchMonitors {
        LaunchMonitors {
            monitors: monitors.iter().map(|id| monitor(id)).collect(),
            display: LaunchDisplay::Monitor,
            apps: vec![
                AppDisplay {
                    app_id: 2,
                    display: LaunchDisplay::Virtual,
                },
                AppDisplay {
                    app_id: 3,
                    display: LaunchDisplay::Fixed,
                },
                AppDisplay {
                    app_id: 4,
                    display: LaunchDisplay::Unknown,
                },
            ],
        }
    }

    fn ask(app_id: u32) -> Ask {
        Ask {
            app_id,
            host_display: HostDisplay::HostDefault,
            virtual_display: false,
        }
    }

    #[test]
    fn a_choice_takes_two_monitors_and_a_stream_of_one() {
        let two = list(&["a", "b"]);
        assert_eq!(choices(&two, ask(1)).len(), 2);
        assert!(choices(&list(&["a"]), ask(1)).is_empty());
        assert!(choices(&list(&[]), ask(1)).is_empty());
        for app in [2, 3, 4] {
            assert!(choices(&two, ask(app)).is_empty(), "app {app}");
        }
        let with = |app_id, host_display, virtual_display| {
            let ask = Ask {
                app_id,
                host_display,
                virtual_display,
            };
            choices(&two, ask).len()
        };
        // The device asks for a virtual display, or for the PC's own over the PC's setting.
        assert_eq!(with(1, HostDisplay::HostDefault, true), 0);
        assert_eq!(with(1, HostDisplay::Extended, false), 0);
        assert_eq!(with(1, HostDisplay::Physical, true), 2);
        assert_eq!(with(2, HostDisplay::Physical, false), 2);
        assert_eq!(with(3, HostDisplay::Physical, false), 0);
        // A PC that says nothing about what it streams.
        assert!(choices(&LaunchMonitors::default(), ask(1)).is_empty());
    }

    #[test]
    fn a_launch_names_the_pick_only_where_it_is_a_choice() {
        let two = list(&["a", "b"]);
        assert_eq!(sent(None, Some(&two), ask(1)), None);
        assert_eq!(sent(Some("b"), Some(&two), ask(1)), Some("b"));
        assert_eq!(sent(Some("gone"), Some(&two), ask(1)), None);
        assert_eq!(sent(Some("b"), Some(&two), ask(2)), None);
        assert_eq!(sent(Some("b"), None, ask(1)), Some("b"));
        assert_eq!(chosen(&two.monitors, None), None);
        assert_eq!(chosen(&two.monitors, Some("a")).unwrap().id, "a");
    }
}
