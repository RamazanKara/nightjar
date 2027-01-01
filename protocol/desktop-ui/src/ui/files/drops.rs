//! Files dropped onto a stream: they go through the PC's Files page like files chosen there, and
//! what becomes of each drop is said in one notice over the stream, or in the launcher once the
//! stream has ended. The PC is asked anew with every drop, so a permission given meanwhile counts.

use super::*;

/// One drop, until its last file has an answer.
pub(super) struct Dropped {
    /// The PC's name, as the notices say it.
    pc: String,
    stage: Stage,
}

enum Stage {
    /// A worker looks at the files.
    Looking,
    /// The files are known; what the PC allows may not be yet.
    Looked(Vec<StatedUpload>),
    /// The transfers this drop made.
    Sending(Vec<u64>),
}

/// What is said about a drop before anything is sent, and whether it is sent.
#[derive(Debug, PartialEq)]
pub(super) struct Verdict {
    pub(super) send: bool,
    pub(super) notice: String,
}

/// Decides about the files `entries` dropped onto the stream of `pc`. None while the PC has not
/// answered yet.
pub(super) fn verdict(pc: &str, access: &Access, entries: &[StatedUpload]) -> Option<Verdict> {
    let refused = match access {
        Access::Checking => return None,
        Access::Failed(e) => Some(trf("Could not ask the PC: {}", &[e])),
        Access::Known { upload, download } => {
            cannot_send(*upload, *download).map(|why| tr(why).to_owned())
        }
    };
    if let Some(notice) = refused {
        return Some(Verdict {
            send: false,
            notice,
        });
    }
    let (mut names, mut folders, mut unread) = (Vec::new(), false, Vec::new());
    for entry in entries {
        match &entry.kind {
            UploadStat::Ready { name, .. } => names.push(name),
            UploadStat::NotFile => folders = true,
            UploadStat::Failed(e) => unread.push((file_name(&entry.path), e)),
        }
    }
    let mut lines = Vec::new();
    match names.as_slice() {
        [] => {}
        [name] => lines.push(trf("Sending {0} to {1}", &[name, &pc])),
        more => lines.push(trf("Sending {0} files to {1}", &[&more.len(), &pc])),
    }
    if folders {
        lines.push(tr("Only files can be sent, not folders.").to_owned());
    }
    match unread.as_slice() {
        [] => {}
        [(name, e)] => lines.push(trf("{} was not sent: {}", &[name, e])),
        more => lines.push(trf("Files not sent: {0}. {1}", &[&more.len(), more[0].1])),
    }
    Some(Verdict {
        send: !names.is_empty(),
        notice: lines.join("\n"),
    })
}

/// What is said once every file of a drop has an answer: `files` by their names here, `folder`
/// where they are on `pc`. None when there is nothing to say: the player cancelled them.
pub(super) fn outcome(pc: &str, files: &[(&str, &State)], folder: Option<&str>) -> Option<String> {
    let mut lines = Vec::new();
    if files.iter().any(|(_, s)| matches!(s, State::Done { .. })) {
        lines.push(match folder {
            Some(folder) => trf("Sent, in {}", &[&folder]),
            None => trf("Sent to {}", &[&pc]),
        });
    }
    let failed: Vec<(&str, Problem)> = files
        .iter()
        .filter_map(|(name, state)| match state {
            State::Failed { problem, .. } => Some((*name, *problem)),
            _ => None,
        })
        .collect();
    match failed.as_slice() {
        [] => {}
        [(name, problem)] => lines.push(trf(
            "{} was not sent: {}",
            &[name, &tr(problem_text(*problem))],
        )),
        more => lines.push(trf(
            "Files not sent: {0}. {1}",
            &[&more.len(), &tr(problem_text(more[0].1))],
        )),
    }
    (!lines.is_empty()).then(|| lines.join("\n"))
}

impl Page {
    /// Sends the files dropped onto the stream of this PC, named `pc`, once the PC said that this
    /// device may.
    pub fn send_dropped(&mut self, paths: Vec<PathBuf>, pc: &str) {
        if paths.is_empty() {
            return;
        }
        self.check_again();
        self.drops_made += 1;
        let drop = self.drops_made;
        match self.spawn("files stat", move || Event::Dropped {
            drop,
            entries: look_at(paths),
        }) {
            Ok(()) => {
                let (pc, stage) = (pc.to_owned(), Stage::Looking);
                self.drops.insert(drop, Dropped { pc, stage });
            }
            Err(e) => self.said.push(e),
        }
    }

    pub(super) fn looked_at_drop(&mut self, drop: u64, entries: Vec<StatedUpload>) {
        if let Some(dropped) = self.drops.get_mut(&drop) {
            dropped.stage = Stage::Looked(entries);
        }
    }

    /// Takes each drop as far as the reports so far let it.
    pub(super) fn follow_drops(&mut self) {
        for (drop, mut dropped) in std::mem::take(&mut self.drops) {
            if !self.follow_drop(&mut dropped) {
                self.drops.insert(drop, dropped);
            }
        }
    }

    /// True once all is said about `dropped`.
    fn follow_drop(&mut self, dropped: &mut Dropped) -> bool {
        match &mut dropped.stage {
            Stage::Looking => false,
            Stage::Looked(entries) => {
                let Some(verdict) = verdict(&dropped.pc, &self.access, entries) else {
                    return false;
                };
                self.said.push(verdict.notice);
                if !verdict.send {
                    return true;
                }
                let sent = std::mem::take(entries)
                    .into_iter()
                    .filter_map(|entry| match entry.kind {
                        UploadStat::Ready { name, size } => {
                            Some(self.queue_upload(&name, size, entry.path))
                        }
                        _ => None,
                    })
                    .collect();
                dropped.stage = Stage::Sending(sent);
                self.pump();
                false
            }
            Stage::Sending(ids) => {
                // One that "Clear finished" took off the list had its answer.
                let files: Vec<(&str, &State)> = ids
                    .iter()
                    .filter_map(|id| self.transfers.get(*id))
                    .map(|t| (t.local_name.as_str(), &t.state))
                    .collect();
                if !files.iter().all(|(_, state)| state.is_finished()) {
                    return false;
                }
                let folder = match &self.list {
                    Some(Ok(list)) => Some(list.folder.as_str()),
                    // The folder's name is on its way.
                    _ if self.listing.is_some() || self.access == Access::Checking => return false,
                    _ => None,
                };
                let said = outcome(&dropped.pc, &files, folder);
                self.said.extend(said);
                true
            }
        }
    }
}

impl Files {
    /// Takes in what the workers reported while a stream plays and no page is drawn.
    pub fn follow(&mut self) {
        if let Some(page) = &mut self.page {
            page.poll();
        }
    }

    /// What there is to say about dropped files, once.
    pub fn take_said(&mut self) -> Option<String> {
        let said = std::mem::take(&mut self.page.as_mut()?.said);
        (!said.is_empty()).then(|| said.join("\n"))
    }
}

#[cfg(test)]
mod tests;
