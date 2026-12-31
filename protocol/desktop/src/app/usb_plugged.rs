//! USB devices in the app: what is plugged in here ([`plugged::Watch`]), the question about a new wheel,
//! stick or tablet in the launcher and over a stream, and the list on the Control Center's page. Nothing
//! looks at the ports unless somebody would be asked or looks at the list.

use super::*;
use nightjar_desktop_media::usb::{self as ports, plugged};
use nightjar_desktop_ui::menu_style;
use nightjar_desktop_ui::ui::usb_devices::{
    self as cards, Act, Answer, Plugged, Press, Question, Stage, Stand,
};
use nightjar_policy::usb_devices::{self as table, Arrivals};
use plugged::Found;

/// How often a stream looks at what the PC made of its devices, while no question is up.
const LOOK: Duration = Duration::from_millis(250);

/// What the app knows about the devices plugged in here, in the launcher and through its streams.
pub(crate) struct Usb {
    began: Instant,
    waker: hosts::Waker,
    /// Started with the first look.
    watch: Option<plugged::Watch>,
    /// None until the ports were looked at.
    found: Option<Vec<Found>>,
    arrivals: Arrivals,
    /// The stream that plays, once it can take devices.
    stream: Option<InStream>,
    /// The PC of the last stream, until what came along with it once is forgotten.
    played: Option<u64>,
    next_look: Option<Instant>,
    /// A device the system is asked about before a stream (`Command::PrepareUsb`).
    preparing: Option<(String, Receiver<Result<(), String>>)>,
}

#[derive(Default)]
struct InStream {
    /// What was plugged in when it began. The launcher asks about that, not a game under way. None
    /// until the ports were looked at.
    there: Option<Vec<String>>,
    /// The attachments the player was told about.
    told: Vec<u32>,
}

impl Usb {
    pub(crate) fn new(waker: hosts::Waker) -> Self {
        Self {
            began: Instant::now(),
            waker,
            watch: None,
            found: None,
            arrivals: Arrivals::default(),
            stream: None,
            played: None,
            next_look: None,
            preparing: None,
        }
    }

    fn now_ms(&self) -> u64 {
        self.began.elapsed().as_millis() as u64
    }

    fn look(&mut self, on: bool) {
        if on || self.watch.is_some() {
            let waker = &self.waker;
            self.watch
                .get_or_insert_with(|| plugged::Watch::start(waker.clone()))
                .set_on(on);
        }
    }

    /// Takes in what the watcher found since the last time. Answers whether that was anything.
    fn news(&mut self) -> bool {
        let Some(found) = self.watch.as_ref().and_then(plugged::Watch::news) else {
            return false;
        };
        let now = self.now_ms();
        let keys: Vec<(&str, String)> = found
            .iter()
            .map(|f| (f.local.busid.as_str(), table::key(f.local.vid, f.local.pid)))
            .collect();
        self.arrivals
            .look(now, keys.iter().map(|(at, key)| (*at, key.as_str())));
        self.found = Some(found);
        true
    }

    /// What is plugged in here and comes along with a stream of `settings`, as far as somebody
    /// looked at the ports. `once`: the models that come along with this one stream only.
    pub(super) fn along(&self, settings: &config::Settings, once: &[String]) -> ports::Along {
        let auto: &[String] = if settings.usb_auto_forwarding {
            &settings.usb_auto
        } else {
            &[]
        };
        let devices = self.found.iter().flatten().filter(|found| {
            let key = table::key(found.local.vid, found.local.pid);
            let said = table::answers(&key, auto, once, &settings.usb_ignored);
            // One that waits for a step here would only hold up the launch.
            found.needs.is_none() && ((said.along && !said.keep) || said.once)
        });
        ports::Along {
            devices: devices
                .map(|found| ports::Coming {
                    busid: found.local.busid.clone(),
                    name: table::device(&found.facts).name,
                    asks: found.asks.is_some(),
                })
                .collect(),
            once: once.to_vec(),
        }
    }

    /// Whether a start waits for `host`: something plugged in here comes along, and the PC has not
    /// told yet whether it takes that before the game. The ports count until they were looked at.
    fn awaits(&self, host: &hosts::Host, settings: &config::Settings, once: &[String]) -> bool {
        let native = &host.native;
        let known = native.capabilities.as_ref();
        let (told, takes) = (known.is_some(), ports::takes_ahead(known));
        if !host.native_api() || told && !takes || !told && native.error.is_some() {
            return false;
        }
        match &self.found {
            None => true,
            Some(_) => !told && !self.along(settings, once).devices.is_empty(),
        }
    }

    fn plugged(&self) -> Option<Vec<Plugged>> {
        Some(self.found.as_ref()?.iter().map(plugged_in).collect())
    }
}

fn plugged_in(found: &Found) -> Plugged {
    let (vid, pid) = (found.local.vid, found.local.pid);
    let mut facts = found.facts.clone();
    facts.gamepad = ports::is_controller(vid, pid);
    Plugged {
        at: found.local.busid.clone(),
        vid,
        pid,
        known: table::device(&facts),
        needs: found.needs.clone(),
        asks: found.asks.clone(),
    }
}

/// The question over a stream, and what its Control Center lists.
#[derive(Default)]
pub(crate) struct OverStream {
    /// None until the ports were looked at.
    plugged: Option<Vec<Plugged>>,
    question: Option<Question>,
    /// Since when the question stands as it does.
    since: Option<Instant>,
    /// The button the next frame gives the focus.
    chosen: Option<Answer>,
    answer: Option<Answer>,
    /// Escape: it closes with nothing decided.
    dismissed: bool,
}

impl OverStream {
    pub(crate) fn asks(&self) -> bool {
        self.question.is_some()
    }

    /// Draws the question, if one is up.
    pub(crate) fn draw(&mut self, ctx: &egui::Context) {
        if let Some(question) = &self.question {
            let chosen = self.chosen.take();
            let answer = cards::question_over_stream(ctx, question, chosen);
            self.answer = answer.or(self.answer);
        }
    }

    /// The Control Center's page "USB devices".
    pub(crate) fn page(&self, ui: &mut egui::Ui, panel: &mut ports::Panel, focus_first: bool) {
        if let Some(error) = panel.take_opening_error() {
            panel.error = Some(error);
        }
        let mut lines = Vec::new();
        let mut shown = Vec::new();
        for device in self.plugged.iter().flatten() {
            let (stand, why) = panel.stand(&device.at);
            let answers = panel.answers(&device.key());
            if let Some(line) = cards::line(device, answers, stand, why.as_deref(), true) {
                lines.push(if panel.auto_enabled {
                    line
                } else {
                    line.never_along()
                });
                shown.push(device);
            }
        }
        if lines.is_empty() {
            menu_style::note(
                ui,
                match self.plugged {
                    None => tr("Looking for USB devices…"),
                    Some(_) => tr("No USB devices are plugged in here."),
                },
            );
        }
        if let Some((index, press)) = cards::panel_list(ui, &lines, focus_first) {
            let (at, kind) = (&shown[index].at, shown[index].known.kind);
            match press {
                Press::Act(Act::Use) => panel.use_on_pc(at, kind),
                Press::Act(Act::GiveBack) => panel.give_back(at),
                Press::Act(Act::Keep) => panel.keep_here(at, kind),
                Press::Along(on) => panel.bring_along(at, kind, on),
                Press::SetUp => {}
            }
        }
        // Devices usbipd-win still lends since Nightjar closed.
        use nightjar_desktop_ui::stream_overlay_widgets as widgets;
        let (left, giving_back) = panel.usbipd_left();
        if widgets::usb_leftover_notice(ui, left, giving_back) {
            panel.give_back_usbipd();
        }
        if let Some(error) = &panel.error {
            menu_style::problem(ui, error);
        }
        let (installed, removing) = panel.helper_installed();
        if installed && widgets::usb_helper(ui, removing) {
            panel.remove_helper();
        }
    }
}

impl App {
    /// The launcher's look at the ports. Answers whether something is new.
    pub(crate) fn usb_launcher_step(&mut self) -> bool {
        self.overlay.usb = OverStream::default();
        self.usb.stream = None;
        // A stream that comes back takes the same devices along again; the next one starts anew.
        if let Some(host) = self.usb.played
            && self.launcher_idle_for_question()
        {
            self.usb.played = None;
            self.launcher.usb.once.remove(&host);
        }
        let mut changed = self.usb.news();
        if let Some((at, answered)) = &self.usb.preparing
            && let Ok(result) = answered.try_recv()
        {
            self.launcher.usb_prepared(at, result);
            if let Some(watch) = &self.usb.watch {
                watch.look();
            }
            self.usb.preparing = None;
            changed = true;
        }
        changed
    }

    /// The PC a shortcut, Steam or the command line starts a game on, and its settings, while a model
    /// may come along with it.
    fn usb_start(&self) -> Option<(u64, config::Settings)> {
        let id = self.cli.as_ref().filter(|cli| cli.brings_usb())?.host;
        if !nightjar_desktop_ui::device::HAS_USB_DEVICES || self.launcher.tv {
            return None;
        }
        let launcher = &self.launcher;
        let network = launcher.network.kind(&launcher.profiles.home_wifi);
        let base = launcher.profiles.settings(&launcher.settings, network);
        let settings = self.hosts.get(id)?.record.settings(&base);
        let marked = settings.usb_auto_forwarding && !settings.usb_auto.is_empty();
        (marked || !launcher.usb.once(id).is_empty()).then_some((id, settings))
    }

    /// Whether that start waits to hear what the PC takes ([`Usb::awaits`]). The ports and the PC are
    /// asked at once, so that it seldom has to.
    pub(super) fn usb_awaited(&mut self) -> bool {
        let Some((id, settings)) = self.usb_start() else {
            return false;
        };
        self.usb.look(true);
        let once = self.launcher.usb.once(id);
        let Some(host) = self.hosts.get(id) else {
            return false;
        };
        let waits = self.usb.awaits(host, &settings, once);
        // Most often it is being asked already, as every PC that answers is.
        if waits && host.native.capabilities.is_none() {
            self.hosts.refresh_native(id, false);
        }
        waits
    }

    /// Asks in the launcher about a device that was just plugged in.
    pub(crate) fn usb_ask(&mut self, hosts: &nightjar_desktop_ui::hosts::Hosts) {
        // One that comes along goes to the PC before the launch, so it has to be known then.
        let watched = self.launcher.usb_shown()
            || self.launcher.usb_may_ask(hosts)
            || self.launcher.usb_comes_along(hosts)
            || self.usb_start().is_some();
        self.usb.look(watched);
        if !watched {
            return;
        }
        self.launcher.usb.plugged = self.usb.plugged();
        if !self.launcher_idle_for_question() {
            return;
        }
        let (now, arrivals) = (self.usb.now_ms(), &mut self.usb.arrivals);
        if let Some(at) = self.launcher.usb_ask(hosts, |at| arrivals.ready(now, at)) {
            arrivals.asked(&at);
        }
    }

    pub(super) fn look_at_usb(&self) {
        if let Some(watch) = &self.usb.watch {
            watch.look();
        }
    }

    /// Has the system allow the device at `at` before a stream needs it.
    pub(super) fn prepare_usb(&mut self, at: String) {
        let found = self.usb.found.iter().flatten();
        let Some(local) = found.map(|f| &f.local).find(|l| l.busid == at).cloned() else {
            return;
        };
        let (tell, answered) = std::sync::mpsc::channel();
        let waker = self.usb.waker.clone();
        let spawned = std::thread::Builder::new()
            .name("usb-prepare".into())
            .spawn(move || {
                let _ = tell.send(plugged::prepare(&local));
                waker();
            });
        match spawned {
            Ok(_) => self.usb.preparing = Some((at, answered)),
            Err(e) => {
                let why = trf("The device could not be opened: {}", &[&e]);
                self.launcher.usb_prepared(&at, Err(why));
            }
        }
    }

    /// A stream's look at its devices: tells what reached the PC, and asks about one that was just
    /// plugged in. Nothing happens in a stream whose PC takes no USB devices.
    pub(crate) fn usb_stream_step(&mut self) {
        let busy = self.overlay.pc_keyboard.visible
            || self.overlay.osc_editor.active
            || self.overlay.agent_banner_visible();
        let Some((s, _)) = self.streaming.as_mut() else {
            return;
        };
        let free = !busy
            && !s.menu_visible
            && !s.curtain_down()
            && s.is_focused()
            && !s.is_radial_wheel_open();
        let (usb, over) = (&mut self.usb, &mut self.overlay.usb);
        let Some(panel) = s.usb.as_mut() else {
            return;
        };
        let now = Instant::now();
        if !over.asks() && usb.next_look.is_some_and(|at| now < at) {
            return;
        }
        usb.next_look = Some(now + LOOK);
        let once = self.launcher.usb.once.entry(s.host_id).or_default();
        let first = usb.stream.is_none();
        if first {
            usb.played = Some(s.host_id);
            panel.bring_once(once.clone());
        } else {
            once.retain(|key| panel.answers(key).once);
        }
        let page = s.menu_visible && self.overlay.menu.page == stream_menu::Page::UsbDevices;
        let asks = self.launcher.settings.usb_ask && panel.auto_enabled && self.split.is_none();
        usb.look(asks || page || over.asks());
        let news = usb.news();
        over.plugged = usb.plugged();
        let locals = || usb.found.iter().flatten().map(|found| &found.local);
        if news || first {
            panel.found(locals().cloned().collect());
        }
        let stream = usb.stream.get_or_insert_default();
        match &mut stream.there {
            there @ None if usb.found.is_some() => {
                *there = Some(locals().map(|local| local.busid.clone()).collect());
            }
            Some(there) if news => there.retain(|at| locals().any(|local| local.busid == *at)),
            _ => {}
        }
        let mut says = Vec::new();
        let attachments = panel.attachments();
        let on_pc = attachments
            .iter()
            .filter(|a| a.phase == nightjar_core::usb::Phase::Attached);
        for attachment in on_pc {
            if !stream.told.contains(&attachment.request_id) {
                stream.told.push(attachment.request_id);
                let known = over
                    .plugged
                    .iter()
                    .flatten()
                    .find(|d| d.at == attachment.busid);
                let name = known.map_or(&attachment.name, |device| &device.known.name);
                says.push(trf("{} is on the PC", &[name]));
            }
        }
        let was_asking = over.asks();
        if let Some(question) = &mut over.question {
            let (at, kind) = (question.device.at.clone(), question.device.known.kind);
            let (key, devices) = (question.device.key(), over.plugged.iter().flatten());
            let mut close = s.menu_visible
                || std::mem::take(&mut over.dismissed)
                || !devices.into_iter().any(|d| d.at == at && d.key() == key);
            match over.answer.take() {
                Some(Answer::Yes) => {
                    panel.use_on_pc(&at, kind);
                    question.stage = Stage::Working;
                    over.since = Some(now);
                }
                Some(Answer::No) => {
                    panel.keep_here(&at, kind);
                    close = true;
                }
                None => {}
            }
            if question.stage == Stage::Working {
                match panel.stand(&at) {
                    (Stand::OnPc, _) => close = true,
                    (Stand::Waiting, why) => {
                        says.extend(why);
                        close = true;
                    }
                    (Stand::Failed, why) => {
                        question.stage = Stage::Failed(why.unwrap_or_default());
                        over.since = Some(now);
                    }
                    (Stand::Here | Stand::OnItsWay, _) => {}
                }
            }
            let up = over.since.map_or(Duration::ZERO, |since| now - since);
            if close || up >= Duration::from_millis(table::CARD_IN_STREAM_MS) {
                // From the Control Center the list is what the question was about.
                if s.menu_visible {
                    self.overlay.menu.show_usb(&self.gui.ctx);
                }
                over.question = None;
            }
            s.needs_redraw = true;
        } else if asks && free {
            let there = stream.there.as_deref().unwrap_or_default();
            let now_ms = usb.began.elapsed().as_millis() as u64;
            let new = over.plugged.iter().flatten().find(|device| {
                table::asks(device.known.way, panel.answers(&device.key()), true, true)
                    && !there.contains(&device.at)
                    && usb.arrivals.ready(now_ms, &device.at)
                    && panel.stand(&device.at).0 == Stand::Here
            });
            if let Some(device) = new.cloned() {
                usb.arrivals.asked(&device.at);
                over.question = Some(Question {
                    device,
                    host: s.host_id,
                    pc: s.facts.host_name.clone(),
                    stage: Stage::Ask,
                    once: false,
                });
                (over.since, over.answer, over.dismissed) = (Some(now), None, false);
            }
        }
        if over.asks() != was_asking {
            over.chosen = None;
            s.set_question_open(self.window, over.asks());
            s.needs_redraw = true;
        }
        for said in says {
            s.show_toast(said);
        }
    }

    /// An event while the question is up over the stream. The mouse, a finger and the keyboard answer
    /// it; Tab or an arrow first chooses a button, so that a key held for the game presses none, and
    /// Escape leaves it open for later. Controllers play on. Returns whether the question took it.
    pub(super) fn usb_question_event(&mut self, event: &SDL_Event, kind: SDL_EventType) -> bool {
        if !self.overlay.usb.asks() {
            return false;
        }
        if !matches!(
            kind,
            SDL_EVENT_MOUSE_MOTION
                | SDL_EVENT_MOUSE_BUTTON_DOWN
                | SDL_EVENT_MOUSE_BUTTON_UP
                | SDL_EVENT_MOUSE_WHEEL
                | SDL_EVENT_FINGER_DOWN
                | SDL_EVENT_FINGER_MOTION
                | SDL_EVENT_FINGER_UP
                | SDL_EVENT_FINGER_CANCELED
                | SDL_EVENT_KEY_DOWN
                | SDL_EVENT_KEY_UP
                | SDL_EVENT_TEXT_INPUT
        ) {
            return false;
        }
        let over = &mut self.overlay.usb;
        let key = if kind == SDL_EVENT_KEY_DOWN {
            // SAFETY: a key event's member, read for a key event only.
            Some(unsafe { event.key.scancode })
        } else {
            None
        };
        let nothing_chosen = self.gui.ctx.memory(|m| m.focused().is_none());
        match key {
            Some(SDL_SCANCODE_ESCAPE) => over.dismissed = true,
            Some(
                SDL_SCANCODE_TAB | SDL_SCANCODE_LEFT | SDL_SCANCODE_RIGHT | SDL_SCANCODE_UP
                | SDL_SCANCODE_DOWN,
            ) if nothing_chosen => over.chosen = Some(Answer::Yes),
            _ => {
                self.gui.handle(event, Scale::of(self.window));
            }
        }
        if let Some((s, _)) = self.streaming.as_mut() {
            s.needs_redraw = true;
        }
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn found(at: &str, vid: u16, pid: u16, name: &str) -> Found {
        Found {
            local: ports::Local {
                busid: at.into(),
                vid,
                pid,
                name: name.into(),
                blocked: None,
                kernel: false,
                usbipd: ports::UsbipdOffer::None,
            },
            facts: table::Facts {
                vid,
                pid,
                name: name.into(),
                interfaces: vec![(3, 0, 0)],
                ..Default::default()
            },
            needs: None,
            asks: None,
        }
    }

    /// Nobody without a marked, plugged-in device waits, nor does a start on a PC that takes none.
    #[test]
    fn a_start_from_a_shortcut_waits_only_for_a_pc_that_has_not_told_what_it_takes() {
        use crate::hosts::tests::{info_lands, native_caps, native_info, native_lands};
        use nightjar_core::http::native_api::usb::{UsbHost, UsbHostState};
        let usb_caps = |version, state| {
            let mut caps = native_caps(&["usb"], false);
            caps.files.usb = true;
            caps.capabilities.usb = Some(UsbHost { version, state });
            caps
        };
        let answered = |info| {
            let record = crate::hosts::tests::paired_record("uid");
            let mut hosts =
                hosts::Hosts::without_discovery(vec![record], std::sync::Arc::new(|| {}));
            let id = hosts.list[0].id;
            info_lands(&mut hosts, id, info);
            hosts
        };
        let marked = config::Settings {
            usb_auto: vec!["046d:c24f".into()],
            ..Default::default()
        };
        let mut usb = Usb::new(std::sync::Arc::new(|| {}));
        let mut hosts = answered(native_info());
        let id = hosts.list[0].id;
        assert!(
            usb.awaits(&hosts.list[0], &marked, &[]),
            "the ports are read"
        );
        usb.found = Some(vec![found("1-3", 0x044f, 0xb10a, "T.16000M")]);
        assert!(
            !usb.awaits(&hosts.list[0], &marked, &[]),
            "it is not plugged in"
        );
        usb.found = Some(vec![found("1-2", 0x046d, 0xc24f, "G29")]);
        assert!(usb.awaits(&hosts.list[0], &marked, &[]));
        assert!(
            !usb.awaits(&hosts.list[0], &Default::default(), &[]),
            "it is not marked"
        );
        hosts.list[0].native.error = Some("no answer".into());
        assert!(!usb.awaits(&hosts.list[0], &marked, &[]), "it did not tell");
        hosts.list[0].native.error = None;

        // The PC has told: the wheel is what the launch brings.
        native_lands(&mut hosts, id, usb_caps(3, UsbHostState::Ready));
        assert!(!usb.awaits(&hosts.list[0], &marked, &[]));
        assert_eq!(usb.along(&marked, &[]).devices[0].busid, "1-2");
        usb.found = None;
        assert!(
            usb.awaits(&hosts.list[0], &marked, &[]),
            "the ports are read"
        );

        // Nothing goes there before the game, so nothing waits, not even for the ports.
        for caps in [
            usb_caps(2, UsbHostState::Ready),
            usb_caps(3, UsbHostState::NeedsSetup),
            native_caps(&[], false),
        ] {
            let mut hosts = answered(native_info());
            let id = hosts.list[0].id;
            native_lands(&mut hosts, id, caps);
            assert!(!usb.awaits(&hosts.list[0], &marked, &[]));
        }
        let mut old = native_info();
        old.capabilities = nightjar_core::http::HostCapabilities::UNKNOWN;
        assert!(!usb.awaits(&answered(old).list[0], &marked, &[]));
    }

    /// The launch waits for what is plugged in, comes along and can go; nothing else is worth a wait.
    #[test]
    fn a_launch_brings_only_what_is_plugged_in_and_may_come_along() {
        let mut usb = Usb::new(std::sync::Arc::new(|| {}));
        let settings = config::Settings {
            usb_auto: vec!["046d:c24f".into(), "044f:b10a".into(), "346e:0006".into()],
            usb_ignored: vec!["044f:b10a".into()],
            ..Default::default()
        };
        assert_eq!(usb.along(&settings, &[]).devices, [], "nobody looked yet");

        let mut base = found("1-4", 0x346e, 0x0006, "R5 Base");
        base.needs = Some("A udev rule is missing.".into());
        let mut key = found("1-5", 0x1050, 0x0407, "YubiKey");
        key.asks = Some("Linux asks for your password each time.".into());
        usb.found = Some(vec![
            found("1-2", 0x046d, 0xc24f, "G29"),
            found("1-3", 0x044f, 0xb10a, "T.16000M"),
            base,
            key,
        ]);
        let ports = |along: &ports::Along| -> Vec<(String, bool)> {
            along
                .devices
                .iter()
                .map(|d| (d.busid.clone(), d.asks))
                .collect()
        };
        let along = usb.along(&settings, &[]);
        assert_eq!(ports(&along), [("1-2".to_owned(), false)]);
        assert_eq!(along.devices[0].name, "Logitech G29");

        let once = ["1050:0407".to_owned()];
        let along = usb.along(&settings, &once);
        assert_eq!(
            ports(&along),
            [("1-2".to_owned(), false), ("1-5".to_owned(), true)]
        );
        assert_eq!(along.once, once);

        // "Automatic USB forwarding" off keeps the marked ones here, not what was chosen just now.
        let off = config::Settings {
            usb_auto_forwarding: false,
            ..settings
        };
        assert_eq!(ports(&usb.along(&off, &once)), [("1-5".to_owned(), true)]);
    }
}
