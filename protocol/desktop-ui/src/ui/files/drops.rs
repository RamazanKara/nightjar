//! Files dropped onto a stream use the Files page's workers. Each drop owns its result even
//! after the player clears finished rows or retries a file on that page.

use super::*;
use crate::strings::{Lang, current};

pub(super) struct Dropped {
    pc: String,
    stage: Stage,
}

enum Stage {
    Looking,
    Looked(Vec<StatedUpload>),
    Sending(Counts),
}

#[derive(Default, Debug, PartialEq)]
struct Counts {
    open: usize,
    arrived: usize,
    failed: usize,
    /// Kept only if every failure has the same explanation.
    reason: Option<String>,
}

impl Counts {
    fn failed(&mut self, reason: &str) {
        if self.failed == 0 {
            self.reason = Some(reason.to_owned());
        } else if self.reason.as_deref() != Some(reason) {
            self.reason = None;
        }
        self.failed += 1;
    }

    fn outcome(&self, pc: &str, folder: Option<&str>) -> String {
        if self.failed == 0 {
            return match folder {
                Some(folder) => trf("Sent, in {}", &[&short(folder, 48)]),
                None => trf("Sent to {}", &[&short(pc, 24)]),
            };
        }
        let counts = trf(
            "{0} {1} arrived, {2} did not",
            &[&self.arrived, &files(self.arrived), &self.failed],
        );
        match &self.reason {
            Some(why) => format!("{counts} — {}", short(why, 82)),
            None => counts,
        }
    }
}

/// The noun after an integer. The Slavic forms are one, few and many.
fn files(n: usize) -> &'static str {
    let forms = tr("file|files");
    let index = match current() {
        Lang::Pl | Lang::Ru | Lang::Uk => match (n % 10, n % 100) {
            (1, _) if n == 1 => 0,
            (1, x) if current() != Lang::Pl && x != 11 => 0,
            (2..=4, x) if !(12..=14).contains(&x) => 1,
            _ => 2,
        },
        Lang::Fr | Lang::PtBr => usize::from(n > 1),
        _ => usize::from(n != 1),
    };
    forms.split('|').nth(index).unwrap_or(forms)
}

/// Preserve the extension or the last folder, and keep embedded line breaks out of the HUD.
fn short(text: &str, limit: usize) -> String {
    let text = text.replace(char::is_control, " ");
    let len = text.chars().count();
    if len <= limit {
        return text;
    }
    let head = (limit - 1) / 2;
    let tail = len - (limit - 1 - head);
    text.chars()
        .take(head)
        .chain(['…'])
        .chain(text.chars().skip(tail))
        .collect()
}

#[derive(Debug, PartialEq)]
struct Verdict {
    counts: Counts,
    notice: String,
}

/// Wait for a fresh permission answer before queueing anything.
fn verdict(pc: &str, access: &Access, entries: &[StatedUpload]) -> Option<Verdict> {
    let refused = match access {
        Access::Checking => return None,
        Access::Failed(e) => Some(trf("Could not ask the PC: {}", &[&short(e, 64)])),
        Access::Known { upload, download } => {
            cannot_send(*upload, *download).map(|why| tr(why).to_owned())
        }
    };
    let mut counts = Counts::default();
    if let Some(notice) = refused {
        return Some(Verdict { counts, notice });
    }
    let mut first = "";
    for entry in entries {
        match &entry.kind {
            UploadStat::Ready { name, .. } => {
                first = name;
                counts.open += 1;
            }
            UploadStat::TooLong => counts.failed(tr(TOO_LONG)),
            UploadStat::NotFile => counts.failed(tr("Only files can be sent, not folders.")),
            UploadStat::Failed(e) => counts.failed(e),
        }
    }
    let pc = short(pc, 24);
    let notice = match counts.open {
        0 if entries.len() == 1 => {
            let why = counts.reason.as_deref().unwrap_or_default();
            if matches!(entries[0].kind, UploadStat::NotFile) {
                why.to_owned()
            } else {
                trf(
                    "{} was not sent: {}",
                    &[&short(&file_name(&entries[0].path), 32), &short(why, 64)],
                )
            }
        }
        0 => counts.outcome(&pc, None),
        1 => trf("Sending {0} to {1}", &[&short(first, 36), &pc]),
        n => trf("Sending {0} {1} to {2}", &[&n, &files(n), &pc]),
    };
    Some(Verdict { counts, notice })
}

impl Page {
    pub fn send_dropped(&mut self, paths: Vec<PathBuf>, pc: &str) {
        if paths.is_empty() {
            return;
        }
        self.check_again();
        self.drops_made += 1;
        let drop = self.drops_made;
        let platform = self.platform;
        match self.spawn("files stat", move || {
            eprintln!("nightjar: {} dropped on the stream", paths.len());
            Event::Dropped {
                drop,
                entries: look_at(paths, platform),
            }
        }) {
            Ok(()) => {
                self.drops.insert(
                    drop,
                    Dropped {
                        pc: pc.to_owned(),
                        stage: Stage::Looking,
                    },
                );
            }
            Err(e) => {
                self.said.insert(drop, e);
            }
        }
    }

    pub(super) fn looked_at_drop(&mut self, drop: u64, entries: Vec<StatedUpload>) {
        if let Some(dropped) = self.drops.get_mut(&drop) {
            dropped.stage = Stage::Looked(entries);
            self.follow_drop(drop);
        }
    }

    /// Access and list replies can unblock more than one drop.
    pub(super) fn follow_drops(&mut self) {
        for drop in self.drops.keys().copied().collect::<Vec<_>>() {
            self.follow_drop(drop);
        }
    }

    fn follow_drop(&mut self, drop: u64) {
        let Some(dropped) = self.drops.get_mut(&drop) else {
            return;
        };
        match &mut dropped.stage {
            Stage::Looked(entries) => {
                let Some(Verdict { counts, notice }) = verdict(&dropped.pc, &self.access, entries)
                else {
                    return;
                };
                self.said.insert(drop, notice);
                if counts.open == 0 {
                    self.drops.remove(&drop);
                    return;
                }
                let entries = std::mem::take(entries);
                dropped.stage = Stage::Sending(counts);
                for entry in entries {
                    if let UploadStat::Ready { name, size } = entry.kind {
                        self.queue_upload(&name, size, entry.path, Some(drop));
                    }
                }
                self.pump();
            }
            Stage::Sending(counts) if counts.open == 0 => {
                let folder = match &self.list {
                    Some(Ok(list)) => Some(list.folder.as_str()),
                    _ if counts.failed == 0
                        && (self.listing.is_some() || self.access == Access::Checking) =>
                    {
                        return;
                    }
                    _ => None,
                };
                self.said.insert(drop, counts.outcome(&dropped.pc, folder));
                self.drops.remove(&drop);
            }
            _ => {}
        }
    }

    /// Consume the association once, at the first terminal state (including a queued cancel).
    pub(super) fn count_upload(&mut self, id: u64) {
        let Some(t) = self.transfers.get(id).filter(|t| t.state.is_finished()) else {
            return;
        };
        let Some(drop) = self.sources.get_mut(&id).and_then(|s| s.drop.take()) else {
            return;
        };
        let Some(Dropped {
            stage: Stage::Sending(counts),
            ..
        }) = self.drops.get_mut(&drop)
        else {
            return;
        };
        match &t.state {
            State::Done { .. } => counts.arrived += 1,
            State::Failed { problem, .. } => counts.failed(tr(problem_text(*problem))),
            State::Cancelled => counts.failed(tr("Cancelled")),
            _ => unreachable!(),
        }
        counts.open -= 1;
        if counts.open == 0 {
            self.follow_drop(drop);
        }
    }
}

impl Files {
    pub fn follow(&mut self) {
        if let Some(page) = &mut self.page {
            page.poll();
        }
    }

    /// A fast transfer replaces its own pending start notice before the next frame.
    pub fn take_said(&mut self) -> Option<String> {
        self.page.as_mut()?.said.pop_first().map(|(_, text)| text)
    }
}

#[cfg(test)]
mod tests;
