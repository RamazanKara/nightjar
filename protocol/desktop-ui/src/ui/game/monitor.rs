//! Which monitor of the PC a game's stream starts on: the button beside Play on the game's page, and
//! what decides whether a page or a menu offers the choice at all.

use super::*;
use nightjar_policy::http::{AppControl, Feature};
use nightjar_policy::launch_monitor::{self, Ask};
use rubylight_native_api::launch_monitor::LaunchMonitor;

/// The widest the button's words get. A monitor may name itself at any length.
const WORDS_MOST: f32 = 190.0;

/// The button that names the monitor.
pub(super) struct Pill {
    /// The chosen monitor, cut to [`WORDS_MOST`].
    pub words: String,
    /// All of it, for a screen reader and the pointer.
    pub said: String,
}

impl Launcher {
    /// Whether the PC lets this device name a monitor when it starts a stream.
    fn offers_monitors(&self, host: &Host) -> bool {
        self.launch_monitors
            && host.reach == Reach::Online
            && host.paired()
            && host
                .info
                .as_ref()
                .is_some_and(|info| info.capabilities.has(Feature::LaunchMonitor))
    }

    /// The monitors a stream of `game` can start on. None where there is nothing to choose: a PC
    /// that does not offer it or has one monitor, a game that streams from a virtual display, and
    /// a tile that starts no game.
    pub(in crate::ui) fn monitors_for<'a>(
        &self,
        host: &'a Host,
        game: GameTarget,
    ) -> &'a [LaunchMonitor] {
        let Some(list) = host
            .native
            .launch_monitors
            .list
            .as_deref()
            .filter(|list| list.monitors.len() > 1 && self.offers_monitors(host))
        else {
            return &[];
        };
        let Some(app) = dialogs::classic_of(host, game, &self.favourites)
            .filter(|app| app.control == AppControl::None)
        else {
            return &[];
        };
        let settings = self.stream_settings(host, Some(app));
        let ask = Ask {
            app_id: app.id as u32,
            host_display: settings.host_display.into(),
            virtual_display: settings.virtual_display,
        };
        launch_monitor::choices(list, ask)
    }

    /// Asks the PC for its monitors when `place`, a page or a menu that shows them, has just
    /// opened. One that stays open does not ask again, and a PC without the choice is never asked.
    pub(in crate::ui) fn read_monitors(
        &self,
        ctx: &egui::Context,
        host: &Host,
        place: &str,
        commands: &mut Vec<Command>,
    ) {
        if !self.offers_monitors(host) {
            return;
        }
        let frame = ctx.cumulative_frame_nr();
        let key = Id::unique(("launch-monitors", place, host.id));
        let last = ctx.data_mut(|d| {
            let last = d.get_temp::<u64>(key);
            d.insert_temp(key, frame);
            last
        });
        let opened = last.is_none_or(|last| frame > last + 1);
        if host
            .native
            .launch_monitors
            .due(opened, std::time::Instant::now())
        {
            commands.push(Command::ReadLaunchMonitors(host.id));
        }
    }
}

/// What the button says for the monitor `picked` of `monitors`.
pub(super) fn pill(ui: &Ui, monitors: &[LaunchMonitor], picked: Option<&str>) -> Pill {
    let name = launch_monitor::chosen(monitors, picked).map_or_else(
        || tr("Host default").to_owned(),
        |monitor| title(monitor, monitors),
    );
    let font = semibold(Size::STAGE.font);
    let width = |words: &str| {
        ui.painter()
            .layout_no_wrap(words.to_owned(), font.clone(), Color32::PLACEHOLDER)
            .size()
            .x
    };
    Pill {
        said: trf("Monitor: {}", &[&name]),
        words: shortened(name, |words| width(words) <= WORDS_MOST),
    }
}

/// `name` if it `fits`, else as much of it as does, with an ellipsis.
fn shortened(name: String, fits: impl Fn(&str) -> bool) -> String {
    if fits(&name) {
        return name;
    }
    let mut kept: Vec<char> = name.chars().collect();
    while kept.pop().is_some() {
        let words: String = kept.iter().collect();
        let words = format!("{}…", words.trim_end());
        if fits(&words) {
            return words;
        }
    }
    name
}

/// What a monitor is called: its own name, or its number where it has none or where another one
/// has the same.
pub(in crate::ui) fn title(monitor: &LaunchMonitor, all: &[LaunchMonitor]) -> String {
    let own = monitor.friendly_name.trim();
    let twin = all
        .iter()
        .any(|other| other.id != monitor.id && other.friendly_name.trim() == own);
    if own.is_empty() {
        number(monitor)
    } else if twin {
        format!("{own} · {}", number(monitor))
    } else {
        own.to_owned()
    }
}

/// The line under that name: its number, unless the name says it, then its size and rate where the
/// PC told them, and whether it is the PC's primary one.
pub(in crate::ui) fn details(monitor: &LaunchMonitor, all: &[LaunchMonitor]) -> String {
    let numbered = title(monitor, all).ends_with(&number(monitor));
    let mut mode = Vec::new();
    if monitor.width > 0 && monitor.height > 0 {
        mode.push(format!("{}×{}", monitor.width, monitor.height));
    }
    if monitor.refresh_millihz > 0 {
        mode.push(rate(monitor.refresh_millihz));
    }
    let mode = mode.join(" ");
    let parts = [(!numbered).then(|| number(monitor)), Some(mode)];
    let line = parts
        .into_iter()
        .flatten()
        .filter(|part| !part.is_empty())
        .collect::<Vec<_>>()
        .join(" · ");
    if !monitor.primary {
        line
    } else if line.is_empty() {
        tr("Primary").to_owned()
    } else {
        format!("{line} ({})", tr("Primary"))
    }
}

fn number(monitor: &LaunchMonitor) -> String {
    trf("Monitor {}", &[&monitor.index])
}

/// In whole hertz, as the monitor is sold: this list tells monitors apart, and 119.88 Hz is one of
/// 120 Hz.
fn rate(millihz: u32) -> String {
    format!("{} Hz", (f64::from(millihz) / 1000.0).round())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn monitor(index: u8, name: &str) -> LaunchMonitor {
        LaunchMonitor {
            id: format!("id-{index}"),
            index,
            name: format!(r"\\.\DISPLAY{index}"),
            friendly_name: name.into(),
            width: 3840,
            height: 2160,
            refresh_millihz: 119_880,
            primary: index == 1,
        }
    }

    #[test]
    fn a_monitor_goes_by_its_name_and_by_its_number_where_that_says_too_little() {
        let all = [monitor(1, "LG ULTRAGEAR+"), monitor(2, " ")];
        assert_eq!(title(&all[0], &all), "LG ULTRAGEAR+");
        assert_eq!(
            details(&all[0], &all),
            "Monitor 1 · 3840×2160 120 Hz (Primary)"
        );
        // No name: the number stands above, and is not said twice.
        assert_eq!(title(&all[1], &all), "Monitor 2");
        assert_eq!(details(&all[1], &all), "3840×2160 120 Hz");

        let twins = [monitor(1, "DELL U2720Q"), monitor(2, "DELL U2720Q")];
        assert_eq!(title(&twins[0], &twins), "DELL U2720Q · Monitor 1");
        assert_eq!(title(&twins[1], &twins), "DELL U2720Q · Monitor 2");
        assert_eq!(details(&twins[1], &twins), "3840×2160 120 Hz");

        // A PC that could not read the mode says no "0×0 0 Hz".
        let mut bare = monitor(1, "");
        (bare.width, bare.height, bare.refresh_millihz) = (0, 0, 0);
        assert_eq!(details(&bare, &[bare.clone()]), "Primary");
        bare.primary = false;
        assert_eq!(details(&bare, &[bare.clone()]), "");
    }

    #[test]
    fn a_rate_is_said_in_whole_hertz() {
        for (millihz, said) in [
            (60_000, "60 Hz"),
            (59_940, "60 Hz"),
            (143_998, "144 Hz"),
            (239_991, "240 Hz"),
            (119_880, "120 Hz"),
        ] {
            assert_eq!(rate(millihz), said);
        }
    }

    #[test]
    fn a_long_name_is_cut_and_keeps_its_start() {
        let fits = |words: &str| words.chars().count() <= 8;
        assert_eq!(shortened("Short".into(), fits), "Short");
        assert_eq!(shortened("A very long name".into(), fits), "A very…");
        assert_eq!(
            shortened("모니터모니터모니터".into(), fits),
            "모니터모니터모…"
        );
    }
}
