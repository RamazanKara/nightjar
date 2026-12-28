//! Settings → App → Save a backup and Restore a backup: the file dialogs and the work off the UI
//! thread, between the dialogs (`ui/dialogs/backup_dialogs.rs`), the files
//! (`config::backup`) and the encryption (`nightjar_core::backup`).

use std::path::{Path, PathBuf};

use nightjar_core::backup::{self, BackupError};
use nightjar_core::hosts::IdentityFile;
use nightjar_core::http::ClientIdentity;

use super::*;
use crate::config::backup::{Contents, ContentsError, RestoreError, collect};

/// Where a backup or a restore stands.
#[derive(Default)]
pub(crate) enum BackupStep {
    #[default]
    Idle,
    /// The player says where the backup goes.
    Placing {
        password: String,
        pairings: bool,
        file: sdl::FileChoice,
    },
    Saving(Receiver<Result<(), String>>),
    /// The player looks for the backup to restore.
    Choosing(sdl::FileChoice),
    /// The file was read; the dialog asks for its password.
    Locked(Arc<String>),
    Opening(Arc<String>, Receiver<Result<Contents, OpenError>>),
    /// Open, until the player says yes or no.
    Open(Contents),
}

pub(crate) enum OpenError {
    Envelope(BackupError),
    Contents(ContentsError),
}

impl OpenError {
    fn words(&self) -> &'static str {
        match self {
            Self::Envelope(BackupError::WrongPassword) => {
                tr("The password is wrong, or the file was changed.")
            }
            Self::Envelope(BackupError::Newer) | Self::Contents(ContentsError::Newer) => {
                tr("This backup is from a newer Nightjar. Update Nightjar first.")
            }
            Self::Contents(ContentsError::OtherApp) => {
                tr("This backup is from Nightjar for Android. Its settings don’t fit here.")
            }
            Self::Envelope(_) | Self::Contents(ContentsError::Damaged) => {
                tr("This file is not a Nightjar backup, or it is damaged.")
            }
        }
    }
}

/// Saves a backup of the folder `dir` as the file `to` with `write`. It counts as saved once it was
/// read from there again and opens: the player may give the old device away after it.
fn save(
    dir: &Path,
    to: &Path,
    password: &str,
    pairings: bool,
    write: impl Fn(&Path, &[u8]) -> std::io::Result<()>,
) -> Result<(), String> {
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |since| since.as_millis() as u64);
    let plain = collect(dir, pairings, VERSION, now).map_err(|e| e.to_string())?;
    let sealed = backup::seal(&plain, password).map_err(|e| format!("{e:?}"))?;
    write(to, sealed.as_bytes()).map_err(|e| format!("{}: {e}", to.display()))?;
    let there = read(to)?;
    let opens = if there == sealed {
        unlock(&there, password).map(drop)
    } else {
        Err(OpenError::Contents(ContentsError::Damaged))
    };
    opens.map_err(|e| format!("{}: {}", to.display(), e.words()))
}

fn read(path: &Path) -> Result<String, String> {
    use std::io::Read as _;
    let mut text = String::new();
    std::fs::File::open(path)
        .and_then(|file| {
            file.take(backup::MAX_FILE_BYTES as u64 + 1)
                .read_to_string(&mut text)
        })
        .map_err(|e| format!("{}: {e}", path.display()))?;
    Ok(text)
}

fn unlock(text: &str, password: &str) -> Result<Contents, OpenError> {
    let plain = backup::open(text, password).map_err(OpenError::Envelope)?;
    Contents::parse(&plain, fits).map_err(OpenError::Contents)
}

/// Whether Nightjar can start with this pairing key.
fn fits(identity: &IdentityFile) -> bool {
    ClientIdentity::from_pem(
        identity.unique_id.as_str(),
        &identity.certificate_pem,
        &identity.private_key_pem,
    )
    .is_ok()
}

/// Where the backup goes: the chosen name with the ending Android gives and looks for, which some
/// file dialogs leave off. A file of that longer name is one the dialog never asked about, so it is
/// left alone. A Flatpak (`sandboxed`) writes the very file its portal gave: one of any other name
/// can be written beside it, and never reaches the player's folder.
fn target(path: PathBuf, sandboxed: bool) -> PathBuf {
    let named = path.with_extension("njbackup");
    if sandboxed || path.extension().is_some() || named.exists() {
        path
    } else {
        named
    }
}

/// What a player reads when the restore they asked for did not happen at this start.
pub(crate) fn restore_failed(error: &RestoreError) -> (&'static str, String) {
    let state = if error.as_before {
        tr("Settings and PCs are as they were. Restore the backup again.")
    } else {
        tr(
            "Some files already hold the backup’s contents. Their earlier versions are beside them in Nightjar’s settings folder and end in .before-restore.",
        )
    };
    (
        tr("Could not restore the backup"),
        format!("{state}\n{}", error.why),
    )
}

impl App {
    pub(crate) fn backup_command(&mut self, command: Command) {
        match command {
            Command::Backup => self.launcher.ask(Dialog::BackupSave {
                password: String::new(),
                pairings: false,
                error: None,
            }),
            Command::SaveBackup { password, pairings } => {
                self.backup = BackupStep::Placing {
                    password,
                    pairings,
                    file: sdl::choose_backup_file(self.window, true),
                };
            }
            Command::ChooseBackup => {
                self.backup = BackupStep::Choosing(sdl::choose_backup_file(self.window, false));
            }
            Command::OpenBackup { password } => {
                let BackupStep::Locked(text) = &self.backup else {
                    return;
                };
                let text = text.clone();
                let (sender, answer) = channel();
                let (sealed, waker) = (text.clone(), self.waker.clone());
                std::thread::spawn(move || {
                    let _ = sender.send(unlock(&sealed, &password));
                    waker();
                });
                self.backup = BackupStep::Opening(text, answer);
            }
            Command::RestoreBackup { pairings } => {
                let BackupStep::Open(contents) = std::mem::take(&mut self.backup) else {
                    return;
                };
                match contents.stage(self.store.dir(), pairings) {
                    Ok(()) => {
                        eprintln!("nightjar: a restore waits for the next start");
                        self.running = false;
                    }
                    Err(e) => self
                        .launcher
                        .message(tr("Could not restore the backup"), e.to_string()),
                }
            }
            _ => {}
        }
    }

    /// Takes the answers of the file dialogs and the workers. True when something changed.
    pub(crate) fn backup_step(&mut self) -> bool {
        let next = match &self.backup {
            BackupStep::Idle => return false,
            BackupStep::Placing {
                password,
                pairings,
                file,
            } => {
                let Ok(chosen) = file.try_recv() else {
                    return false;
                };
                match chosen {
                    Ok(Some(path)) => {
                        let (password, pairings) = (password.clone(), *pairings);
                        // What was changed on an open settings page belongs to the backup.
                        if let Some(command) = self.launcher.screen.save_command() {
                            self.command(command);
                        }
                        self.save_hosts();
                        // Also what still waits for another window to finish its save.
                        if self.store.finish_saves().is_err() {
                            self.save_failed();
                        }
                        let (sender, answer) = channel();
                        let (dir, waker) = (self.store.dir().to_owned(), self.waker.clone());
                        std::thread::spawn(move || {
                            let sandboxed =
                                cfg!(target_os = "linux") && Path::new("/.flatpak-info").exists();
                            let to = target(path, sandboxed);
                            // Whole or not at all, so a full disk doesn't cost the backup that
                            // was there before.
                            let write = config::write_private;
                            let _ = sender.send(save(&dir, &to, &password, pairings, write));
                            waker();
                        });
                        BackupStep::Saving(answer)
                    }
                    Ok(None) => BackupStep::Idle,
                    Err(e) => {
                        self.launcher.message(tr("File dialog unavailable"), e);
                        BackupStep::Idle
                    }
                }
            }
            BackupStep::Saving(answer) => {
                let Ok(result) = answer.try_recv() else {
                    return false;
                };
                match result {
                    Ok(()) => self.launcher.toast(tr("Backup saved.")),
                    Err(e) => self.launcher.notify(tr("Could not save the backup"), e),
                }
                BackupStep::Idle
            }
            BackupStep::Choosing(file) => {
                let Ok(chosen) = file.try_recv() else {
                    return false;
                };
                match chosen {
                    Ok(Some(path)) => match read(&path) {
                        Ok(text) => {
                            self.launcher.ask(Dialog::BackupOpen {
                                password: String::new(),
                                error: None,
                            });
                            BackupStep::Locked(Arc::new(text))
                        }
                        Err(e) => {
                            self.launcher.message(tr("Could not open the backup"), e);
                            BackupStep::Idle
                        }
                    },
                    Ok(None) => BackupStep::Idle,
                    Err(e) => {
                        self.launcher.message(tr("File dialog unavailable"), e);
                        BackupStep::Idle
                    }
                }
            }
            BackupStep::Opening(text, answer) => {
                let Ok(result) = answer.try_recv() else {
                    return false;
                };
                match result {
                    Ok(contents) => {
                        self.launcher.ask(Dialog::BackupReview {
                            pcs: contents.pcs(),
                            assistants: contents.assistants(&self.launcher.settings),
                            has_pairings: contents.has_pairings(),
                            pairings: false,
                        });
                        BackupStep::Open(contents)
                    }
                    Err(e @ OpenError::Envelope(BackupError::WrongPassword)) => {
                        self.launcher.ask(Dialog::BackupOpen {
                            password: String::new(),
                            error: Some(e.words().to_owned()),
                        });
                        BackupStep::Locked(text.clone())
                    }
                    Err(e) => {
                        self.launcher
                            .message(tr("Could not open the backup"), e.words());
                        BackupStep::Idle
                    }
                }
            }
            // Cancelled: the opened backup, maybe with its key, doesn't stay in memory.
            BackupStep::Locked(_) if !matches!(self.launcher.dialog, Dialog::BackupOpen { .. }) => {
                BackupStep::Idle
            }
            BackupStep::Open(_) if !matches!(self.launcher.dialog, Dialog::BackupReview { .. }) => {
                BackupStep::Idle
            }
            BackupStep::Locked(_) | BackupStep::Open(_) => return false,
        };
        self.backup = next;
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_backup_travels_from_one_folder_to_another_through_its_file() {
        let root = std::env::temp_dir().join(format!("nightjar-app-backup-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let (old, new) = (root.join("old"), root.join("new"));
        std::fs::create_dir_all(&old).unwrap();
        std::fs::create_dir_all(&new).unwrap();
        std::fs::write(
            old.join("settings.json"),
            r#"{"fps":90,"client_command_start":"local-start","client_command_end":"local-end"}"#,
        )
        .unwrap();
        let file = target(root.join("mine"), false);
        assert!(file.ends_with("mine.njbackup"));
        save(&old, &file, "long enough", false, config::write_private).unwrap();
        // The dialog asked about "mine", not about the backup that is there now.
        assert!(target(root.join("mine"), false).ends_with("mine"));

        let text = read(&file).unwrap();
        assert!(!text.contains("fps"));
        let wrong = unlock(&text, "another one").err().unwrap();
        assert!(matches!(
            wrong,
            OpenError::Envelope(BackupError::WrongPassword)
        ));
        unlock(&text, "long enough")
            .ok()
            .unwrap()
            .stage(&new, false)
            .unwrap();
        assert!(config::backup::apply_pending(&new).unwrap());
        let settings = std::fs::read_to_string(new.join("settings.json")).unwrap();
        assert!(settings.contains("90"));
        assert!(!settings.contains("client_command") && !settings.contains("local-"));
        let _ = std::fs::remove_dir_all(&root);
    }

    /// In a Flatpak a file beside the one the portal gave is written without an error and lost.
    #[test]
    fn a_flatpak_writes_the_very_file_the_player_chose() {
        for name in ["mine", "mine.njbackup", "my.backup"] {
            assert_eq!(target(PathBuf::from(name), true), PathBuf::from(name));
        }
    }

    #[test]
    fn a_backup_that_is_not_where_the_player_put_it_is_not_saved() {
        let root =
            std::env::temp_dir().join(format!("nightjar-app-backup-lost-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        std::fs::write(root.join("settings.json"), r#"{"fps":90}"#).unwrap();
        let file = root.join("mine.njbackup");
        let lost = |_: &Path, _: &[u8]| Ok(());
        assert!(save(&root, &file, "long enough", false, lost).is_err());
        let half = |to: &Path, bytes: &[u8]| std::fs::write(to, &bytes[..bytes.len() / 2]);
        assert!(save(&root, &file, "long enough", false, half).is_err());
        // An earlier backup with the same password is no sign of the new one.
        save(&root, &file, "long enough", false, config::write_private).unwrap();
        assert!(save(&root, &file, "long enough", false, lost).is_err());
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn a_failed_restore_says_whether_everything_is_as_before() {
        let words = |as_before| {
            restore_failed(&RestoreError {
                why: std::io::Error::other("the disk is full"),
                as_before,
            })
            .1
        };
        assert!(words(true).contains("as they were") && words(true).contains("the disk is full"));
        assert!(!words(false).contains("as they were") && words(false).contains(".before-restore"));
    }

    /// Nightjar refuses to start with a key it cannot use, so a backup must not bring one.
    #[test]
    fn a_backup_with_a_key_that_is_none_is_refused() {
        let sealed = |identity: &IdentityFile| {
            let plain = serde_json::json!({"schemaVersion": 1, "sections": {
                "desktopFiles": {"settings.json": {}}, "desktopIdentity": identity}});
            backup::seal(plain.to_string().as_bytes(), "long enough").unwrap()
        };
        let good = ClientIdentity::generate().unwrap();
        let other = ClientIdentity::generate().unwrap();
        let file = |certificate: &ClientIdentity, key: &str| IdentityFile {
            unique_id: certificate.unique_id().to_owned(),
            certificate_pem: certificate.certificate_pem().to_owned(),
            private_key_pem: key.to_owned(),
        };
        let whole = file(&good, good.private_key_pem());
        assert!(unlock(&sealed(&whole), "long enough").is_ok_and(|c| c.has_pairings()));
        for bad in [file(&good, "KEY"), file(&other, good.private_key_pem())] {
            assert!(matches!(
                unlock(&sealed(&bad), "long enough"),
                Err(OpenError::Contents(ContentsError::Damaged))
            ));
        }
    }
}
