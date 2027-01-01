//! USB devices on the native API: Set up (`/api/native/v1/usb/setup`), the messages of a device
//! that is attached before the launch (`POST /api/native/v1/usb/attach`), and the USB tunnel
//! (`GET /api/native/v1/usb/tunnel`, feature `usb`), the connection one forwarded device's
//! USB/IP runs over, opened with the token of a `TunnelReady`. Gate the tunnel on
//! `Feature::UsbForwarding`; `crate::usb` serves the device over it.

use super::native::{ACTION_READ_TIMEOUT, EMPTY_BODY, MAX_JSON_BYTES, error_of};
use super::native_api::PREFIX;
use super::native_api::usb::{UsbAttach, UsbAttachAnswer, UsbHostState, UsbSetup};
use super::transport::{self, Request, Timeouts};
use super::{Error, LONG_CONNECT_TIMEOUT, READ_TIMEOUT};
use rubylight_protocol::usb::{TOKEN_BYTES, UsbMessage};

pub use super::transport::Upgraded as UsbTunnel;

/// The tunnel's path under the native API prefix, its `Upgrade` value and its token header.
pub const TUNNEL_PATH: &str = "/usb/tunnel";
pub const UPGRADE: &str = "rubylight-usbip/1";
pub const TOKEN_HEADER: &str = "X-Rubylight-Usb-Token";

/// How often an installation is asked about, and how many times at most: ten minutes.
pub const SETUP_POLL: std::time::Duration = std::time::Duration::from_secs(2);
pub const SETUP_POLLS: u32 = 300;

/// Why Set up left the PC not ready.
#[derive(Debug)]
pub enum SetupFailure {
    /// The PC's installation failed, in the PC's words.
    Pc(String),
    /// Set up was refused, or the PC did not answer.
    Request(Error),
    /// The installation never ended.
    TimedOut,
}

/// Follows an installation `pressed` started until it is through. The PC's USB ports restart
/// meanwhile, and its network adapter may be on one, so a read may fail in between.
pub fn follow_setup(
    pressed: UsbSetup,
    polls: u32,
    mut read: impl FnMut() -> Result<UsbSetup, Error>,
    pause: impl Fn(),
) -> Result<UsbHostState, SetupFailure> {
    let mut last = Ok(pressed);
    for _ in 0..polls {
        match last {
            Ok(UsbSetup {
                state: UsbHostState::SettingUp,
                ..
            }) => {}
            Err(Error::Cancelled) => break,
            Err(_) => {}
            Ok(UsbSetup {
                state: UsbHostState::Ready | UsbHostState::NeedsRestart,
                ..
            }) => break,
            Ok(UsbSetup {
                error: Some(error), ..
            }) => return Err(SetupFailure::Pc(error)),
            Ok(_) => break,
        }
        pause();
        last = read();
    }
    match last {
        Ok(UsbSetup {
            state: UsbHostState::SettingUp,
            ..
        }) => Err(SetupFailure::TimedOut),
        Ok(setup) => Ok(setup.state),
        Err(error) => Err(SetupFailure::Request(error)),
    }
}

/// The paths as [`crate::http::Client`]'s calls name theirs.
const SETUP: &str = "usb/setup";
const ATTACH: &str = "usb/attach";

impl<P> crate::http::Client<P> {
    /// Where the PC stands with USB devices. Only when its capabilities have `usb`.
    pub fn usb_setup(&self) -> Result<UsbSetup, Error> {
        self.native(SETUP, None, MAX_JSON_BYTES, READ_TIMEOUT)
    }

    /// Presses Set up on the PC: it turns USB devices on, and installs its driver first where
    /// that is missing. Answers at once; [`crate::http::Client::usb_setup`] follows an installation.
    pub fn set_up_usb(&self) -> Result<UsbSetup, Error> {
        self.native(SETUP, Some(EMPTY_BODY), MAX_JSON_BYTES, ACTION_READ_TIMEOUT)
    }

    /// Sends `message` for the stream that `start` announces and answers what the PC has to say,
    /// oldest first. Without a message it only asks for that. Only for a PC whose capabilities
    /// have `usb` with at least [`ATTACH_VERSION`](super::native_api::usb::ATTACH_VERSION).
    pub(crate) fn usb_ahead(
        &self,
        start: &str,
        message: Option<&UsbMessage>,
    ) -> Result<Vec<UsbMessage>, Error> {
        let body = UsbAttach {
            start: start.to_owned(),
            message: message.and_then(UsbMessage::encode),
        };
        let body = serde_json::to_vec(&body).map_err(|e| Error::Malformed(e.to_string()))?;
        let answer: UsbAttachAnswer =
            self.native(ATTACH, Some(&body), MAX_JSON_BYTES, READ_TIMEOUT)?;
        let messages = answer.messages.iter();
        Ok(messages.filter_map(|m| UsbMessage::decode(m)).collect())
    }

    /// Opens the USB tunnel for the token of a `TunnelReady`, aborted when either this client or
    /// `cancel` cancels. A refusal is an [`Error::Api`]: `usb_disabled`, or `not_found` for an
    /// unknown, expired or already used token.
    pub(crate) fn open_usb_tunnel_cancellable(
        &self,
        token: &[u8; TOKEN_BYTES],
        cancel: &transport::Cancel,
    ) -> Result<UsbTunnel, Error> {
        if cancel.is_cancelled() {
            return Err(Error::Cancelled);
        }
        let path = format!("{}{TUNNEL_PATH}", PREFIX.trim_start_matches('/'));
        let target = self.url_target(&path, None);
        let request = Request {
            host: &self.host,
            port: self.https_port(true)?,
            target: &target,
            tls: Some(self.tls()?),
            timeouts: Timeouts {
                connect: LONG_CONNECT_TIMEOUT,
                read: Some(READ_TIMEOUT),
            },
            body_limit: 0,
        };
        let token = super::der::hex_encode(token).to_ascii_lowercase();
        match transport::upgrade(
            &request,
            &[&self.cancel, cancel],
            UPGRADE,
            &[(TOKEN_HEADER, &token)],
        )? {
            Ok(tunnel) => Ok(tunnel),
            Err(response) => Err(error_of(response, &path)),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::http::native_api::usb;

    #[test]
    fn an_installation_is_followed_to_its_end() {
        let answer = |state, error: Option<&str>| UsbSetup {
            state,
            error: error.map(Into::into),
        };
        let away = || Err(Error::NotFound("/usb/setup".into()));
        let follow = |pressed, answers: Vec<Result<UsbSetup, Error>>| {
            let mut answers = answers.into_iter();
            let end = follow_setup(pressed, 4, || answers.next().unwrap_or_else(away), || {});
            (end, answers.len())
        };
        let started = || answer(UsbHostState::SettingUp, None);
        // The driver was there: ready at once, and nothing is asked again.
        let (end, left) = follow(answer(UsbHostState::Ready, None), vec![Ok(started())]);
        assert!(matches!(end, Ok(UsbHostState::Ready)) && left == 1);
        // Its network adapter was on a USB port that restarted.
        let (end, _) = follow(
            started(),
            vec![Ok(started()), away(), Ok(answer(UsbHostState::Ready, None))],
        );
        assert!(matches!(end, Ok(UsbHostState::Ready)));
        let (end, _) = follow(
            started(),
            vec![Ok(answer(UsbHostState::NeedsRestart, None))],
        );
        assert!(matches!(end, Ok(UsbHostState::NeedsRestart)));
        // The PC's reason, at once.
        let failed = answer(UsbHostState::NeedsSetup, Some("The driver did not start."));
        let (end, left) = follow(started(), vec![Ok(failed), Ok(started())]);
        assert!(matches!(end, Err(SetupFailure::Pc(e)) if e == "The driver did not start."));
        assert_eq!(left, 1);
        // Never through, and never back.
        let (end, _) = follow(started(), (0..4).map(|_| Ok(started())).collect());
        assert!(matches!(end, Err(SetupFailure::TimedOut)));
        let (end, _) = follow(started(), vec![]);
        assert!(matches!(end, Err(SetupFailure::Request(_))));
    }

    #[test]
    fn the_routes_and_names_are_the_contracts() {
        assert_eq!(format!("/{SETUP}"), usb::SETUP_PATH);
        assert_eq!(format!("/{ATTACH}"), usb::ATTACH_PATH);
        assert_eq!(TUNNEL_PATH, usb::TUNNEL_PATH);
        assert_eq!(UPGRADE, usb::UPGRADE);
        assert_eq!(TOKEN_HEADER, usb::TOKEN_HEADER);
    }
}
