//! Physical monitor privacy curtain native API operations for Java
//! (`session.privacy_curtain` and `session.privacy_curtain.set`): reads and live-toggles the
//! host's physical monitor privacy curtain (`off` / `blank` / `poster`). [`super::request`]
//! tries these before [`super::execute`].

use super::{argument_error, ok};
use nightjar_core::http::native_api::privacy_curtain::{
    PrivacyCurtainMode, PrivacyCurtainStatus, PrivacyCurtainToggleRequest,
};
use nightjar_core::http::{Error, HostClient};

/// The calls of `HostClient` privacy curtain makes, so dispatch is testable without a host.
pub trait PrivacyCurtainHost {
    fn privacy_curtain(&self) -> Result<PrivacyCurtainStatus, Error>;
    fn set_privacy_curtain(&self, mode: PrivacyCurtainMode) -> Result<PrivacyCurtainStatus, Error>;
}

impl PrivacyCurtainHost for HostClient {
    fn privacy_curtain(&self) -> Result<PrivacyCurtainStatus, Error> {
        HostClient::privacy_curtain(self)
    }

    fn set_privacy_curtain(&self, mode: PrivacyCurtainMode) -> Result<PrivacyCurtainStatus, Error> {
        HostClient::set_privacy_curtain(self, mode)
    }
}

// Normalize the active flag at the JNI boundary, preserving absent legacy counts.
fn checked(mut status: PrivacyCurtainStatus) -> PrivacyCurtainStatus {
    if status.mode != PrivacyCurtainMode::Off {
        status.active = nightjar_policy::privacy_curtain::confirmed(&status, status.mode);
    }
    status
}

/// The envelope for a privacy curtain operation, or `None` for any other.
pub fn execute(host: &dyn PrivacyCurtainHost, op: &str, argument: &str) -> Option<String> {
    Some(match op {
        "session.privacy_curtain" => ok(host.privacy_curtain().map(checked)),
        "session.privacy_curtain.set" => {
            match serde_json::from_str::<PrivacyCurtainToggleRequest>(argument) {
                Ok(req) if req.mode == PrivacyCurtainMode::Unknown => {
                    argument_error("privacy curtain: mode must be off, blank, or poster".to_owned())
                }
                Ok(req) => ok(host.set_privacy_curtain(req.mode).map(checked)),
                Err(e) => argument_error(format!("privacy curtain: {e}")),
            }
        }
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use nightjar_core::http::native_api::error::{ApiError, ErrorCode};
    use std::sync::Mutex;

    const SNAPSHOT: &str = include_str!("../../../native-api/tests/fixtures/privacy_curtain.json");

    #[derive(Default)]
    struct Fake {
        calls: Mutex<Vec<String>>,
        refuse: bool,
    }

    impl PrivacyCurtainHost for Fake {
        fn privacy_curtain(&self) -> Result<PrivacyCurtainStatus, Error> {
            self.calls.lock().unwrap().push("read".into());
            Ok(serde_json::from_str(SNAPSHOT).unwrap())
        }

        fn set_privacy_curtain(
            &self,
            mode: PrivacyCurtainMode,
        ) -> Result<PrivacyCurtainStatus, Error> {
            self.calls.lock().unwrap().push(format!("set:{mode:?}"));
            if self.refuse {
                return Err(Error::Api {
                    status: ErrorCode::NotSessionOwner.status(),
                    error: Box::new(ApiError::new(
                        ErrorCode::NotSessionOwner,
                        "Only the device playing the game can toggle the privacy curtain.",
                    )),
                });
            }
            Ok(PrivacyCurtainStatus {
                mode,
                active: mode != PrivacyCurtainMode::Off,
                emergency_dismissed: false,
                can_toggle: true,
                monitors_total: None,
                coverage_complete: None,
                monitors_covered: u32::from(mode != PrivacyCurtainMode::Off),
            })
        }
    }

    fn parse(envelope: Option<String>) -> serde_json::Value {
        serde_json::from_str(&envelope.expect("a privacy curtain operation")).unwrap()
    }

    #[test]
    fn reads_and_sets_privacy_curtain_and_rejects_bad_arguments() {
        let fake = Fake::default();
        let read = parse(execute(&fake, "session.privacy_curtain", ""));
        assert_eq!(read["ok"]["mode"], "off");
        assert_eq!(read["ok"]["active"], false);

        let blank = parse(execute(
            &fake,
            "session.privacy_curtain.set",
            r#"{"mode":"blank"}"#,
        ));
        assert_eq!(blank["ok"]["mode"], "blank");
        assert_eq!(blank["ok"]["active"], true);
        assert_eq!(blank["ok"]["monitors_covered"], 1);

        for bad in ["", "{}", r#"{"mode":"blur"}"#, r#"{"mode":"off","x":1}"#] {
            let reply = parse(execute(&fake, "session.privacy_curtain.set", bad));
            assert_eq!(reply["error"]["kind"], "invalid_argument", "{bad}");
        }
        assert_eq!(*fake.calls.lock().unwrap(), ["read", "set:Blank"]);

        let refused = Fake {
            refuse: true,
            ..Fake::default()
        };
        let reply = parse(execute(
            &refused,
            "session.privacy_curtain.set",
            r#"{"mode":"poster"}"#,
        ));
        assert_eq!(reply["error"]["code"], "not_session_owner");
        assert_eq!(reply["error"]["http_status"], 409);
        assert!(execute(&fake, "session", "").is_none());
    }
}
