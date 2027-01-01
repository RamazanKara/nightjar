//! Waking a PC, putting it to sleep, shutting it down or restarting it, and installing its update.
//!
//! Core token/state-machine logic lives in `nightjar_core::hosts::power` and
//! `nightjar_policy::hosts::power`; this module translates typed results into Desktop UI events and
//! localized strings (`en`/`trf`) cleanly.

use super::*;

pub use crate::hosts_model::UpdateStep;

pub use nightjar_core::hosts::power::{
    Handed, PcPowerFailure, PcPowerHost, PowerHost, SleepFailure, UpdateHost, pc_power_refusal,
};
use nightjar_core::http::native_api::usb::UsbHostState;
use nightjar_core::http::usb::{SETUP_POLL, SETUP_POLLS, SetupFailure, follow_setup};
use nightjar_policy::hosts::{
    PcPowerStepAction, SleepUnavailableReason, UPDATE_MAX_WAIT_MS, UPDATE_POLL_MS, UPDATE_WAIT_MS,
    UpdateStepAction,
};

pub enum SleepStep {
    /// The PC offers to sleep: confirm, then spend `token`, which the PC handed out at `at`.
    Offer { token: String, at: Handed },
    /// The PC took the request (202). It does not confirm that the PC suspended.
    Accepted,
}

pub enum PcPowerStep {
    /// The PC offers it: confirm, then spend `token`. `wake_from_off`: a wired wake target is
    /// ready, so the PC can likely be woken after a shutdown.
    Offer {
        token: String,
        at: Handed,
        wake_from_off: bool,
    },
    /// The PC took the request (202).
    Accepted,
    /// After the 202, Windows did not confirm it in time: the PC may still go down. The host's words.
    Unconfirmed(String),
}

impl SleepStep {
    pub(crate) fn into_ui(
        self,
        handed: &mut HashMap<u64, Handed>,
        ask: u64,
    ) -> crate::hosts_model::SleepStep {
        match self {
            Self::Offer { token, at } => {
                handed.insert(ask, at);
                crate::hosts_model::SleepStep::Offer {
                    token,
                    at: crate::hosts_model::Handed(at.at),
                }
            }
            Self::Accepted => crate::hosts_model::SleepStep::Accepted,
        }
    }
}

impl PcPowerStep {
    pub(crate) fn into_ui(
        self,
        handed: &mut HashMap<u64, Handed>,
        ask: u64,
    ) -> crate::hosts_model::PcPowerStep {
        match self {
            Self::Offer {
                token,
                at,
                wake_from_off,
            } => {
                handed.insert(ask, at);
                crate::hosts_model::PcPowerStep::Offer {
                    token,
                    at: crate::hosts_model::Handed(at.at),
                    wake_from_off,
                }
            }
            Self::Accepted => crate::hosts_model::PcPowerStep::Accepted,
            Self::Unconfirmed(s) => crate::hosts_model::PcPowerStep::Unconfirmed(s),
        }
    }
}

const UPDATE_WAIT: Duration = Duration::from_millis(UPDATE_WAIT_MS);
pub(super) const UPDATE_MAX_WAIT: Duration = Duration::from_millis(UPDATE_MAX_WAIT_MS);
const UPDATE_POLL: Duration = Duration::from_millis(UPDATE_POLL_MS);
const POWER_REFUSAL_POLL: Duration =
    Duration::from_millis(nightjar_policy::hosts::PC_POWER_REFUSAL_POLL_MS);
const POWER_REFUSAL_READS: u32 = nightjar_policy::hosts::PC_POWER_REFUSAL_READS as u32;
pub(super) const UPDATE_GONE: &str = en("The PC has no update to install.");
pub(super) const UPDATE_FAILED: &str = en("The update failed on the PC.");

pub(super) fn update_target(update: &HostUpdate) -> Result<String, String> {
    nightjar_core::hosts::power::update_target(update).map_err(|_| UPDATE_GONE.to_owned())
}

pub(super) fn follow_update(
    host: &impl UpdateHost,
    target: &str,
    polls: u32,
    most: u32,
    pause: impl Fn(),
    mut said: impl FnMut(UpdateStep),
) -> Result<UpdateStep, String> {
    match nightjar_core::hosts::power::follow_update(host, target, polls, most, pause, |reason| {
        said(UpdateStep::Waiting(reason));
    }) {
        UpdateStepAction::Back { version } => Ok(UpdateStep::Back(version)),
        UpdateStepAction::UpdateFailed { error } => {
            Err(error.unwrap_or_else(|| UPDATE_FAILED.to_owned()))
        }
        UpdateStepAction::CameBackOn {
            current_version,
            error,
        } => {
            let back = trf(
                "The PC came back on version {}; the update did not install.",
                &[&current_version],
            );
            Err(error.map_or(back.clone(), |e| format!("{back} {e}")))
        }
        UpdateStepAction::TimedOut { target } => Err(trf(
            "The PC did not come back with version {} in time.",
            &[&target],
        )),
        UpdateStepAction::Continue | UpdateStepAction::Waiting { .. } => {
            unreachable!("follow_update returns only terminal actions")
        }
    }
}

/// The PC's own words (with its title, next step and technical detail when it sent them), else
/// what failed.
pub(super) fn native_error(error: &nightjar_core::http::Error) -> String {
    match error.api_error().filter(|api| !api.message.is_empty()) {
        Some(api) => nightjar_desktop_config::host_error::host_text(api),
        None => describe(error),
    }
}

fn format_pc_power_failure(err: PcPowerFailure) -> String {
    match err {
        PcPowerFailure::Unavailable(reason) if reason.is_empty() => PC_POWER_BUSY.into(),
        PcPowerFailure::Unavailable(reason) => reason,
        PcPowerFailure::Transport(e) => native_error(&e),
    }
}

pub(super) fn pc_power_token(
    host: &impl PcPowerHost,
    action: PcPower,
) -> Result<PcPowerStep, String> {
    nightjar_core::hosts::power::pc_power_token(host, action)
        .map(|(token, at, wake_from_off)| PcPowerStep::Offer {
            token,
            at,
            wake_from_off,
        })
        .map_err(format_pc_power_failure)
}

pub(super) fn pc_power_confirmed(
    host: &impl PcPowerHost,
    action: PcPower,
    token: String,
    at: Handed,
) -> Result<PcPowerStep, String> {
    match nightjar_core::hosts::power::pc_power_confirmed(host, action, token, at) {
        Ok(PcPowerStepAction::Accepted) | Ok(_) => Ok(PcPowerStep::Accepted),
        Err(e) => Err(format_pc_power_failure(e)),
    }
}

fn format_sleep_failure(err: SleepFailure) -> String {
    match err {
        SleepFailure::Unavailable(SleepUnavailableReason::Unsupported) => SLEEP_UNSUPPORTED.into(),
        SleepFailure::Unavailable(SleepUnavailableReason::NotAllowed) => SLEEP_NOT_ALLOWED.into(),
        SleepFailure::Unavailable(SleepUnavailableReason::Busy) => SLEEP_BUSY.into(),
        SleepFailure::Refused { message, .. } if !message.is_empty() => message,
        SleepFailure::Refused { status, .. } => trf("The PC refused with status {}.", &[&status]),
        SleepFailure::Transport(e) => describe(&e),
    }
}

pub(super) fn sleep_token(host: &impl PowerHost) -> Result<(String, Handed), String> {
    nightjar_core::hosts::power::sleep_token(host).map_err(format_sleep_failure)
}

pub(super) fn sleep_confirmed(
    host: &impl PowerHost,
    token: String,
    at: Handed,
) -> Result<SleepStep, String> {
    nightjar_core::hosts::power::sleep_confirmed(host, token, at)
        .map(|()| SleepStep::Accepted)
        .map_err(format_sleep_failure)
}

/// Decides whether to request this computer's sleep after a Sleep both step came back.
/// Returns `Some(Ok(true))` when `sleep_local` was called, `Some(Ok(false))` when another local
/// power request is already running, `Some(Err(why))` when the remote PC accepted but this
/// computer has no sleep offer, and `None` when the remote PC did not accept (or this wasn't a
/// confirmed Sleep both).
pub(crate) fn sleep_both_local_step<O>(
    confirmed_both: bool,
    result: &Result<SleepStep, String>,
    local_offer: Option<O>,
    local_busy: bool,
    sleep_local: impl FnOnce(O),
) -> Option<Result<bool, String>> {
    if !confirmed_both || !matches!(result, Ok(SleepStep::Accepted)) {
        return None;
    }
    let Some(offer) = local_offer else {
        return Some(Err(crate::strings::tr(
            "This computer cannot be put to sleep right now.",
        )
        .to_owned()));
    };
    if local_busy {
        return Some(Ok(false));
    }
    sleep_local(offer);
    Some(Ok(true))
}

/// How `Hosts::start_wake` starts waking a PC.
pub enum WakeStart {
    /// Local network Wake-on-LAN loop (`Hosts::wake`).
    Lan,
    /// Away wake relay request running in a worker thread with live status updates.
    Relay { initial_status: String },
    /// Host offers away wake relay, but has no enrolled relay for this device.
    NoRelay { name: String },
    /// This device is on another network, where a wake signal rarely gets out to the PC, and
    /// nothing was sent: `body` says what works. The next start within [`WAKE_ANYWAY`] sends it.
    Away { body: String },
    /// Wake-on-LAN is turned off globally or for this PC.
    Disabled,
    /// Host is no longer listed.
    Missing,
}

/// How long after the words of [`WakeStart::Away`], or after a signal sent in spite of them, another
/// start counts as "send it anyway".
const WAKE_ANYWAY: std::time::Duration = std::time::Duration::from_secs(180);

impl Hosts {
    /// Whether Wake-on-LAN is allowed for `record`, honoring per-PC `wake_on_lan` overrides on top
    /// of the active global/profile setting.
    pub fn wake_on_lan_allowed(&self, record: &HostRecord) -> bool {
        let base = crate::config::Settings {
            wake_on_lan: self.wake_on_lan,
            ..crate::config::Settings::default()
        };
        record.settings(&base).wake_on_lan
    }

    /// Lets the next start for PC `id` send its signal from another network without the words
    /// first: an automatic start has nobody to press Retry, and a routed home network looks like
    /// another one.
    pub fn wake_from_anywhere(&mut self, id: u64) {
        self.wake_anyway = Some((id, Instant::now()));
    }

    pub fn start_wake(&mut self, id: u64, run: u64) -> WakeStart {
        self.start_wake_on(id, run, &super::wake_relay::own_subnets())
    }

    /// [`Self::start_wake`] for a device on the subnets `own`.
    pub(super) fn start_wake_on(
        &mut self,
        id: u64,
        run: u64,
        own: &[super::wake_relay::Subnet],
    ) -> WakeStart {
        use super::wake_relay::{self, WakePath};
        let Some(host) = self.get(id) else {
            return WakeStart::Missing;
        };
        if !self.wake_on_lan_allowed(&host.record) {
            return WakeStart::Disabled;
        }
        let offline = host.reach != Reach::Online;
        let on_network = wake_relay::on_pc_network_in(
            own,
            &wake_relay::pc_local_addresses(&host.record),
            &host.record.wake_broadcasts,
        );
        let kept = self.wake_relay_keys.get(&host.record.unique_id);
        let path = wake_relay::choose_wake_path(offline, on_network, kept.as_ref());
        if offline
            && host.record.can_wake()
            && matches!(path, WakePath::Lan | WakePath::NoRelay)
            && !super::away::wake_arrives(&host.record, own)
        {
            // A routed LAN looks like another network too, so the player can still have it sent.
            let now = Instant::now();
            let anyway = self.wake_anyway.is_some_and(|(pc, at)| {
                pc == id && now.saturating_duration_since(at) < WAKE_ANYWAY
            });
            let body = (!anyway).then(|| {
                wake_relay::away_message(
                    host.display_name(),
                    path == WakePath::NoRelay,
                    super::away::only_over_internet(&host.record),
                )
            });
            self.wake_anyway = Some((id, now));
            return body.map_or(WakeStart::Lan, |body| WakeStart::Away { body });
        }
        match path {
            WakePath::Lan => WakeStart::Lan,
            // A missing subnet hint can look like an away network.
            // As on Android, try the magic packets and show the relay hint on timeout.
            WakePath::NoRelay if host.record.can_wake() => WakeStart::Lan,
            WakePath::NoRelay => WakeStart::NoRelay {
                name: host.display_name().to_owned(),
            },
            WakePath::Relay(bundle) => {
                if host.record.can_wake() {
                    let record = host.record.clone();
                    let _ = std::thread::Builder::new()
                        .name("wake-lan-hint".into())
                        .spawn(move || {
                            let _ = crate::wol::wake(&record);
                        });
                }
                let initial_status =
                    self.spawn_away_wake(id, run, host.display_name().to_owned(), *bundle);
                WakeStart::Relay { initial_status }
            }
        }
    }

    pub fn start_away_wake_fallback(&mut self, id: u64, run: u64) -> Option<String> {
        let host = self.get(id)?;
        if !self.wake_on_lan_allowed(&host.record) {
            return None;
        }
        let super::wake_relay::KeptEntry::Relays(bundle) =
            self.wake_relay_keys.get(&host.record.unique_id)?
        else {
            return None;
        };
        if bundle.relays.is_empty() {
            return None;
        }
        Some(self.spawn_away_wake(id, run, host.display_name().to_owned(), bundle))
    }

    pub fn no_relay_hint(&self, id: u64) -> Option<String> {
        let host = self.get(id)?;
        match self.wake_relay_keys.get(&host.record.unique_id) {
            Some(super::wake_relay::KeptEntry::NoRelay) => {
                Some(super::wake_relay::no_relay_message(host.display_name()))
            }
            _ => None,
        }
    }

    #[cfg(test)]
    pub(crate) fn set_away_wake_runner(&mut self, runner: crate::hosts::AwayWakeRunner) {
        self.away_wake_runner = Some(runner);
    }

    pub fn cancel_wake(&mut self) {
        if let Some((_, _, cancel)) = self.wake_cancel.take() {
            cancel.store(true, std::sync::atomic::Ordering::Release);
        }
    }

    fn spawn_away_wake(
        &mut self,
        id: u64,
        run: u64,
        pc: String,
        bundle: nightjar_core::http::native_api::wake_relay::WakeRelayBundle,
    ) -> String {
        self.cancel_wake();
        let cancel = Arc::new(std::sync::atomic::AtomicBool::new(false));
        self.wake_cancel = Some((id, run, cancel.clone()));
        let initial = super::wake_relay::starting_message(&bundle);
        let sender = self.sender.clone();
        let waker = self.waker.clone();
        #[cfg(test)]
        let test_runner = self.away_wake_runner.clone();
        self.spawn("wake-relay", move || {
            if cancel.load(std::sync::atomic::Ordering::Acquire) {
                return Some(Event::WakeRelayDone {
                    id,
                    run,
                    name: pc,
                    outcome: super::wake_relay::Outcome::Cancelled,
                    relays: Vec::new(),
                });
            }
            let mut progress = |status: String| {
                let _ = sender.send(Event::WakeProgress { id, run, status });
                (waker)();
            };
            #[cfg(test)]
            let (outcome, relays) = if let Some(runner) = test_runner {
                runner(&bundle, &pc, &cancel, &mut progress)
            } else {
                super::wake_relay::run_away_wake(&bundle, &pc, &cancel, &mut progress)
            };
            #[cfg(not(test))]
            let (outcome, relays) =
                super::wake_relay::run_away_wake(&bundle, &pc, &cancel, &mut progress);
            Some(Event::WakeRelayDone {
                id,
                run,
                name: pc,
                outcome,
                relays,
            })
        });
        initial
    }

    pub fn wake(&self, id: u64, run: u64) {
        let Some(host) = self.get(id) else { return };
        if !self.wake_on_lan_allowed(&host.record) {
            let _ = self.sender.send(Event::Wake {
                id,
                run,
                result: Err(tr("Wake-on-LAN is turned off in Settings.").to_owned()),
            });
            (self.waker)();
            return;
        }
        let record = host.record.clone();
        self.spawn("wake", move || {
            Some(Event::Wake {
                id,
                run,
                result: crate::wol::wake(&record),
            })
        });
    }

    pub fn sleep_offer(&self, id: u64, ask: u64) {
        self.sleep_step(id, ask, false, false, |client| {
            sleep_token(client).map(|(token, at)| SleepStep::Offer { token, at })
        });
    }

    pub fn sleep(&self, id: u64, ask: u64, token: String, at: Handed, both: bool) {
        self.sleep_step(id, ask, true, both, move |client| {
            sleep_confirmed(client, token, at)
        });
    }

    fn sleep_step(
        &self,
        id: u64,
        ask: u64,
        confirmed: bool,
        both: bool,
        work: impl FnOnce(&HostClient) -> Result<SleepStep, String> + Send + 'static,
    ) {
        let Some(host) = self.get(id) else { return };
        let record = host.connect_record();
        let name = host.display_name().to_owned();
        let identity = self.identity.clone();
        self.spawn("sleep", move || {
            let result = identity
                .ok_or_else(|| {
                    en("Nightjar has no client identity yet. Restart Nightjar and try again.")
                        .to_owned()
                })
                .and_then(|identity| client_for(&identity, &record, &record.address))
                .and_then(|client| work(&client));
            Some(Event::Sleep {
                id,
                ask,
                name,
                confirmed,
                both,
                result,
            })
        });
    }

    pub fn pc_power_offer(&self, id: u64, ask: u64, action: PcPower) {
        self.pc_power_step(id, ask, action, false, move |client| {
            pc_power_token(client, action)
        });
    }

    pub fn pc_power(&self, id: u64, ask: u64, action: PcPower, token: String, at: Handed) {
        self.pc_power_step(id, ask, action, true, move |client| {
            pc_power_confirmed(client, action, token, at)
        });
    }

    fn pc_power_step(
        &self,
        id: u64,
        ask: u64,
        action: PcPower,
        confirmed: bool,
        work: impl FnOnce(&HostClient) -> Result<PcPowerStep, String> + Send + 'static,
    ) {
        let Some(host) = self.get(id) else { return };
        let record = host.connect_record();
        let name = host.display_name().to_owned();
        let identity = self.identity.clone();
        let sender = self.sender.clone();
        let waker = self.waker.clone();
        self.spawn("pc-power", move || {
            let Some(identity) = identity else {
                return Some(Event::PcPower {
                    id,
                    ask,
                    name,
                    action,
                    confirmed,
                    result: Err(en(
                        "Nightjar has no client identity yet. Restart Nightjar and try again.",
                    )
                    .to_owned()),
                });
            };
            let client = match client_for(&identity, &record, &record.address) {
                Ok(client) => client,
                Err(e) => {
                    return Some(Event::PcPower {
                        id,
                        ask,
                        name,
                        action,
                        confirmed,
                        result: Err(e),
                    });
                }
            };
            let result = work(&client);
            let follow = confirmed && matches!(result, Ok(PcPowerStep::Accepted));
            let _ = sender.send(Event::PcPower {
                id,
                ask,
                name: name.clone(),
                action,
                confirmed,
                result,
            });
            waker();
            if follow
                && let Some(refusal) = pc_power_refusal(&*client, POWER_REFUSAL_READS, || {
                    std::thread::sleep(POWER_REFUSAL_POLL);
                })
            {
                let message = match refusal {
                    LateRefusal::Refused(m) if !m.is_empty() => Err(m),
                    LateRefusal::Refused(_) => Err(PC_POWER_BUSY.into()),
                    LateRefusal::Unconfirmed(m) => Ok(PcPowerStep::Unconfirmed(m)),
                };
                return Some(Event::PcPower {
                    id,
                    ask,
                    name,
                    action,
                    confirmed: true,
                    result: message,
                });
            }
            None
        });
    }

    /// Presses Set up for USB devices on the PC, and says once more when an installation is through.
    pub fn set_up_usb(&self, id: u64) {
        let Some(host) = self.get(id) else { return };
        let record = host.connect_record();
        let name = host.display_name().to_owned();
        let Some(identity) = self.identity.clone() else {
            return;
        };
        let sender = self.sender.clone();
        let waker = self.waker.clone();
        self.spawn("usb-setup", move || {
            let result = client_for(&identity, &record, &record.address).and_then(|client| {
                let pressed = client.set_up_usb().map_err(|e| native_error(&e))?;
                if pressed.state == UsbHostState::SettingUp {
                    let _ = sender.send(Event::UsbSetup {
                        id,
                        name: name.clone(),
                        result: Ok(UsbHostState::SettingUp),
                    });
                    waker();
                }
                follow_setup(
                    pressed,
                    SETUP_POLLS,
                    || client.usb_setup(),
                    || std::thread::sleep(SETUP_POLL),
                )
                .map_err(|failure| match failure {
                    SetupFailure::Pc(error) => error,
                    SetupFailure::Request(error) => native_error(&error),
                    SetupFailure::TimedOut => {
                        tr("The PC did not finish in time. Its web UI shows more under Devices.")
                            .to_owned()
                    }
                })
            });
            Some(Event::UsbSetup { id, name, result })
        });
    }

    pub fn install_update(&self, id: u64) {
        let Some(host) = self.get(id) else { return };
        let record = host.connect_record();
        let name = host.display_name().to_owned();
        let Some(identity) = self.identity.clone() else {
            return;
        };
        let sender = self.sender.clone();
        let waker = self.waker.clone();
        self.spawn("host-update", move || {
            let client = match client_for(&identity, &record, &record.address) {
                Ok(client) => client,
                Err(e) => {
                    return Some(Event::HostUpdate {
                        id,
                        name,
                        result: Err(e),
                    });
                }
            };
            let target = match client
                .install_host_update()
                .map_err(|e| native_error(&e))
                .and_then(|u| update_target(&u))
            {
                Ok(target) => target,
                Err(e) => {
                    return Some(Event::HostUpdate {
                        id,
                        name,
                        result: Err(e),
                    });
                }
            };
            let _ = sender.send(Event::HostUpdate {
                id,
                name: name.clone(),
                result: Ok(UpdateStep::Started(target.clone())),
            });
            waker();
            let polls = (UPDATE_WAIT.as_secs() / UPDATE_POLL.as_secs()) as u32;
            let most = (UPDATE_MAX_WAIT.as_secs() / UPDATE_POLL.as_secs()) as u32;
            let result = follow_update(
                &*client,
                &target,
                polls,
                most,
                || std::thread::sleep(UPDATE_POLL),
                |step| {
                    let _ = sender.send(Event::HostUpdate {
                        id,
                        name: name.clone(),
                        result: Ok(step),
                    });
                    waker();
                },
            );
            Some(Event::HostUpdate { id, name, result })
        });
    }
}
