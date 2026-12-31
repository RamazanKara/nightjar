//! A single Pause and play choice belongs to the verified PC and the selected app.
//! Never save it with a launch spec, print it, or reuse it during recovery.

use nightjar_policy::http::AppControl;
use nightjar_policy::quick_suspend::PauseOffer;

use super::{App, AppRole, Feature, HostClient, LaunchIntent, PlayingOn, Request, ServerInfo, tr};

#[derive(PartialEq, Eq)]
pub struct PauseStart {
    pc: String,
    app: i32,
    install: String,
    name: String,
    offer: PauseOffer,
}

impl PauseStart {
    fn new(pc: &str, app: &App, offer: PauseOffer) -> Self {
        Self {
            pc: pc.to_owned(),
            app: app.id,
            install: app.uuid.clone(),
            name: app.name.clone(),
            offer,
        }
    }

    pub fn title(&self) -> &str {
        &self.offer.title
    }

    pub(super) fn recheck(&self, current: Option<&Self>) -> Result<String, String> {
        if current == Some(self) {
            Ok(self.offer.generation.clone())
        } else {
            Err(unavailable())
        }
    }
}

pub(super) fn unavailable() -> String {
    tr("The PC can’t keep both games open right now.").to_owned()
}

fn eligible(intent: LaunchIntent, app: &App, recovering: bool) -> bool {
    !recovering
        && LaunchIntent {
            ask_first: false,
            ..intent
        } == LaunchIntent::default()
        && app.id > 0
        && app.control == AppControl::None
        && app.role(false) == AppRole::Stream
}

/// Read on a replacement prompt and once again when the player accepts. The PC
/// checks the generation and grants atomically when it receives the launch.
pub(super) fn read(
    request: &Request,
    client: &HostClient,
    info: &mut ServerInfo,
    played: Option<&PlayingOn>,
) -> Option<Box<PauseStart>> {
    if !eligible(request.intent, &request.app, request.recovery.is_some())
        || !info.paired
        || !info.capabilities.has(Feature::NativeApi)
    {
        return None;
    }
    let native = client.native_capabilities_with_files().ok()?;
    info.capabilities = info.capabilities.with_native(&native);
    let advertised = info.capabilities.has(Feature::PauseAndPlay);
    if !advertised {
        return None;
    }
    let offer = PauseOffer::from_status(advertised, client.quick_suspend().ok()?)?;
    if played.is_some_and(|p| p.app.title != offer.title) {
        return None;
    }
    Some(Box::new(PauseStart::new(
        &info.unique_id,
        &request.app,
        offer,
    )))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn game() -> App {
        App {
            id: 8,
            uuid: "install".into(),
            name: "Selected".into(),
            hdr_supported: false,
            host_index: None,
            art_version: String::new(),
            desktop: false,
            control: AppControl::None,
            monitor_resume: false,
        }
    }

    #[test]
    fn only_a_fresh_game_launch_can_offer_pause() {
        let picked = LaunchIntent {
            ask_first: true,
            ..Default::default()
        };
        assert!(eligible(picked, &game(), false));
        assert!(eligible(LaunchIntent::default(), &game(), false));
        assert!(!eligible(picked, &game(), true));
        for intent in [
            LaunchIntent {
                join_running: true,
                ..picked
            },
            LaunchIntent {
                continue_here: true,
                ..picked
            },
            LaunchIntent {
                resume_only: true,
                ..picked
            },
            LaunchIntent {
                confirm_replace: true,
                ..picked
            },
            LaunchIntent {
                control_tile: true,
                ..picked
            },
        ] {
            assert!(!eligible(intent, &game(), false));
        }
        assert!(!eligible(
            picked,
            &App {
                control: AppControl::Terminate,
                ..game()
            },
            false
        ));
        assert!(!eligible(picked, &App { id: 0, ..game() }, false));
    }

    #[test]
    fn missing_or_changed_offer_never_authorizes_a_launch() {
        use rubylight_native_api::quick_suspend::SuspendState;
        let offered = PauseOffer {
            state: SuspendState::Ready,
            title: "Running".into(),
            generation: "one".into(),
        };
        let initial = PauseStart::new("pc", &game(), offered.clone());
        assert!(initial.recheck(None).is_err());
        assert_eq!(initial.recheck(Some(&initial)).as_deref(), Ok("one"));
        for changed in [
            PauseStart::new("other", &game(), offered.clone()),
            PauseStart::new("pc", &App { id: 9, ..game() }, offered.clone()),
            PauseStart::new(
                "pc",
                &App {
                    uuid: "new".into(),
                    ..game()
                },
                offered.clone(),
            ),
            PauseStart::new(
                "pc",
                &App {
                    name: "Other".into(),
                    ..game()
                },
                offered.clone(),
            ),
            PauseStart::new(
                "pc",
                &game(),
                PauseOffer {
                    state: SuspendState::Suspended,
                    ..offered.clone()
                },
            ),
            PauseStart::new(
                "pc",
                &game(),
                PauseOffer {
                    generation: "two".into(),
                    ..offered.clone()
                },
            ),
            PauseStart::new(
                "pc",
                &game(),
                PauseOffer {
                    title: "Changed".into(),
                    ..offered
                },
            ),
        ] {
            assert!(initial.recheck(Some(&changed)).is_err());
        }
    }
}
