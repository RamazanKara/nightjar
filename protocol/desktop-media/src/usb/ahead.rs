//! The devices that come along are on the PC before the game: they attach over HTTPS before the
//! launch, which waits for them a few seconds at most, and the stream goes on with them.
//!
//! While the launcher is still in front, the system may ask what it asks each time (Linux's
//! password, Windows' administrator prompt): the player said yes to the device and the card told
//! them so. Over a running stream nothing brings such a prompt up by itself ([`super::auto`]).

use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::time::{Duration, Instant};

use nightjar_core::http::native_api::usb::{ATTACH_VERSION, UsbHostState};
use nightjar_core::http::{HostClient, NativeCapabilities};
use nightjar_core::usb::{Forwarder, Phase};
use nightjar_policy::usb_devices::Stand;

use super::Panel;
use crate::config::Settings;
use crate::strings::trf;

/// How long the launch waits for the devices.
const LAUNCH_WAIT: Duration = Duration::from_secs(5);
/// How long somebody has for the system's own question, which does not count as waiting: a game
/// that starts under it would get the password.
const PROMPT_WAIT: Duration = Duration::from_secs(60);
/// A device that is not even being opened after this is not coming.
const UNSEEN: Duration = Duration::from_millis(1500);
const LOOK: Duration = Duration::from_millis(20);

/// A device that is plugged in here and comes along with the next stream.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Coming {
    pub busid: String,
    pub name: String,
    /// The system asks for a password or administrator rights each time.
    pub asks: bool,
}

/// What a launch brings to the PC.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Along {
    pub devices: Vec<Coming>,
    /// The models that come along with this stream only.
    pub once: Vec<String>,
}

/// Whether the PC takes devices before a launch.
fn takes_ahead(native: Option<&NativeCapabilities>) -> bool {
    native
        .and_then(|native| native.capabilities.usb.as_ref())
        .is_some_and(|usb| usb.version >= ATTACH_VERSION && usb.state == UsbHostState::Ready)
}

impl Panel {
    /// Starts attaching what comes along, or None when nothing does or the PC takes devices only
    /// in a stream: then nothing is asked and nothing waits.
    pub fn ahead(
        host: &Arc<HostClient>,
        native: Option<&NativeCapabilities>,
        settings: &Settings,
        along: &Along,
    ) -> Option<Self> {
        if along.devices.is_empty() || settings.no_usb_devices || !takes_ahead(native) {
            return None;
        }
        Some(Self::bringing(
            Forwarder::ahead(host.clone(), || {}),
            settings.usb_auto_forwarding,
            (settings.usb_auto.clone(), settings.usb_ignored.clone()),
            along.once.clone(),
            true,
        ))
    }

    /// Waits until every device of `coming` is on the PC or will not get there, and answers what
    /// to tell the player about the ones the game starts without. `began`: when they were started.
    pub fn settle(
        &self,
        coming: &[Coming],
        began: Instant,
        stop: &dyn Fn() -> bool,
    ) -> Vec<String> {
        self.settle_within(coming, began, (LAUNCH_WAIT, PROMPT_WAIT), stop)
    }

    pub(super) fn settle_within(
        &self,
        coming: &[Coming],
        began: Instant,
        (wait, prompt): (Duration, Duration),
        stop: &dyn Fn() -> bool,
    ) -> Vec<String> {
        let mut wait = wait.saturating_sub(began.elapsed());
        let mut prompt = prompt;
        loop {
            let (mut pending, mut asking) = (false, false);
            for device in coming {
                match self.stand(&device.busid).0 {
                    Stand::OnItsWay => {
                        pending = true;
                        asking |= device.asks && self.opening().busids.contains(&device.busid);
                    }
                    Stand::Here => pending |= began.elapsed() < UNSEEN,
                    _ => {}
                }
            }
            let left = if asking { &mut prompt } else { &mut wait };
            if !pending || left.is_zero() || stop() {
                break;
            }
            let slept = Instant::now();
            std::thread::sleep(LOOK.min(*left));
            *left = left.saturating_sub(slept.elapsed());
        }
        self.prompts.store(false, Ordering::Release);
        coming
            .iter()
            .filter_map(|device| self.missing(device))
            .collect()
    }

    fn missing(&self, device: &Coming) -> Option<String> {
        match self.stand(&device.busid) {
            (Stand::OnPc, _) => None,
            (Stand::Failed | Stand::Waiting, Some(why)) => Some(format!("{}: {why}", device.name)),
            _ => Some(trf(
                "{} is not on the PC yet. The game starts without it.",
                &[&device.name],
            )),
        }
    }

    /// The stream is up and goes on with the devices.
    pub fn join(&self, session: &nightjar_core::session::Session) {
        session.take_over_usb(&self.forwarder);
        // Somebody signed in at the PC while the game was starting.
        for waited in self.attachments() {
            if waited.phase == Phase::Ready {
                self.open_again(waited);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn native(usb: &str) -> NativeCapabilities {
        serde_json::from_str(&format!(
            "{{\"api_version\":1,\"host\":{{\"name\":\"PC\",\"version\":\"8.4.0\",\"unique_id\":\"uid\"}},\"features\":[\"usb\"],\
             \"permissions\":{{\"list\":true,\"view\":true,\"launch\":true,\"host_control\":false,\"usb\":true}}{usb}}}"
        ))
        .expect("the answer parses")
    }

    fn coming(busid: &str, asks: bool) -> Coming {
        Coming {
            busid: busid.into(),
            name: format!("Wheel {busid}"),
            asks,
        }
    }

    fn panel() -> Panel {
        let forwarder = Forwarder::new(|_| Ok(()), |_| Err("unused".into()), || {});
        Panel::bringing(forwarder, true, (Vec::new(), Vec::new()), Vec::new(), true)
    }

    fn settle(panel: &Panel, coming: &[Coming], wait: u64, prompt: u64) -> (Vec<String>, u64) {
        let began = Instant::now();
        let limits = (Duration::from_millis(wait), Duration::from_millis(prompt));
        let missing = panel.settle_within(coming, began, limits, &|| false);
        (missing, began.elapsed().as_millis() as u64)
    }

    /// No panel is no request, no thread and no wait: the launch goes out as it always did.
    #[test]
    fn a_launch_without_usb_devices_asks_and_waits_for_nothing() {
        // Nobody listens there, and nobody is called.
        let host = Arc::new(HostClient::new_unauthenticated("127.0.0.1", 9, "uid").unwrap());
        let ready = native(",\"usb\":{\"version\":3,\"state\":\"ready\"}");
        let settings = Settings::default();
        let nothing = Along::default();
        let wheel = Along {
            devices: vec![coming("0-0", false)],
            once: Vec::new(),
        };
        let ahead = |native: Option<&NativeCapabilities>, settings: &Settings, along: &Along| {
            Panel::ahead(&host, native, settings, along).is_some()
        };
        assert!(
            !ahead(Some(&ready), &settings, &nothing),
            "nothing comes along"
        );
        assert!(ahead(Some(&ready), &settings, &wheel));
        // A PC that takes devices only in a stream, or that is not ready, starts as before.
        assert!(!ahead(None, &settings, &wheel));
        for usb in [
            "",
            ",\"usb\":{\"version\":2,\"state\":\"ready\"}",
            ",\"usb\":{\"version\":3,\"state\":\"needs_setup\"}",
        ] {
            let pc = native(usb);
            assert!(!ahead(Some(&pc), &settings, &wheel), "{usb}");
        }
        let kept = Settings {
            no_usb_devices: true,
            ..Default::default()
        };
        assert!(
            !ahead(Some(&ready), &kept, &wheel),
            "this game keeps them here"
        );
    }

    #[test]
    fn a_slow_device_holds_the_launch_only_for_its_time_and_is_named() {
        let panel = panel();
        panel.opening().busids.push("1-2".into());
        let (missing, took) = settle(&panel, &[coming("1-2", false)], 200, 5_000);
        assert_eq!(
            missing,
            ["Wheel 1-2 is not on the PC yet. The game starts without it."]
        );
        assert!((200..2_000).contains(&took), "{took} ms");
        assert!(
            !panel.prompts.load(Ordering::Acquire),
            "nothing asks over the game"
        );
    }

    #[test]
    fn a_failed_device_says_why_and_holds_nothing_up() {
        let panel = panel();
        panel
            .opening()
            .failed
            .insert("1-2".into(), "Another program has it.".into());
        let (missing, took) = settle(&panel, &[coming("1-2", false)], 5_000, 5_000);
        assert_eq!(missing, ["Wheel 1-2: Another program has it."]);
        assert!(took < 1_000, "{took} ms");
    }

    /// A game that starts under the system's question would get the password.
    #[test]
    fn the_time_for_the_systems_question_does_not_count() {
        let panel = Arc::new(panel());
        panel.opening().busids.push("1-2".into());
        let answered = panel.clone();
        let person = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(400));
            let mut opening = answered.opening();
            opening.busids.clear();
            opening.failed.insert("1-2".into(), "Cancelled.".into());
        });
        let (missing, took) = settle(&panel, &[coming("1-2", true)], 50, 5_000);
        person.join().unwrap();
        assert_eq!(missing, ["Wheel 1-2: Cancelled."]);
        assert!(took >= 400, "{took} ms");
        // Nobody in front of it: the game starts all the same.
        panel.opening().busids.push("1-2".into());
        let (_, took) = settle(&panel, &[coming("1-2", true)], 50, 200);
        assert!((200..2_000).contains(&took), "{took} ms");
    }

    #[test]
    fn a_cancelled_launch_waits_no_longer() {
        let panel = panel();
        panel.opening().busids.push("1-2".into());
        let began = Instant::now();
        panel.settle(&[coming("1-2", false)], began, &|| true);
        assert!(began.elapsed() < Duration::from_secs(1));
    }
}
