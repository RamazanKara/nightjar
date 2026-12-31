//! The PCs page: a card per PC with its state and its one action, then where the search stands. What
//! a PC offers and the words for its state live here, for every page that shows a PC.

use super::first_run::first_run_of;
use super::*;
use nightjar_policy::away::{Advice, Readiness};
use nightjar_policy::internet_path::InternetPath;

pub(super) mod card;
mod clips;
pub(super) use card::{action_button, action_width};
pub use clips::{DvrClipSource, DvrClips};
pub(super) use clips::{format_clip_duration, format_clip_timestamp};

/// A manual retry remains associated with the selected PC through discovery and
/// reordering. A manually entered address may learn its unique ID on first contact.
pub(super) struct Recheck {
    id: u64,
    uid: String,
    result: Option<(Reach, f64)>,
}

impl Launcher {
    /// Called only when the desktop has actually scheduled an offline retry.
    /// A fast refusal can arrive before any frame has drawn Checking….
    pub fn pc_recheck_started(&mut self, id: u64, uid: &str) {
        self.pc_rechecks.retain(|check| check.id != id);
        self.pc_rechecks.push(Recheck {
            id,
            uid: uid.to_owned(),
            result: None,
        });
    }

    pub(super) fn update_pc_rechecks(&mut self, ctx: &egui::Context, hosts: &Hosts) {
        if self.pc_rechecks.is_empty() {
            return;
        }
        let now = ctx.input(|i| i.time);
        self.pc_rechecks.retain_mut(|check| {
            let Some(host) = hosts.get(check.id) else {
                return false;
            };
            if !check.uid.is_empty() && check.uid != host.record.unique_id {
                return false;
            }
            if host.checking || host.reach == Reach::Unknown {
                return check.result.is_none();
            }
            let (answer, until) = *check.result.get_or_insert_with(|| {
                check.uid.clone_from(&host.record.unique_id);
                (host.reach, now + 5.0)
            });
            if host.reach != answer || now >= until {
                return false;
            }
            ctx.request_repaint_after(std::time::Duration::from_secs_f64(until - now));
            true
        });
    }

    pub(super) fn draw_pc_recheck(&self, ctx: &egui::Context, hosts: &Hosts) {
        let latest = self
            .pc_rechecks
            .iter()
            .filter_map(|c| c.result.map(|(answer, until)| (c.id, answer, until)))
            .max_by(|a, b| a.2.total_cmp(&b.2));
        if let Some((id, answer, _)) = latest
            && let Some(host) = hosts.get(id)
        {
            let name = short_device_name(host.display_name());
            let message = if answer == Reach::Offline {
                trf("{} is still offline.", &[&name])
            } else {
                trf("{} is online.", &[&name])
            };
            Self::paint_toast(ctx, &message, 1.0);
        }
    }

    pub(super) fn pc_status<'a>(&self, id: u64, line: &'a PcLine) -> &'a str {
        if matches!(line, PcLine::Offline)
            && self
                .pc_rechecks
                .iter()
                .any(|c| c.id == id && c.result.is_some())
        {
            tr("Still offline")
        } else {
            line.words()
        }
    }
}

/// The one thing a PC's card offers. Selecting the card itself does what it always did
/// ([`host_clicked`]), so a quick resume or a look at an asleep PC's covers stays a click away.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Hash)]
pub(super) enum PcAction {
    Resume(i32),
    Open,
    Wake,
    TryAgain,
    Pair,
    PairAgain,
}

impl Launcher {
    pub(super) fn pc_action(&self, host: &Host) -> PcAction {
        match (host.reach, host.paired()) {
            (Reach::Offline, _) if replaced(host) => PcAction::PairAgain,
            (Reach::Offline, _) if self.can_wake(host) => PcAction::Wake,
            (Reach::Offline, _) => PcAction::TryAgain,
            (Reach::Unknown, false) => PcAction::TryAgain,
            (Reach::Online, false) => PcAction::Pair,
            (_, true) => running_entry(host).map_or(PcAction::Open, |app| PcAction::Resume(app.id)),
        }
    }
}

impl PcAction {
    pub(super) fn checking(self, host: &Host) -> bool {
        self == Self::TryAgain && host.checking
    }

    pub(super) fn words(self) -> &'static str {
        match self {
            Self::Resume(_) => tr("Resume"),
            Self::Open => tr("Open"),
            Self::Wake => tr("Wake up"),
            Self::TryAgain => tr("Try again"),
            Self::Pair => tr("Pair"),
            Self::PairAgain => tr("Pair again"),
        }
    }

    pub(super) fn icon(self) -> Option<Icon> {
        match self {
            Self::Resume(_) => Some(Icon::Play),
            Self::Wake => Some(Icon::Power),
            Self::TryAgain => Some(Icon::Refresh),
            Self::Open | Self::Pair | Self::PairAgain => None,
        }
    }

    pub(super) fn command(self, id: u64) -> Command {
        match self {
            Self::Resume(app) => Command::Launch {
                host: id,
                app,
                resume: true,
            },
            Self::Open => Command::OpenApps(id),
            Self::Wake => Command::Wake(id),
            Self::TryAgain => Command::Refresh(id),
            Self::Pair => Command::Pair(id),
            Self::PairAgain => Command::PairAgain(id),
        }
    }
}

/// The line under a PC's name.
#[derive(Clone, PartialEq, Eq, Debug)]
pub(super) enum PcLine {
    Running(String),
    Online,
    /// Online through the internet rather than the local network: the words name the path.
    Away(String),
    Offline,
    /// Offline as far as its own addresses go, and still being looked for over the internet.
    Looking,
    NotPaired,
    Checking,
}

pub(super) fn pc_line_of(host: &Host) -> PcLine {
    match (host.reach, host.paired()) {
        (Reach::Offline, _) if host.checking => PcLine::Checking,
        (Reach::Offline, _) if host.away_advice == Some(Advice::Looking) => PcLine::Looking,
        (Reach::Offline, _) => PcLine::Offline,
        (Reach::Unknown, _) => PcLine::Checking,
        (Reach::Online, false) => PcLine::NotPaired,
        (Reach::Online, true) => match host.running_app() {
            Some(_) => PcLine::Running(at_sentence_start(&running_name(host))),
            None => match host.path() {
                Some(path) if path != InternetPath::Lan => {
                    PcLine::Away(trf("Online · {}", &[&tr(path_words(path))]))
                }
                _ => PcLine::Online,
            },
        },
    }
}

/// Whether something else answers where a known PC was: that PC with a new installation, or another
/// one, here or on a network that uses the same addresses.
pub(super) fn replaced(host: &Host) -> bool {
    host.reach == Reach::Offline
        && !host.checking
        && (host.paired() || !host.record.unique_id.is_empty())
        && host.error.as_deref() == Some(crate::hosts::ANOTHER_PC_ANSWERS)
}

/// What to do about a PC that cannot be reached from the network this device is on.
fn away_advice_words(advice: Advice) -> &'static str {
    match advice {
        Advice::SetUpAtHome => tr(
            "This device isn’t on this PC’s network, and the PC isn’t set up for playing away from home yet. Once you’re home, open Play away from home for this PC in Nightjar.",
        ),
        Advice::CheckVpn => tr(
            "This device isn’t on this PC’s network. If you use a VPN such as Tailscale, turn it on here and check that it’s running on the PC.",
        ),
        Advice::TurnOnHere => tr(
            "This device isn’t on this PC’s network. Turn on Play over the internet in Nightjar’s settings to reach it from here.",
        ),
        Advice::PcSilent => tr(
            "The PC didn’t answer over the internet. It may be off, asleep or without internet. Wake it or have it turned on, then check again.",
        ),
        Advice::NetworkBlocks => tr(
            "No direct connection to the PC is possible from this network. Try another network or a phone’s hotspot, or use a VPN such as Tailscale.",
        ),
        Advice::Looking => tr(
            "This device isn’t on this PC’s network, so Nightjar is looking for the PC over the internet. This can take a minute or two.",
        ),
    }
}

/// Whether a PC is set up for playing away from home, and the step that is left if not.
pub(super) fn away_readiness_words(readiness: Readiness) -> &'static str {
    match readiness {
        Readiness::Ready => tr(
            "Ready to play away from home: Nightjar reaches this PC over the internet by itself while the PC is on. Try it once from another network before you need it.",
        ),
        Readiness::TurnOnHere => tr(
            "This PC can be reached over the internet, but that’s off on this device. Turn on Play over the internet in Nightjar’s settings.",
        ),
        Readiness::TurnOnPc => tr(
            "One step is left on the PC: turn on Play over the internet in its web UI, under Settings › Network, and restart its streaming app. Then open Nightjar once at home.",
        ),
        Readiness::ConnectAtHome => tr(
            "Almost ready: open Nightjar once on your home network while the PC is on. After that, this device can reach the PC from other networks.",
        ),
        Readiness::NotOffered => tr(
            "This PC’s streaming app doesn’t offer Play over the internet. To play away from home, use a VPN such as Tailscale on the PC and on this device.",
        ),
        Readiness::AddressChosen => tr(
            "Not ready yet: Nightjar only tries the address you chose for this PC, and that one works only at home. Set Connection address to Automatic.",
        ),
    }
}

/// PC cards and menus give a next step. The worker's exact error belongs in View details.
pub(super) fn offline_guidance(host: &Host) -> Option<&'static str> {
    (host.reach == Reach::Offline && !host.checking).then(|| {
        if replaced(host) {
            tr("This PC was set up again, or another PC has its address.")
        } else if host.paired() {
            host.away_advice.map_or(
                tr("Check that the PC is awake, connected and running its streaming app."),
                away_advice_words,
            )
        } else {
            tr("Check the PC’s address and make sure its streaming app is running.")
        }
    })
}

/// Selecting the body of a paired PC still opens its saved library during a check.
pub(super) fn card_checking(host: &Host) -> bool {
    !host.paired() && host.reach != Reach::Online && host.checking
}

/// The words for a path to a PC (`nightjar_core::internet`), to translate where shown.
pub(super) fn path_words(path: InternetPath) -> &'static str {
    match path {
        InternetPath::Lan => en("Local network"),
        InternetPath::Ipv6 => en("Internet (IPv6)"),
        InternetPath::MappedIpv4 => en("Internet (forwarded port)"),
        InternetPath::Punched => en("Internet (direct path)"),
        InternetPath::Tailscale => "Tailscale",
        InternetPath::ZeroTier => "ZeroTier",
    }
}

impl PcLine {
    pub(super) fn words(&self) -> &str {
        match self {
            Self::Running(game) => game,
            Self::Away(words) => words,
            Self::Online => tr("Online"),
            Self::Offline => tr("Offline"),
            Self::Looking => tr("Offline · Looking over the internet…"),
            Self::NotPaired => tr("Not paired"),
            Self::Checking => tr("Checking…"),
        }
    }
}

/// The game a PC's card shows the cover of: the one that runs there. The id its cover is kept
/// under is the library's, or the PC's own until the library is here.
pub(super) fn card_game(host: &Host) -> Option<i32> {
    if host.reach == Reach::Offline || !host.paired() {
        return None;
    }
    let running = host.running_app()?;
    Some(running_entry(host).map_or(running, |app| app.id))
}

impl Launcher {
    pub fn saved_device_visibility(&mut self, keys: std::collections::BTreeSet<String>) {
        if !self.show_hidden_devices && keys.len() > self.hidden_devices.len() {
            self.restore_key = Some("show-hidden-devices".into());
        }
        self.hidden_devices = keys;
    }

    /// The hidden devices with `key` hidden or shown, to save before [`Self::saved_device_visibility`].
    pub fn device_visibility(
        &self,
        key: String,
        hidden: bool,
    ) -> std::collections::BTreeSet<String> {
        let mut keys = self.hidden_devices.clone();
        if hidden {
            keys.insert(key);
        } else {
            keys.remove(&key);
        }
        keys
    }

    pub(super) fn hidden_count(&self, hosts: &Hosts) -> usize {
        if self.hidden_devices.is_empty() {
            return 0;
        }
        hosts.list.iter().filter(|h| !self.in_library(h)).count()
    }

    pub(super) fn in_library(&self, host: &Host) -> bool {
        !self.hidden_devices.contains(&host.record.unique_id)
    }

    pub fn library_sources<'a>(&self, hosts: &'a Hosts) -> Vec<Source<'a>> {
        // An explicitly opened PC can still be browsed from Show hidden.
        hosts.list.iter().filter_map(|host| {
            let explicit = matches!(self.screen, Screen::Apps(id) | Screen::Game {host: id, ..} if id == host.id);
            let resume_only = !explicit && !self.in_library(host);
            if resume_only {
                let running = host.info.as_ref().is_some_and(|info| {
                    info.current_game != 0 || info.current_game_uuid.as_deref().is_some_and(|id| !id.is_empty())
                });
                if host.reach != Reach::Online || !host.paired()
                    || !(running || host.native.session.as_ref().is_some_and(console::live)
                        || host.native.library_running())
                {
                    return None;
                }
            }
            Some(Source { resume_only, ..Source::of(host) })
        }).collect()
    }

    pub(super) fn visibility_toggle(&self) -> (Icon, &'static str) {
        if self.show_hidden_devices {
            (Icon::EyeOff, tr("Show fewer"))
        } else {
            (Icon::Eye, tr("Show hidden"))
        }
    }

    pub(super) fn visible_devices<'a>(&self, hosts: &'a Hosts) -> Vec<&'a Host> {
        hosts
            .list
            .iter()
            .filter(|h| self.show_hidden_devices || self.in_library(h))
            .collect()
    }

    pub(super) fn device_status(&self, host: &Host, status: &str) -> String {
        if self.in_library(host) {
            status.to_owned()
        } else {
            format!("{} · {status}", tr("Hidden"))
        }
    }

    pub(super) fn hosts(&mut self, ui: &mut Ui, view: &View<'_>, commands: &mut Vec<Command>) {
        let hidden = self.hidden_count(view.hosts);
        if hidden == 0 {
            self.show_hidden_devices = false;
        }
        if let Some(state) = first_run_of(view.hosts) {
            crate::theme::plugin::original_in(ui, |ui| self.first_run(ui, view, state, commands));
            return;
        }
        if self.found_shown
            && self.restore_key.is_none()
            && self
                .focused_key
                .as_deref()
                .is_some_and(|key| key.starts_with("host:"))
        {
            self.restore_key.clone_from(&self.focused_key);
        }
        self.found_shown = false;
        let (columns, width) = card::grid(ui.available_width());
        if hidden > 0 {
            let (icon, label) = self.visibility_toggle();
            let toggle = widgets::button_with(
                ui,
                None,
                Some(icon),
                label,
                Some(hidden),
                Tone::Quiet,
                Size::CONTROL,
            );
            self.focus_item(
                &toggle,
                "show-hidden-devices",
                hidden == view.hosts.list.len(),
            );
            if toggle.clicked() {
                self.show_hidden_devices = !self.show_hidden_devices;
            }
        }
        let visible = self.visible_devices(view.hosts);
        for (row, chunk) in visible.chunks(columns).enumerate() {
            let heads: Vec<card::Head> = chunk
                .iter()
                .map(|host| {
                    let line = pc_line_of(host);
                    let status = self.device_status(host, self.card_status(host, &line));
                    card::Head::new(ui, host, line, &status, None, width)
                })
                .collect();
            let (band, _) = ui.allocate_exact_size(
                vec2(ui.available_width(), card::height(&heads)),
                Sense::hover(),
            );
            // iPhone Duo held sideways: a card at each side of the fold, none across it.
            let halves = (columns == 2)
                .then(|| super::safe_area::duo_columns(ui.ctx(), band.left(), band.right()))
                .flatten();
            for (i, (host, head)) in chunk.iter().zip(&heads).enumerate() {
                let slot = match halves {
                    Some(halves) => Rect::from_x_y_ranges(halves[i], band.y_range()),
                    None => Rect::from_min_size(
                        band.min + vec2(i as f32 * (width + CARD_GAP), 0.0),
                        vec2(width, band.height()),
                    ),
                };
                self.pc_card(ui, view, host, head, slot, row == 0 && i == 0, commands);
            }
            ui.add_space(CARD_GAP - ui.spacing().item_spacing.y);
        }
        if let [host] = visible.as_slice()
            && host.reach == Reach::Offline
            && !host.paired()
            && !replaced(host)
        {
            ui.horizontal_wrapped(|ui| {
                ui.spacing_mut().item_spacing.x = crate::theme::plugin_metrics::gap(space::S);
                let advice =
                    tr("Check the PC’s address and make sure its streaming app is running.");
                ui.label(RichText::new(advice).color(ON_SURFACE_VARIANT));
                let details = link_button(ui, "View details");
                self.focus_item(&details, "pc-details", false);
                if clicked_for(&details, (host.id, &host.record.unique_id)) {
                    self.open(Screen::HostDetails(host.id));
                }
            });
        }
        // A short list may not be all of them: say whether the search goes on (or offer it again
        // when it could not start) and where help is.
        if visible.len() <= columns {
            ui.horizontal_wrapped(|ui| {
                ui.spacing_mut().item_spacing.x = crate::theme::plugin_metrics::gap(space::S);
                let words = if view.hosts.discovering {
                    tr("Looking for other PCs on this network")
                } else {
                    tr("Can’t search this network for PCs")
                };
                ui.label(RichText::new(words).color(ON_SURFACE_VARIANT));
                ui.label(RichText::new("·").color(OUTLINE));
                if !view.hosts.discovering {
                    let again = link_button(ui, "Search again");
                    self.focus_item(&again, "pcs-search-again", false);
                    if again.clicked() {
                        commands.push(Command::SearchAgain);
                    }
                    ui.label(RichText::new("·").color(OUTLINE));
                }
                let help = how_to_connect(ui, commands);
                self.focus_item(&help, "how-to-connect", false);
            });
        }
        ui.add_space(crate::theme::plugin_metrics::gap(space::L));
    }

    /// [`Self::pc_status`], or what became of a PC that another one stands in for.
    fn card_status<'a>(&self, host: &Host, line: &'a PcLine) -> &'a str {
        let why = offline_guidance(host).filter(|_| replaced(host));
        why.unwrap_or_else(|| self.pc_status(host.id, line))
    }

    #[allow(clippy::too_many_arguments)]
    fn pc_card(
        &mut self,
        ui: &mut Ui,
        view: &View<'_>,
        host: &Host,
        head: &card::Head,
        slot: Rect,
        first: bool,
        commands: &mut Vec<Command>,
    ) {
        let line = pc_line_of(host);
        let status = self.card_status(host, &line);
        let replaced = replaced(host);
        let action = self.pc_action(host);
        let checking = action.checking(host);
        let name = host.display_name();
        // Clicking the card itself does what it always did; only its action and More take focus.
        let clickable = !card_checking(host);
        let sense = if clickable {
            Sense::CLICK
        } else {
            Sense::hover()
        };
        let card = ui.interact(slot, Id::unique(("pc-card", host.id)), sense);
        let said = format!("{name}, {status}");
        card.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, clickable, said.clone()));
        // The game's cover is asked for although no page of it is open; its list comes first when
        // nothing asked for that yet.
        if let Some(app) = card_game(host) {
            request_cover_unseen(ui, view, host.id, app as u32, commands);
            if host.reach == Reach::Online && matches!(host.apps, Apps::NotLoaded) {
                commands.push(Command::LoadApps(host.id));
            }
        }
        if ui.is_rect_visible(slot) {
            // Over its action the card is still pointed at.
            let hovered = card.contains_pointer() && ui.is_enabled();
            let lift = (hovered, card.is_pointer_button_down_on());
            card::paint(ui, slot, host, head, lift);
        }
        // Why an offline PC did not answer, with its next step, where the card has no room for it.
        let why = offline_guidance(host).filter(|_| !replaced);
        if head.cut() || why.is_some() {
            let _ = card.clone().on_hover_text(match why {
                Some(why) => format!("{said}\n{why}"),
                None => said.clone(),
            });
        }
        let foot = card::Foot::of(slot);
        let action_id = Id::unique(("pc-action", host.id));
        // Remove always has its place beside Pair again.
        let remove_w = if replaced {
            foot.more.left() - foot.settings.left()
        } else {
            0.0
        };
        let mut end = foot.start.x + action_width(ui, action, foot.room() - remove_w);
        let action_response = action_button(
            ui,
            Rect::from_min_max(foot.start, pos2(end, foot.more.bottom())),
            action_id,
            action,
            &format!("{}, {name}, {status}", action.words()),
            checking,
        );
        // Focus on any of the card's controls brings the whole card into view, clear of the chrome.
        let whole = |control: &Response| {
            let mut whole = control.clone();
            whole.rect = slot;
            whole
        };
        // The card's options also open from its smaller buttons, as the hint beside them says.
        let mut asked = None;
        let key = format!("host:{}", host.id);
        self.focus_item(&whole(&action_response), &key, first);
        if let Some(version) = host.update_offer() {
            let at = pos2(
                end + crate::theme::plugin_metrics::gap(space::S),
                foot.start.y,
            );
            let room =
                foot.more.left() - crate::theme::plugin_metrics::gap(space::S) - remove_w - at.x;
            if let Some((right, menu)) = self.pc_update_button(ui, host, version, at, room, &whole)
            {
                (end, asked) = (right, menu);
            }
        }
        // An update keeps priority on a narrow card: its menu always leads to the settings too.
        if (host.paired() || replaced)
            && end + crate::theme::plugin_metrics::gap(space::S) <= foot.settings.left()
        {
            let (key, icon, label) = if replaced {
                ("remove", Icon::Trash, tr("Remove PC"))
            } else {
                ("settings", Icon::Sliders, tr("Customize for this PC"))
            };
            let settings = quiet_icon(ui, foot.settings, action_id.with(key), icon, label, true);
            settings.widget_info(|| {
                egui::WidgetInfo::labeled(egui::Role::Button, true, format!("{label}, {name}"))
            });
            let key = format!("pc-{key}:{}", host.id);
            self.focus_item(&whole(&settings), &key, false);
            asked = asked.or_else(|| menu_request_going(ui, &settings, None, label));
            if clicked_for(&settings, (host.id, &host.record.unique_id, replaced)) {
                if replaced {
                    self.focused_key = Some(key);
                    self.dialog = Dialog::ConfirmRemove {
                        host: host.id,
                        name: name.to_owned(),
                    };
                    self.focus_dialog = true;
                } else {
                    commands.push(Command::HostSettings(host.id));
                }
            }
        }
        let options = tr("Options");
        let more = quiet_icon(
            ui,
            foot.more,
            action_id.with("options"),
            Icon::Dots,
            options,
            true,
        );
        more.widget_info(|| {
            egui::WidgetInfo::labeled(egui::Role::Button, true, format!("{options}, {name}"))
        });
        self.focus_item(&whole(&more), &format!("options:{}", host.id), false);
        if clicked_for(&action_response, (action, checking, running_target(host))) && !checking {
            commands.push(action.command(host.id));
        } else if pc_card_clicked(&card, host, self.settings.quick_resume) {
            host_clicked(host, self.settings.quick_resume, commands);
        }
        let anchor = menu_request(ui, &card, Some(&more))
            .or_else(|| menu_request(ui, &action_response, None))
            .or(asked);
        if action_response.has_focus() {
            hint_here(ui.ctx(), action.words());
        }
        if let Some(anchor) = anchor {
            let beside_card = if matches!(anchor, Anchor::Beside(_)) {
                Anchor::Beside(slot)
            } else {
                anchor
            };
            self.open_menu(Dialog::HostOptions { host: host.id }, beside_card, key);
        }
    }

    /// Updates the streaming app on a PC that offers it: in words where `room` lets it, else as an
    /// icon. Says where the button ends and where the card's options open if they were asked for on it,
    /// or nothing when there is no room for one.
    fn pc_update_button(
        &mut self,
        ui: &mut Ui,
        host: &Host,
        version: &str,
        at: Pos2,
        room: f32,
        whole: &impl Fn(&Response) -> Response,
    ) -> Option<(f32, Option<Anchor>)> {
        let words = trf("Update to {}", &[&version]);
        let said = trf(
            "Update the streaming app on {} to {}?",
            &[&host.display_name(), &version],
        );
        let look =
            |words| Face::new(Some(Icon::Download), words, Tone::Quiet, Size::CONTROL).said(&said);
        let face = [words.as_str(), ""]
            .map(look)
            .into_iter()
            .find(|face| face.width(ui) <= room)?;
        let rect = Rect::from_min_size(at, vec2(face.width(ui), Size::CONTROL.height));
        let id = Id::unique(("pc-action", host.id)).with("update-host");
        let update = button_in(ui, rect, id, face, true).on_hover_text(&said);
        let key = format!("update:{}", host.id);
        self.focus_item(&whole(&update), &key, false);
        let asked = menu_request_going(ui, &update, None, tr("Update host"));
        if update.clicked() {
            self.focused_key = Some(key);
            self.dialog = Dialog::ConfirmUpdate {
                host: host.id,
                name: host.display_name().to_owned(),
                version: version.to_owned(),
            };
            self.focus_dialog = true;
        }
        Some((rect.right(), asked))
    }
}
