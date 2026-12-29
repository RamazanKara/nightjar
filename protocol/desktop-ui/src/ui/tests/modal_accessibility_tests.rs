//! The accessible launcher under a dialog, and the focus that comes back when it closes.

use super::*;
use egui::accesskit::{Action, ActionRequest, Node, NodeId, Role, TreeId};
use std::collections::HashMap;

/// AccessKit keeps hidden subtrees in the update but omits them from the reader's view.
fn exposed(f: &Frames) -> HashMap<NodeId, &Node> {
    let update = f.access.as_ref().unwrap();
    let nodes: HashMap<_, _> = update.nodes.iter().map(|(id, node)| (*id, node)).collect();
    let mut visible = HashMap::new();
    let mut stack = vec![update.tree.as_ref().unwrap().root];
    while let Some(id) = stack.pop() {
        let node = nodes[&id];
        if !node.is_hidden() {
            visible.insert(id, node);
            stack.extend_from_slice(node.children());
        }
    }
    assert!(
        visible.contains_key(&update.focus),
        "focus must stay outside hidden subtrees"
    );
    visible
}

fn reader_click(f: &mut Frames, target_node: NodeId) -> Vec<Command> {
    f.frame(vec![egui::Event::AccessKitActionRequest(ActionRequest {
        action: Action::Click,
        target_tree: TreeId::ROOT,
        target_node,
        data: None,
    })])
}

fn assert_dialog_title(shown: &HashMap<NodeId, &Node>, title: &str) {
    let mut dialogs = shown.values().filter(|n| n.role() == Role::Dialog);
    let dialog = dialogs.next().expect("a dialog is exposed");
    assert!(dialogs.next().is_none() && dialog.is_modal());
    let [heading] = dialog.labelled_by() else {
        panic!("the dialog has one title")
    };
    assert_eq!(shown[heading].value(), Some(title));
}

#[test]
fn pairing_exposes_the_pin_and_cancel_without_the_first_runs_pair_action() {
    let mut f = first_run_frames(vec![record("Studio", false, false)]);
    f.hosts.list[0].reach = Reach::Online;
    f.ctx.enable_accesskit();
    f.settle();
    let host = f.hosts.list[0].id;
    let pair = Id::unique(("found-card", host)).with("pair").accesskit_id();
    assert_eq!(exposed(&f)[&pair].label(), Some("Pair with Studio"));
    assert!(matches!(reader_click(&mut f, pair).as_slice(), [Command::Pair(pc)] if *pc == host));
    f.l.ask(Dialog::Pairing {
        host,
        pin: "4071".into(),
    });
    f.settle();

    let shown = exposed(&f);
    assert!(!shown.contains_key(&pair));
    let buttons: Vec<_> = shown
        .values()
        .filter(|n| n.role() == Role::Button)
        .map(|n| n.label())
        .collect();
    assert_eq!(buttons, [Some("Cancel")]);
    assert_eq!(
        shown[&f.access.as_ref().unwrap().focus].label(),
        Some("Cancel")
    );
    assert_eq!(
        shown.values().filter(|n| n.value() == Some("4071")).count(),
        1
    );
    assert_dialog_title(&shown, "Pair with Studio");
    assert!(
        reader_click(&mut f, pair).is_empty(),
        "a stale click cannot pair twice"
    );
    assert!(matches!(
        f.press(Key::Escape).as_slice(),
        [Command::CancelPair]
    ));
    let shown = exposed(&f);
    assert_eq!(f.access.as_ref().unwrap().focus, pair);
    assert!(shown[&pair].supports_action(Action::Click));
    assert!(!shown.values().any(|n| n.value() == Some("4071")));
}

#[test]
fn a_reader_hears_the_name_of_the_number_pad_the_profile_conflict_and_the_lut_dialog() {
    let mut f = Frames::new(record("uid", true, false), Reach::Online);
    f.ctx.enable_accesskit();
    f.settle();
    let host = f.hosts.list[0].id;
    numpad::open(&f.ctx, Id::unique("owner"), 10.0, 0.0, 100.0, 5.0, false);
    f.settle();
    assert_dialog_title(&exposed(&f), "Enter value");
    f.press(Key::Escape);
    let conflict = nightjar_policy::hub_sync::ProfileConflict {
        id: "couch".into(),
        server_revision: 8,
        conflicting_fields: vec!["stream.fps".into()],
        base: None,
        local: Default::default(),
        remote: Default::default(),
    };
    for (dialog, title) in [
        (Dialog::ColorLut, "3D LUT color calibration"),
        (
            Dialog::HubConflict {
                host,
                conflict: Box::new(conflict),
            },
            "Profile changed on another device",
        ),
        (backup_save(""), "Save a backup"),
        (
            Dialog::BackupOpen {
                password: String::new(),
                error: None,
            },
            "Restore a backup",
        ),
        (
            Dialog::BackupReview {
                pcs: 2,
                assistants: false,
                has_pairings: true,
                pairings: false,
            },
            "Restore this backup?",
        ),
    ] {
        f.l.ask(dialog);
        f.settle();
        assert_dialog_title(&exposed(&f), title);
        f.l.close_dialog();
        f.settle();
    }
}

fn backup_save(password: &str) -> Dialog {
    Dialog::BackupSave {
        password: password.to_owned(),
        pairings: false,
        error: None,
    }
}

#[test]
fn a_backup_wants_a_long_password_and_a_restore_starts_on_cancel() {
    let mut f = Frames::new(record("uid", true, false), Reach::Online);
    f.ctx.enable_accesskit();
    f.settle();
    f.l.ask(backup_save("short"));
    f.settle();
    assert!(f.press(Key::Enter).is_empty());
    assert!(shows(&f, "Use at least 8 characters."));

    f.l.close_dialog();
    f.settle();
    f.l.ask(backup_save("long enough"));
    f.settle();
    assert!(matches!(
        f.press(Key::Enter).as_slice(),
        [Command::SaveBackup { password, pairings: false }] if password == "long enough"
    ));
    assert!(f.no_dialog());

    f.l.ask(Dialog::BackupReview {
        pcs: 2,
        assistants: true,
        has_pairings: false,
        pairings: false,
    });
    f.settle();
    assert!(shows(&f, "PCs in the backup: 2"));
    assert!(shows(&f, "Access for AI assistants comes back off."));
    assert!(!shows(&f, "Include the pairings"));
    let shown = exposed(&f);
    assert_eq!(
        shown[&f.access.as_ref().unwrap().focus].label(),
        Some("Cancel")
    );
    assert!(f.press(Key::Enter).is_empty(), "nothing is restored");
    assert!(f.no_dialog());
}

#[test]
fn add_pc_hides_discovery_and_navigation_until_the_reader_cancels() {
    let mut f = first_run_frames(Vec::new());
    f.ctx.enable_accesskit();
    f.settle();
    let add = Id::unique("first-run-add").accesskit_id();
    let settings = Id::unique(("nav", "Settings")).accesskit_id();
    let progress = Id::unique("first-run-progress").accesskit_id();
    let page = [add, settings, progress];
    let before = exposed(&f);
    assert!(page.iter().all(|id| before.contains_key(id)));
    assert!(reader_click(&mut f, add).is_empty());
    assert!(matches!(f.l.dialog, Dialog::AddHost { .. }));
    let opening = exposed(&f);
    assert!(
        page.iter().all(|id| !opening.contains_key(id)),
        "the opening pass hides the page"
    );
    f.settle();
    let shown = exposed(&f);
    assert!(page.iter().all(|id| !shown.contains_key(id)));
    assert_dialog_title(&shown, "Add a PC");
    let edit = shown[&f.access.as_ref().unwrap().focus];
    assert_eq!(edit.role(), Role::TextInput);
    assert_eq!(
        edit.label(),
        Some("IP address or name (including Tailscale)")
    );
    let cancel = *shown
        .iter()
        .find(|(_, n)| n.label() == Some("Cancel"))
        .unwrap()
        .0;
    assert!(reader_click(&mut f, cancel).is_empty());
    f.settle();
    assert!(f.no_dialog());
    let restored = exposed(&f);
    assert!(page.iter().all(|id| restored.contains_key(id)));
    assert_eq!(f.access.as_ref().unwrap().focus, add);
}

#[test]
fn the_sticky_back_button_and_compact_navigation_stay_behind_a_dialog() {
    use safe_area::{Duo, MobileContext, set_mobile_context};
    let mut f = app_grid(2, 0);
    f.ctx.enable_accesskit();
    for (size, duo) in [
        (vec2(1280.0, 800.0), None),
        (vec2(480.0, 720.0), None),
        (vec2(951.0, 669.0), Some(Duo::default())),
    ] {
        f.size = size;
        set_mobile_context(
            &f.ctx,
            MobileContext {
                touch_device: duo.is_some(),
                duo,
                ..MobileContext::default()
            },
        );
        f.settle();
        let back = Id::unique("back").accesskit_id();
        assert!(exposed(&f).contains_key(&back));
        f.l.message("Notice", "Message");
        f.settle();
        let shown = exposed(&f);
        assert!(!shown.contains_key(&back));
        assert_dialog_title(&shown, "Notice");
        let buttons: Vec<_> = shown
            .values()
            .filter(|n| n.role() == Role::Button)
            .map(|n| n.label())
            .collect();
        assert_eq!(buttons, [Some("OK")], "{size:?}");
        pad_press(&mut f, Key::Escape);
        assert!(exposed(&f).contains_key(&back));
    }
}

#[test]
fn a_centered_menu_and_the_numpad_hide_the_page_but_an_anchored_menu_keeps_it() {
    let mut f = app_grid(2, 0);
    f.ctx.enable_accesskit();
    f.settle();
    let host = f.hosts.list[0].id;
    let back = Id::unique("back").accesskit_id();
    for anchor in [Anchor::Point(pos2(300.0, 100.0)), Anchor::Center] {
        f.l.open_menu(Dialog::HostOptions { host }, anchor, "top-pc".into());
        f.settle();
        let shown = exposed(&f);
        assert_eq!(shown.contains_key(&back), anchor != Anchor::Center);
        assert_eq!(
            shown[&f.access.as_ref().unwrap().focus].label(),
            Some("Open library")
        );
        pad_press(&mut f, Key::Escape);
        assert!(f.no_dialog() && exposed(&f).contains_key(&back));
    }

    let owner = f.ctx.memory(|m| m.focused()).unwrap();
    numpad::open(&f.ctx, owner, 10.0, 0.0, 100.0, 5.0, false);
    f.settle();
    let shown = exposed(&f);
    assert!(!shown.contains_key(&back));
    assert_eq!(shown[&f.access.as_ref().unwrap().focus].label(), Some("1"));
    let cancel = f.l.controller_key(&f.ctx, Key::Escape);
    f.frame(cancel);
    assert!(!numpad::is_open(&f.ctx));
    assert!(exposed(&f).contains_key(&back));
    assert_eq!(f.access.as_ref().unwrap().focus, owner.accesskit_id());
}

#[test]
fn one_time_pairing_names_the_fields_without_disclosing_the_passphrase() {
    let mut f = Frames::new(record("Studio", false, false), Reach::Online);
    f.ctx.enable_accesskit();
    f.l.ask(Dialog::Otp {
        host: f.hosts.list[0].id,
        pin: String::new(),
        passphrase: "fixture passphrase".into(),
        error: None,
    });
    f.settle();
    let shown = exposed(&f);
    assert_dialog_title(&shown, "Pair with one-time PIN");
    assert_eq!(
        shown[&f.access.as_ref().unwrap().focus].label(),
        Some("PIN")
    );
    assert!(
        shown
            .values()
            .any(|n| n.role() == Role::PasswordInput && n.label() == Some("Passphrase"))
    );
    assert!(
        !shown
            .values()
            .any(|n| n.value() == Some("fixture passphrase"))
    );
}
