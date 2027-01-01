//! Browser invitation among the workstation's viewers. Only an explicit reveal draws the code.

use super::rows::{self, Act, Line};
use super::{BrowserAction, WorkAttachmentTag, WorkHostState, WorkIntent, WorkSessionPhase};
use crate::hosts::Host;
use crate::strings::{en, tr, trf};
use crate::ui::{Icon, widgets::Tone};
use egui::{Id, Ui};
use nightjar_policy::workstation::browser::{
    TimeLeft, VISIT_CHOICES, visit_choices, visit_seconds,
};
use rubylight_native_api::workstation::BrowserGrant;
use std::sync::Arc;
use std::time::{Duration, Instant};

/// The words for [`VISIT_CHOICES`].
const VISIT_LABELS: [&str; VISIT_CHOICES.len()] = [
    en("1 hour"),
    en("4 hours"),
    en("8 hours"),
    en("1 day"),
    en("7 days"),
];

/// One code and the visit it opens, each with its own end.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Issued {
    pub grant: Arc<BrowserGrant>,
    /// From here on the code is used or lapsed.
    pub code_until: Instant,
    pub until: Instant,
}

/// `BrowserGrant` redacts its token from debug output. A projection never outlives its tag.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Invite {
    pub attachment: WorkAttachmentTag,
    pub issued: Option<Issued>,
    pub pending: bool,
    pub notice: Option<&'static str>,
}

/// The panel's name while a visit may last.
fn time_left(remaining: Duration) -> String {
    let TimeLeft {
        days,
        hours,
        minutes,
    } = TimeLeft::of(remaining);
    match (days, hours, minutes) {
        (0, 0, minutes) => trf("Browser access · {} min left", &[&minutes]),
        (0, hours, 0) => trf("Browser access · {} h left", &[&hours]),
        (0, hours, minutes) => trf("Browser access · {0} h {1} min left", &[&hours, &minutes]),
        (days, 0, _) => trf("Browser access · {} d left", &[&days]),
        (days, hours, _) => trf("Browser access · {0} d {1} h left", &[&days, &hours]),
    }
}

#[derive(Clone, Debug, Default)]
pub(super) struct Panel {
    invite: Option<Invite>,
    expanded: bool,
    reveal_until: Option<Instant>,
    address_notice: Option<&'static str>,
}

impl Panel {
    pub(super) fn collapse(&mut self) {
        self.expanded = false;
        self.reveal_until = None;
        self.address_notice = None;
    }

    pub(super) fn update(&mut self, invite: Option<Invite>) -> bool {
        if self.invite == invite {
            return false;
        }
        if invite.is_none() {
            self.collapse();
        } else if self.invite.as_ref().and_then(|i| i.issued.as_ref())
            != invite.as_ref().and_then(|i| i.issued.as_ref())
        {
            self.reveal_until = None;
        }
        self.invite = invite;
        true
    }

    pub(super) fn show(
        &mut self,
        ui: &mut Ui,
        pc: &Host,
        work: &WorkHostState,
        seconds: &mut u32,
        intents: &mut Vec<WorkIntent>,
    ) {
        let Some(invite) = self.invite.as_ref().filter(|i| {
            i.attachment.host_id == pc.id
                && i.attachment.generation == work.generation
                && work.phase == WorkSessionPhase::Active
        }) else {
            return;
        };
        let Some(address) =
            nightjar_policy::workstation::browser::address(&pc.record.address, pc.record.http_port)
        else {
            return;
        };
        let now = Instant::now();
        let grant = invite.issued.as_ref().filter(|issued| issued.until > now);
        let label = if let Some(issued) = grant {
            let remaining = issued.until - now;
            let code = issued.code_until.checked_duration_since(now);
            let next = code.filter(|d| !d.is_zero()).unwrap_or(remaining);
            ui.ctx()
                .request_repaint_after(next.min(Duration::from_secs(60)));
            time_left(remaining)
        } else {
            tr("Invite browser").to_owned()
        };
        let fold = if self.expanded { Icon::Up } else { Icon::Down };
        let panel = [Act::lone(Id::unique("work-browser-panel"), fold, &label)];
        if rows::row(ui, &label, &[], &panel).is_some() {
            self.expanded = !self.expanded;
            self.reveal_until = None;
        }
        if !self.expanded {
            return;
        }
        rows::note_row(
            ui,
            tr(
                "Open this page on a trusted device. A one-use code lets it view your session for the time you choose. Enter the code within an hour. Control needs approval on the PC.",
            ),
        );
        let note = self.address_notice.map(Line::facts);
        let copy = [Act::new(
            Id::unique("work-browser-copy-address"),
            tr("Copy address"),
        )];
        if rows::row(ui, address.as_str(), note.as_slice(), &copy).is_some() {
            self.address_notice = Some(
                if (crate::platform_hooks::hooks().copy_text)(address.as_str()) {
                    tr("Address copied.")
                } else {
                    tr("Could not copy the address.")
                },
            );
        }
        if !ui.input(|i| i.focused) || invite.pending {
            self.reveal_until = None;
        }
        let enabled = !invite.pending;
        let mut lines = Vec::new();
        let Some(issued) = grant else {
            let expiry = work.capabilities.browser_code_expiry;
            let choices = visit_choices(expiry);
            let chosen = visit_seconds(*seconds, expiry);
            let current = choices.iter().position(|choice| *choice == chosen);
            let labels: Vec<_> = VISIT_LABELS[..choices.len()]
                .iter()
                .map(|label| tr(label).to_owned())
                .collect();
            let shown = current.map_or("", |n| labels[n].as_str());
            let key = ("work-browser-length", 0);
            let name = tr("Length of visit");
            let picked = rows::pick_row(ui, key, name, shown, &labels, current, enabled);
            // The only choice of an older PC leaves the remembered one alone.
            if let Some(n) = picked.filter(|n| Some(*n) != current) {
                *seconds = choices[n];
            }
            lines.extend(invite.notice.map(|message| Line::facts(tr(message))));
            let issue = Act::new(Id::unique("work-browser-issue"), tr("Create code"))
                .icon(Icon::Key)
                .enabled(enabled);
            if rows::row(ui, "", &lines, &[issue]).is_some() {
                intents.push(WorkIntent::Browser(BrowserAction::Issue {
                    seconds: visit_seconds(*seconds, expiry),
                }));
            }
            return;
        };
        let end = Act::new(Id::unique("work-browser-revoke"), tr("End browser access"))
            .tone(Tone::Danger)
            .enabled(enabled);
        if issued.code_until <= now {
            self.reveal_until = None;
            lines.push(Line::facts(tr(
                "If nobody entered the code in time, end browser access and create a new one.",
            )));
            lines.extend(invite.notice.map(|message| Line::facts(tr(message))));
            if rows::row(ui, "", &lines, &[end]).is_some() {
                intents.push(WorkIntent::Browser(BrowserAction::Revoke));
            }
            return;
        }
        let shown_until = self.reveal_until.filter(|until| *until > now);
        if let Some(until) = shown_until {
            ui.ctx().request_repaint_after(until - now);
            lines.push(Line::code(&issued.grant.token));
        }
        lines.extend(invite.notice.map(|message| Line::facts(tr(message))));
        let (eye, reveal) = if shown_until.is_some() {
            (Icon::EyeOff, tr("Hide code"))
        } else {
            (Icon::Eye, tr("Show code"))
        };
        let acts = [
            Act::new(Id::unique("work-browser-copy"), tr("Copy code")).enabled(enabled),
            Act::new(Id::unique("work-browser-reveal"), reveal)
                .icon(eye)
                .enabled(enabled),
            end,
        ];
        match rows::row(ui, "", &lines, &acts) {
            Some(0) => intents.push(WorkIntent::Browser(BrowserAction::Copy)),
            Some(1) => {
                self.reveal_until = shown_until
                    .is_none()
                    .then(|| (now + Duration::from_secs(30)).min(issued.code_until));
            }
            Some(_) => {
                self.reveal_until = None;
                intents.push(WorkIntent::Browser(BrowserAction::Revoke));
            }
            None => {}
        }
    }
}
