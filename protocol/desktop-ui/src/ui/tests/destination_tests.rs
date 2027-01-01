//! Home routes, revocation and attachment tests using only the offline launcher fixture.

use super::*;
use nightjar_policy::workstation::{
    catalog::Error,
    panel::{Action, State as PanelState, View as PanelView, WorkspaceUi},
};

fn offer(pc: &mut Host, view: bool) {
    let native: nightjar_policy::http::NativeCapabilities = serde_json::from_str(&format!(
        r#"{{"api_version":1,"host":{{"name":"PC","version":"8","unique_id":"pc"}},"features":["workstation.workspaces.v1"],"permissions":{{"list":true,"view":{view},"launch":true,"host_control":true}}}}"#
    )).unwrap();
    let mut info = pc.info.take().unwrap_or_else(|| answer(true, 0));
    info.capabilities = nightjar_policy::http::HostCapabilities::from_server_info_xml(
        include_str!("../../../../../app/src/test/resources/protocol/rubylight-30-serverinfo.xml"),
    )
    .unwrap()
    .with_native(&native);
    pc.reach = Reach::Online;
    pc.info = Some(info);
    pc.native.work_offered = native.offers_workstation_workspaces();
    pc.native.capabilities = Some(native);
}

struct Attached(Option<PanelState>);
impl WorkspaceUi for Attached {
    fn view(&self) -> Option<PanelView> {
        Some(PanelView {
            version: "1".into(),
            state: self.0?,
            can_save: false,
            can_restore: false,
            can_update: false,
            entries: Vec::new(),
        })
    }
    fn open(&self) -> Result<(), Error> {
        panic!("already ready")
    }
    fn submit(&self, _: Action) -> Result<(), Error> {
        panic!("no edit requested")
    }
}

#[test]
fn home_destination_never_launches_or_leaks_a_workspace_on_revocation() {
    let mut f = home_with_games(2);
    let pc = &mut f.hosts.list[0];
    let id = pc.id;
    pc.record.last_home_work = true;
    pc.native.workspace = Some(Arc::new(Attached(Some(PanelState::Ready))));
    f.settle();
    assert!(!shows(&f, "Second desktop") && !shows(&f, "Workspaces"));
    offer(&mut f.hosts.list[0], true);
    for command in f.settle() {
        assert!(!matches!(
            command,
            Command::Launch { .. } | Command::RememberHome { .. }
        ));
    }
    assert!(shows(&f, "Second desktop") && shows(&f, "Games") && shows(&f, "No saved workspaces"));
    assert!(shows(&f, "Second desktop connected") && !shows(&f, "Check again"));
    assert!(f.ctx.read_response(Id::unique("hero-play")).is_none());
    offer(&mut f.hosts.list[0], false);
    f.frame(Vec::new());
    assert!(!shows(&f, "Second desktop") && !shows(&f, "Workspaces"));
    assert!(!shows(&f, "Second desktop connected") && !shows(&f, "Check again"));
    assert!(f.ctx.read_response(Id::unique("hero-play")).is_some());
    offer(&mut f.hosts.list[0], true);
    f.hosts.list[0].reach = Reach::Offline;
    f.frame(Vec::new());
    assert!(!shows(&f, "Second desktop"));
    f.hosts.list[0].reach = Reach::Online;
    f.hosts.list[0].record.server_certificate = None;
    f.frame(Vec::new());
    assert!(!shows(&f, "Second desktop"));
    assert_eq!(f.l.screen, Screen::Home);
    assert_eq!(f.hosts.list[0].id, id);
}

fn offered_work() -> Frames {
    let mut f = home_with_games(2);
    let pc = &mut f.hosts.list[0];
    offer(pc, true);
    pc.record.last_home_work = true;
    f.settle();
    f
}

fn focused(f: &Frames) -> Option<Id> {
    f.ctx.memory(|m| m.focused())
}

#[test]
fn work_check_targets_the_selected_pc_and_never_opens_a_stream() {
    let mut f = offered_work();
    let pc = f.hosts.list[0].id;
    let check = Id::unique("work-check");
    let busy = |f: &Frames| f.ctx.read_response(check).is_some_and(|r| !r.enabled());
    assert!(shows(
        &f,
        "On Desk, open Second desktop → Device access and check this device’s permissions."
    ));
    assert_eq!(focused(&f), Some(check));
    let commands = f.frame(tap_key(Key::Enter).to_vec());
    assert!(matches!(commands.as_slice(), [Command::Refresh(id)] if *id == pc));
    f.hosts.list[0].checking = true;
    f.settle();
    assert!(shows(&f, "Checking…") && busy(&f));
    let button = f.ctx.read_response(check).unwrap().rect;
    assert!(
        f.click_at(button.center(), egui::PointerButton::Primary)
            .is_empty()
    );
    f.hosts.list[0].checking = false;
    f.hosts.list[0].native.loading = true;
    f.settle();
    assert!(busy(&f), "wait for the native read too");
    f.hosts.list[0].native.loading = false;
    f.settle();
    assert!(!busy(&f) && shows(&f, "Check again"));
    assert_eq!(focused(&f), Some(check));
    f.hosts.list[0].native.loading = true;
    f.settle();
    assert!(!busy(&f), "a normal poll does not disable the action");
    f.frame(tap_key(Key::Enter).to_vec());
    f.settle();
    assert!(busy(&f));
    let pcs = Id::unique("work-pcs");
    f.ctx.memory_mut(|m| m.request_focus(pcs));
    f.hosts.list[0].native.loading = false;
    f.settle();
    assert_eq!(
        focused(&f),
        Some(pcs),
        "a completed check keeps the new focus"
    );
    assert_eq!(f.l.work_host, Some(pc));
}

#[test]
fn work_guidance_uses_the_real_pc_link_and_restores_the_details_control() {
    let mut f = offered_work();
    let pc = f.hosts.list[0].id;
    let details = Id::unique("work-pc-details");
    f.ctx.memory_mut(|m| m.request_focus(details));
    f.settle();
    f.press(Key::Enter);
    assert_eq!(f.l.screen, Screen::HostDetails(pc));
    f.press(Key::Escape);
    assert_eq!(f.l.screen, Screen::Home);
    assert_eq!(focused(&f), Some(details));
    let target = crate::host_page::web_ui_url(&f.hosts.list[0])
        .unwrap()
        .unwrap();
    f.ctx
        .memory_mut(|m| m.request_focus(Id::unique("work-web")));
    let commands = f.press(Key::Enter);
    assert!(matches!(commands.as_slice(), [Command::OpenWebUi(url)] if *url == target));
    f.hosts.list[0].record.address = "not a valid address".into();
    f.settle();
    assert!(!shows(&f, "Open in browser") && shows(&f, "Details"));
    assert_eq!(focused(&f), Some(Id::unique("work-check")));
    f.ctx
        .memory_mut(|m| m.request_focus(Id::unique("work-games")));
    let commands = f.press(Key::Enter);
    assert!(
        matches!(commands.as_slice(), [Command::RememberHome {host, work: false}] if *host == pc)
    );
}

#[test]
fn work_picker_opens_the_other_pcs_page_even_with_a_game_running() {
    let (mut f, [den, attic, _]) = three_pcs();
    offer(&mut f.hosts.list[0], true);
    f.hosts.list[0].record.last_home_work = true;
    let pc = &mut f.hosts.list[1];
    pc.record.server_certificate = Some("pem".into());
    pc.info = Some(answer(true, 11));
    pc.apps = Apps::Loaded(Arc::new(vec![game(11)]));
    offer(pc, true);
    assert_eq!(f.l.pc_action(pc), pcs::PcAction::Resume(11));
    f.settle();
    focus_capsule(&mut f);
    f.press(Key::Enter);
    assert!(matches!(f.l.dialog, Dialog::PcSheet { current } if current == den));
    f.press(Key::ArrowDown);
    assert_eq!(focused_row(&f).as_deref(), Some("Attic"));
    let commands = f.press(Key::Enter);
    assert!(matches!(commands.as_slice(), [Command::OpenApps(id)] if *id == attic));
    f.l.open(Screen::Apps(attic));
    f.settle();
    assert_eq!(f.l.work_host, None, "the second PC has no Work preference");
    f.press(Key::Escape);
    assert_eq!(f.l.work_host, Some(den));
    focus_capsule(&mut f);
    f.press(Key::Enter);
    f.press(Key::ArrowDown);
    offer(&mut f.hosts.list[0], false);
    let commands = f.frame(tap_key(Key::Enter).to_vec());
    assert!(f.no_dialog() && f.l.work_host.is_none());
    assert!(!commands.iter().any(|c| matches!(
        c,
        Command::Launch { .. } | Command::RememberHome { .. } | Command::OpenApps(_)
    )));
}

#[test]
fn two_pcs_keep_their_own_destination_through_a_late_check_and_revocation() {
    let (mut f, [den, attic, _]) = three_pcs();
    f.hosts.list.pop();
    f.l.settings.quick_resume = true;
    for pc in &mut f.hosts.list {
        pc.record.server_certificate = Some("pem".into());
        pc.info = Some(answer(true, 7));
        pc.apps = Apps::Loaded(Arc::new(vec![game(7)]));
        offer(pc, true);
    }
    let actions = |mut commands: Vec<Command>| {
        commands.retain(|c| !matches!(c, Command::RequestArt { .. }));
        commands
    };
    let quiet = |commands: Vec<Command>| {
        assert!(!commands.iter().any(|c| matches!(
            c,
            Command::Launch { .. }
                | Command::QuitApp { .. }
                | Command::QuitAndLaunch { .. }
                | Command::CloseGame(_)
                | Command::RememberHome { .. }
                | Command::Wake(_)
        )));
    };
    let choose = |f: &mut Frames, index: usize, work| {
        let host = f.hosts.list[index].id;
        let key = ("nav", if work { "Second desktop" } else { "Games" });
        f.ctx.memory_mut(|m| m.request_focus(Id::unique(key)));
        let commands = actions(f.frame(tap_key(Key::Enter).to_vec()));
        assert!(
            matches!(commands.as_slice(), [Command::RememberHome { host: id, work: w }]
            if *id == host && *w == work),
            "{key:?} on {host}: {} commands, {:?}, {:?}",
            commands.len(),
            f.l.work_host,
            f.drawn,
        );
        f.hosts.list[index].record.last_home_work = work;
        quiet(f.settle());
        assert_eq!(f.l.work_host, work.then_some(host));
    };
    let switch = |f: &mut Frames, id, name| {
        focus_capsule(f);
        quiet(f.press(Key::Enter));
        let commands = actions(click_in_dialog(f, name));
        assert!(matches!(commands.as_slice(), [Command::OpenApps(pc)] if *pc == id));
        f.l.open(Screen::Apps(id));
        quiet(f.settle());
    };
    quiet(f.settle());
    choose(&mut f, 0, true);
    assert!(matches!(f.press(Key::Enter).as_slice(), [Command::Refresh(id)] if *id == den));
    f.hosts.list[0].checking = true;
    quiet(f.settle());
    switch(&mut f, attic, "Attic");
    assert!(f.l.work_host.is_none() && shows(&f, "Resume"));
    choose(&mut f, 1, true);
    f.hosts.list[0].checking = false;
    f.hosts.list[0].native.workspace = Some(Arc::new(Attached(Some(PanelState::Ready))));
    quiet(f.settle());
    assert!(shows(&f, "No active second desktop session") && !shows(&f, "Second desktop connected"));
    choose(&mut f, 1, false);
    switch(&mut f, den, "Den");
    assert!(shows(&f, "Second desktop connected"));
    offer(&mut f.hosts.list[0], false);
    quiet(f.frame(tap_key(Key::Enter).to_vec()));
    assert!(f.l.work_host.is_none() && !shows(&f, "Second desktop connected"));
    switch(&mut f, attic, "Attic");
    assert!(f.l.work_host.is_none() && shows(&f, "Resume"));
    assert!(
        matches!(actions(f.press(Key::Enter)).as_slice(), [Command::Launch {
        host, app: 7, resume: true
    }] if *host == attic)
    );
}

#[test]
fn a_new_pc_taking_the_home_hero_cannot_take_the_previous_pcs_enter_press() {
    let mut f = home_with_games(1);
    let desk = f.hosts.list[0].id;
    f.hosts.list[0].apps = Apps::Loaded(Arc::new(vec![game(1000)]));
    f.settle();
    let play = Id::unique("hero-play");
    f.ctx.memory_mut(|m| m.request_focus(play));
    f.settle();
    assert_eq!(f.l.hero.as_ref().unwrap().host, desk);
    let other = desk + 1;
    let mut pc = Host::new(other, record("Studio", true, false));
    pc.info = Some(answer(true, 1000));
    pc.reach = Reach::Online;
    pc.native.library = f.hosts.list[0].native.library.clone();
    Arc::make_mut(pc.native.library.as_mut().unwrap()).games[0].running = true;
    pc.apps = Apps::Loaded(Arc::new(vec![game(1000)]));
    f.hosts.list.push(pc);
    let commands = f.frame(tap_key(Key::Enter).to_vec());
    assert_eq!(f.l.hero.as_ref().unwrap().host, other);
    assert!(!commands.iter().any(|c| matches!(c, Command::Launch { .. })));
    f.settle();
    assert_eq!(focused(&f), Some(play));
    assert!(f.press(Key::Enter).iter().any(|c| matches!(c,
        Command::Launch { host, app: 1000, resume: true } if *host == other)));
}

#[test]
fn quitting_from_the_library_requires_the_same_game_and_pc_at_confirmation() {
    for changed in ["game", "offline", "permission", "unchanged"] {
        let mut f = home_with_games(2);
        let pc = &mut f.hosts.list[0];
        let host = pc.id;
        pc.info = Some(answer(true, 1000));
        pc.apps = Apps::Loaded(Arc::new(vec![game(1000), game(1001)]));
        Arc::make_mut(pc.native.library.as_mut().unwrap()).games[0].running = true;
        offer(pc, true);
        f.l.go(Screen::Game { host, app: 1000 });
        f.settle();
        open_options(&mut f, "game-options");
        let first = click_in_dialog(&mut f, "Quit game");
        assert!(!first.iter().any(|c| matches!(c, Command::CloseGame(_))));
        assert!(
            matches!(f.l.dialog, Dialog::ConfirmClose { .. }),
            "{:?}",
            f.drawn
        );
        let pc = &mut f.hosts.list[0];
        match changed {
            "game" => pc.info.as_mut().unwrap().current_game = 1001,
            "offline" => pc.reach = Reach::Offline,
            "permission" => {
                pc.native
                    .capabilities
                    .as_mut()
                    .unwrap()
                    .capabilities
                    .permissions
                    .host_control = false
            }
            _ => {}
        }
        let commands = click_in_dialog(&mut f, "Quit game");
        assert_eq!(
            commands
                .iter()
                .any(|c| matches!(c, Command::CloseGame(id) if *id == host)),
            changed == "unchanged",
            "{changed}"
        );
        if changed != "unchanged" {
            assert!(matches!(f.l.dialog, Dialog::Message { .. }));
        }
    }
}

#[test]
fn loss_of_a_controller_view_drops_its_actions_even_if_work_is_still_offered() {
    let mut f = offered_work();
    for (state, message) in [
        (Some(PanelState::Ready), "Second desktop connected"),
        (Some(PanelState::Retry), "Connection interrupted"),
        (Some(PanelState::Failed), "Could not sync workspaces"),
        (None, "No active second desktop session"),
    ] {
        f.hosts.list[0].native.workspace = Some(Arc::new(Attached(state)));
        let commands = f.settle();
        assert!(commands.is_empty());
        assert!(shows(&f, message), "{:?}", f.drawn);
        assert_eq!(
            shows(&f, "Second desktop connected"),
            state == Some(PanelState::Ready)
        );
        assert_eq!(shows(&f, "Check again"), state.is_none());
    }
    assert!(!shows(&f, "Workspaces"));
    assert_eq!(focused(&f), Some(Id::unique("work-check")));
}

#[test]
fn work_controls_and_focus_fit_the_page_and_its_phone_footer() {
    let mut f = offered_work();
    f.ctx.enable_accesskit();
    for (width, height) in [
        (320., 720.),
        (360., 720.),
        (393., 852.),
        (520., 640.),
        (960., 600.),
        (1280., 720.),
    ] {
        f.size = vec2(width, height);
        f.l.settings.language = Language::German;
        f.l.settings.high_contrast = true;
        f.hosts.list[0].record.alias = Some("Studio PC".to_owned());
        f.settle();
        let actions = [
            "work-pc-details",
            "work-check",
            "work-games",
            "work-pcs",
            "work-web",
        ];
        let slots = actions.map(|key| f.ctx.read_response(Id::unique(key)).unwrap().rect);
        let footer = height - frame::foot(&f.ctx);
        for (index, rect) in slots.iter().enumerate() {
            assert!(
                rect.width() >= 48. && rect.height() >= 48.,
                "{width}: {slots:?}"
            );
            assert!(
                rect.left() >= 0. && rect.right() <= width,
                "{width}: {slots:?}"
            );
            assert!(
                slots[..index].iter().all(|other| !other.intersects(*rect)),
                "{width}: {slots:?}"
            );
            assert!(
                rect.top() >= frame::page_top(&f.ctx) && rect.bottom() + 6. <= footer,
                "{width}: {slots:?}"
            );
        }
        assert!(
            f.access
                .as_ref()
                .unwrap()
                .nodes
                .iter()
                .any(|(_, node)| { node.label() == Some("Studio PC, Online · Lokales Netzwerk") })
        );
        for label in [
            "Details",
            "Check again",
            "Games",
            "Go to PCs",
            "Open in browser",
        ] {
            assert!(
                f.access
                    .as_ref()
                    .unwrap()
                    .nodes
                    .iter()
                    .any(|(_, node)| node.label() == Some(tr(label))),
                "missing {label}"
            );
        }
    }
}

#[test]
fn keyboard_scrolls_short_work_pages_clear_of_the_header_and_footer() {
    let mut f = offered_work();
    f.size = vec2(320., 520.);
    f.l.settings.reduce_motion = crate::config::ReduceMotion::Reduce;
    f.hosts.list[0].record.alias = Some("Studio desktop with a very long name".into());
    let id = f.hosts.list[0].id;
    f.l.go(Screen::Apps(id));
    for language in Language::ALL.into_iter().skip(1) {
        f.l.settings.language = language;
        f.ctx
            .memory_mut(|m| m.request_focus(Id::unique("work-check")));
        f.settle();
        let details = f
            .ctx
            .read_response(Id::unique("work-pc-details"))
            .unwrap()
            .rect;
        let title = f
            .ctx
            .read_response(Id::unique("work-pc-title"))
            .unwrap()
            .rect;
        assert!(title.right() < details.left() && details.right() <= f.size.x);
        assert!(
            !f.placed
                .iter()
                .any(|(words, rect, _)| words == tr("Online") && rect.intersects(details)),
            "{language:?}: Online runs into Details"
        );
        for key in ["work-games", "work-pcs", "work-web"] {
            f.press(Key::Tab);
            assert_eq!(focused(&f), Some(Id::unique(key)), "{language:?}: {key}");
            let rect = f.ctx.read_response(Id::unique(key)).unwrap().rect;
            assert!(
                rect.left() >= 0. && rect.right() <= f.size.x,
                "{language:?}: {key} {rect:?}"
            );
            assert!(
                rect.top() >= frame::page_top(&f.ctx)
                    && rect.bottom() + 6. <= f.size.y - frame::foot(&f.ctx),
                "{language:?}: {key} {rect:?}"
            );
        }
    }
}

#[test]
fn work_actions_are_reachable_with_a_pad_and_pc_navigation_does_not_change_the_choice() {
    let mut f = offered_work();
    f.l.settings.console_home = true;
    f.l.home_ready = true;
    f.settle();
    f.l.input_source = crate::input_source::InputSource::Pad(crate::glyphs::Style::Xbox);
    for (key, target) in [
        (Key::ArrowDown, "work-web"),
        (Key::ArrowUp, "work-check"),
        (Key::ArrowRight, "work-games"),
        (Key::ArrowRight, "work-pcs"),
    ] {
        pad_press(&mut f, key);
        assert_eq!(focused(&f), Some(Id::unique(target)), "{key:?}");
    }
    let commands = f.press(Key::Enter);
    assert_eq!(f.l.screen, Screen::Hosts);
    assert!(
        !commands
            .iter()
            .any(|c| matches!(c, Command::Launch { .. } | Command::RememberHome { .. }))
    );
    assert!(f.hosts.list[0].record.last_home_work);
    f.press(Key::Escape);
    assert_eq!(f.l.screen, Screen::Home);
    assert_eq!(focused(&f), Some(Id::unique("work-pcs")));
}

#[test]
fn home_destination_respects_startup_and_saves_only_explicit_pc_choices() {
    let mut f = home_with_games(1);
    let id = f.hosts.list[0].id;
    offer(&mut f.hosts.list[0], true);
    f.hosts.list[0].record.last_home_work = true;
    f.l.go(Screen::Hosts);
    f.settle();
    assert_eq!(f.l.screen, Screen::Hosts);
    assert!(!shows(&f, "Workspaces"));
    f.l.go(Screen::Apps(id));
    f.settle();
    assert!(shows(&f, "No active second desktop session"));
    assert!(shows(
        &f,
        "This version of Nightjar can’t start a second desktop session."
    ));
    let games = f
        .ctx
        .read_response(Id::unique(("nav", "Games")))
        .unwrap()
        .rect;
    let commands = f.click_at(games.center(), egui::PointerButton::Primary);
    assert!(
        commands
            .iter()
            .any(|c| matches!(c, Command::RememberHome { host, work: false } if *host == id))
    );
    f.hosts.list[0].record.last_home_work = false;
    f.settle();
    assert!(!shows(&f, "Workspaces"));
    f.ctx
        .memory_mut(|m| m.request_focus(Id::unique(("nav", "Second desktop"))));
    let commands = f.press(Key::Enter);
    assert!(
        commands
            .iter()
            .any(|c| matches!(c, Command::RememberHome { host, work: true } if *host == id))
    );
    assert!(!commands.iter().any(|c| matches!(c, Command::Launch { .. })));
}

#[test]
fn home_destination_does_not_follow_another_pc_when_the_selected_pc_is_removed() {
    let mut f = home_with_games(1);
    let desk = f.hosts.list[0].id;
    let laptop = desk + 1;
    f.hosts
        .list
        .push(Host::new(laptop, record("Laptop", true, false)));
    for pc in &mut f.hosts.list {
        offer(pc, true);
    }
    f.hosts.list[0].record.last_home_work = true;
    f.l.go(Screen::Apps(desk));
    f.settle();
    assert_eq!(f.l.work_host, Some(desk));
    f.l.go(Screen::Apps(laptop));
    f.settle();
    assert_eq!(f.l.work_host, None);
    assert!(shows(&f, "Second desktop") && !shows(&f, "Workspaces"));
    f.hosts.list[1].record.last_home_work = true;
    f.settle();
    assert_eq!(f.l.work_host, Some(laptop));
    f.hosts.list.pop();
    let commands = f.frame(Vec::new());
    assert_eq!(f.l.work_host, None);
    assert_eq!(f.l.screen, Screen::Hosts);
    assert!(!shows(&f, "Workspaces"));
    assert!(
        !commands
            .iter()
            .any(|c| matches!(c, Command::Launch { .. } | Command::RememberHome { .. }))
    );
}

#[test]
fn shoulders_step_between_games_and_work_only_on_a_capable_pc() {
    let mut f = home_with_games(2);
    let id = f.hosts.list[0].id;
    offer(&mut f.hosts.list[0], true);
    f.settle();
    for work in [true, false, true] {
        let mut commands = Vec::new();
        f.l.step_destination(&f.ctx, work, &mut commands);
        assert!(
            matches!(commands.as_slice(), [Command::RememberHome { host, work: value }] if *host == id && *value == work)
        );
        f.hosts.list[0].record.last_home_work = work;
        f.settle();
        assert_eq!(f.l.screen, Screen::Home);
        assert_eq!(f.l.work_host, work.then_some(id));
    }
    offer(&mut f.hosts.list[0], false);
    f.settle();
    let mut commands = Vec::new();
    f.l.step_destination(&f.ctx, true, &mut commands);
    assert_eq!(f.l.screen, Screen::Hosts);
    assert!(
        !commands
            .iter()
            .any(|c| matches!(c, Command::RememberHome { .. } | Command::Launch { .. }))
    );
}

/// Games and Work stand beside each other in every window, at the top or across a phone's bottom, clear of
/// Search and a PC with a long name.
#[test]
fn games_and_work_fit_every_window_beside_search_and_the_pc() {
    let mut f = home_with_games(2);
    offer(&mut f.hosts.list[0], true);
    f.hosts.list[0].record.alias = Some("A very long workstation display name".to_owned());
    for width in [320.0, 393.0, 480.0, 620.0, 840.0, 960.0, 1280.0, 1920.0] {
        f.size = vec2(width, 720.0);
        f.settle();
        let slots = [
            Id::unique(("nav", "Games")),
            Id::unique(("nav", "Second desktop")),
            Id::unique("top-search-button"),
            Id::unique("top-pc"),
        ]
        .map(|id| f.ctx.read_response(id).unwrap().rect);
        let [games, work, search, pc] = slots;
        assert!(games.right() <= work.left(), "{width}: {slots:?}");
        assert_eq!(games.center().y, work.center().y);
        assert_eq!(search.center().y, pc.center().y);
        assert!(!search.intersects(pc), "{width}: {slots:?}");
        if width < 600.0 {
            assert!(games.top() > 600.0, "{width}: across the bottom, {slots:?}");
        } else {
            assert_eq!(games.center().y, search.center().y);
            assert!(work.right() < search.left(), "{width}: {slots:?}");
        }
        assert!(
            slots.iter().all(|r| r.left() >= 0.0
                && r.right() <= width
                && r.width() >= 48.0
                && r.height() >= 48.0),
            "{width} {slots:?}"
        );
    }
}

/// Optional matched artwork for local, paired host/client review. Only this
/// ignored screenshot fixture reads it, never the demo feature or release.
fn matched_game(f: &mut Frames, art: &egui::ColorImage) {
    // Keep host names unique in the switcher as well.
    f.hosts.list[1].record.alias = Some("Living Room PC".to_owned());
    let pc = &mut f.hosts.list[0];
    pc.record.alias = Some("Studio PC".to_owned());
    let library = Arc::make_mut(pc.native.library.as_mut().unwrap());
    let game = library.games.iter_mut().find(|g| g.running).unwrap();
    game.title = "Redline".to_owned();
    let app = game.app_id;
    library.revision.push_str("-paired-art");
    if let Apps::Loaded(apps) = &mut pc.apps {
        let running = Arc::make_mut(apps)
            .iter_mut()
            .find(|item| item.id == app as i32)
            .unwrap();
        running.name.clone_from(&game.title);
    }
    for recent in &mut f.l.recents {
        if recent.host == pc.record.unique_id && recent.app_id == app {
            recent.title.clone_from(&game.title);
        }
    }
    let texture = f
        .ctx
        .load_texture("paired-game", art.clone(), egui::TextureOptions::LINEAR);
    Arc::make_mut(&mut pc.art).insert(app as i32, Art::Ready(texture));
}

#[test]
#[ignore = "writes PNGs with NIGHTJAR_SHOTS"]
fn home_destination_screenshots() {
    use crate::config::Theme;
    let dir = std::path::PathBuf::from(std::env::var_os("NIGHTJAR_SHOTS").unwrap());
    std::fs::create_dir_all(&dir).unwrap();
    let matched = std::env::var_os("NIGHTJAR_SHOTS_GAME_ART").map(|path| {
        let source = image::open(path).expect("a local PNG or JPEG").to_rgba8();
        egui::ColorImage::from_rgba_unmultiplied(
            [source.width() as usize, source.height() as usize],
            source.as_raw(),
        )
    });
    let only_work = std::env::var_os("NIGHTJAR_SHOTS_WORK_ONLY").is_some();
    for (name, width, height, theme, language, work) in [
        ("games", 1280., 800., Theme::Dark, Language::English, false),
        ("phone", 393., 852., Theme::Dark, Language::English, false),
        ("small", 360., 720., Theme::Light, Language::German, false),
        ("idle", 1280., 800., Theme::Dark, Language::English, false),
        ("no-art", 1280., 800., Theme::Dark, Language::English, false),
        (
            "no-art-phone",
            393.,
            852.,
            Theme::Dark,
            Language::English,
            false,
        ),
        ("empty", 960., 640., Theme::Dark, Language::English, false),
        ("work", 1280., 720., Theme::Light, Language::English, true),
        ("de", 960., 600., Theme::Light, Language::German, false),
        ("ja", 720., 600., Theme::Oled, Language::Japanese, false),
        ("hc", 1280., 720., Theme::Dark, Language::English, false),
        ("narrow", 520., 640., Theme::Dark, Language::German, true),
        (
            "work-night",
            1280.,
            800.,
            Theme::Dark,
            Language::English,
            true,
        ),
        ("work-hc", 1280., 720., Theme::Dark, Language::English, true),
        ("work-ja", 393., 852., Theme::Oled, Language::Japanese, true),
        (
            "work-small",
            360.,
            720.,
            Theme::Light,
            Language::German,
            true,
        ),
        (
            "work-attached",
            1280.,
            800.,
            Theme::Dark,
            Language::English,
            true,
        ),
        (
            "work-library",
            960.,
            600.,
            Theme::Dark,
            Language::German,
            true,
        ),
        (
            "work-short",
            320.,
            520.,
            Theme::Dark,
            Language::German,
            true,
        ),
        (
            "work-picker",
            1280.,
            720.,
            Theme::Dark,
            Language::English,
            true,
        ),
        (
            "work-checking",
            1280.,
            720.,
            Theme::Light,
            Language::English,
            true,
        ),
        (
            "work-retry",
            1280.,
            720.,
            Theme::Dark,
            Language::English,
            true,
        ),
        (
            "work-tv",
            1920.,
            1080.,
            Theme::Dark,
            Language::English,
            true,
        ),
        ("tv", 1920., 1080., Theme::Dark, Language::English, false),
    ] {
        if only_work && !work {
            continue;
        }
        let mut f = demo_frames(vec2(width, height));
        offer(&mut f.hosts.list[0], true);
        if work {
            f.hosts.list[0].record.alias = Some("Studio PC".to_owned());
            if name == "work-attached" {
                use crate::ui::work::{
                    PeripheralClass, PresentationMode, WorkGrants, WorkHostState, WorkMember,
                    WorkReadiness, WorkRole, WorkSessionPhase, WorkUiCapabilities,
                };
                let mut peripherals = std::collections::BTreeSet::new();
                peripherals.insert(PeripheralClass::Playback);
                f.hosts.list[0].native.work = Some(WorkHostState {
                    generation: 42,
                    revision: 7,
                    phase: WorkSessionPhase::Active,
                    readiness: WorkReadiness {
                        ready: true,
                        summary: String::new(),
                        windows_edition: "Windows 11 Pro".into(),
                        session_provider: "Verified workstation".into(),
                        encoder: "AMD AMF".into(),
                        isolation_verified: true,
                        webauthn_channel_bound: false,
                        display_count: 1,
                        ..WorkReadiness::default()
                    },
                    grants: WorkGrants {
                        view: true,
                        control: true,
                        terminal: true,
                        clipboard_read: true,
                        clipboard_write: true,
                        files_read: true,
                        files_write: true,
                        peripherals,
                        ..WorkGrants::default()
                    },
                    controller: Some(WorkMember {
                        visit_id: 1,
                        device: "Laptop".into(),
                        role: WorkRole::Control,
                        is_self: true,
                        since_label: "4m ago".into(),
                    }),
                    viewers: vec![WorkMember {
                        visit_id: 9,
                        device: "Studio Tablet".into(),
                        role: WorkRole::Viewer,
                        is_self: false,
                        since_label: "1m ago".into(),
                    }],
                    presentation: PresentationMode::AppWindows,
                    active_display_id: Some(1),
                    capabilities: WorkUiCapabilities {
                        security_key: false,
                        wheel_input: true,
                        pen_input: false,
                        clipboard_image: true,
                        files_download: true,
                        multi_app: true,
                        microphone: false,
                        desktop_presentation: true,
                        browser_code_expiry: true,
                        multi_display: false,
                        host_quality_controls: false,
                        host_resource_controls: false,
                        saved_layouts: false,
                        drive_mounts: false,
                        app_shortcuts: false,
                    },
                    ..WorkHostState::default()
                });
            } else if name == "work-retry" {
                f.hosts.list[0].native.workspace =
                    Some(Arc::new(Attached(Some(PanelState::Retry))));
            } else if matches!(name, "work-library" | "work-short") {
                f.l.go(Screen::Apps(f.hosts.list[0].id));
            } else if name == "work-picker" {
                f.hosts.list[1].record.alias = Some("Living Room PC".to_owned());
            }
        }
        if let Some(art) = &matched {
            matched_game(&mut f, art);
        }
        if matches!(name, "idle" | "empty") || name.starts_with("no-art") {
            let pc = &mut f.hosts.list[0];
            pc.info.as_mut().unwrap().current_game = 0;
            let library = Arc::make_mut(pc.native.library.as_mut().unwrap());
            for game in &mut library.games {
                game.running = false;
                if name.starts_with("no-art") {
                    game.artwork.cover = None;
                }
            }
            if name == "empty" {
                library.games.clear();
                f.l.recents.clear();
                pc.apps = Apps::Loaded(Arc::new(Vec::new()));
            }
            if name.starts_with("no-art") {
                Arc::make_mut(&mut pc.art).clear();
            }
            library.revision.push_str(name);
        }
        f.hosts.list[0].record.last_home_work = work;
        f.l.settings.theme = theme;
        f.l.settings.language = language;
        f.l.settings.high_contrast = matches!(name, "hc" | "work-hc" | "work-short");
        if name == "work-short" {
            f.hosts.list[0].record.alias = Some("Studio desktop with a very long name".into());
            f.l.settings.reduce_motion = crate::config::ReduceMotion::Reduce;
        }
        if language == Language::Japanese {
            let Some(path) = std::env::var_os("NIGHTJAR_SHOTS_JA_FONT") else {
                continue;
            };
            f.settle();
            f.ctx
                .data_mut(|d| d.insert_temp(crate::theme::fonts_key(), crate::strings::Lang::Ja));
            let font = egui::FontData::from_owned(std::fs::read(path).unwrap());
            f.ctx
                .set_fonts(crate::theme::definitions(crate::theme::SystemFonts {
                    regular: Some(font.clone()),
                    semibold: Some(font),
                    ..Default::default()
                }));
        }
        if matches!(name, "tv" | "work-tv") {
            f.l.tv = true;
            f.native_ppp = 2.0;
        }
        f.settle();
        f.settle();
        match name {
            "work-short" => {
                for _ in 0..3 {
                    f.press(Key::Tab);
                }
                assert_eq!(focused(&f), Some(Id::unique("work-web")));
            }
            "work-checking" => {
                f.frame(tap_key(Key::Enter).to_vec());
                f.hosts.list[0].checking = true;
                f.settle();
            }
            "work-picker" => {
                focus_capsule(&mut f);
                f.press(Key::Enter);
                f.press(Key::ArrowDown);
            }
            _ => {}
        }
        if matched.is_some()
            && !work
            && !matches!(name, "idle" | "empty")
            && !name.starts_with("no-art")
        {
            assert!(shows(&f, "Redline"), "{name}");
        }
        f.shoot(&dir, name);
    }
}

/// Matching Home, a two-game library, Game Detail and PCs at the same viewport.
#[test]
#[ignore = "writes PNGs with NIGHTJAR_SHOTS"]
fn everyday_screenshots() {
    use crate::config::Theme;
    let dir = std::path::PathBuf::from(std::env::var_os("NIGHTJAR_SHOTS").unwrap());
    std::fs::create_dir_all(&dir).unwrap();
    for (name, theme, language) in [
        ("night", Theme::Dark, Language::English),
        ("day", Theme::Light, Language::English),
        ("de", Theme::Dark, Language::German),
    ] {
        for page in ["home", "sparse", "game", "pcs"] {
            let mut f = demo_frames(vec2(1280.0, 800.0));
            let pc = &mut f.hosts.list[0];
            offer(pc, true);
            f.l.settings.theme = theme;
            f.l.settings.language = language;
            f.l.input_source = crate::input_source::InputSource::Pad(crate::glyphs::Style::Xbox);
            match page {
                "game" => f.l.open(Screen::Game {
                    host: pc.id,
                    app: 1002,
                }),
                "pcs" => f.l.go(Screen::Hosts),
                "sparse" => {
                    let Apps::Loaded(apps) = &mut pc.apps else {
                        unreachable!()
                    };
                    Arc::make_mut(apps).truncate(2);
                    pc.info.as_mut().unwrap().current_game = 0;
                    pc.native.library = None;
                    f.l.go(Screen::Apps(pc.id));
                }
                _ => {}
            }
            for _ in 0..6 {
                f.settle();
            }
            f.shoot(&dir, &format!("{page}-{name}"));
        }
    }
}
