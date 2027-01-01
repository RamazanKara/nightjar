//! Browser access from a paired Work controller. The HTTPS address never carries a code.

use rubylight_native_api::workstation::{Browser, BrowserOperation, BrowserRequest};
use std::net::Ipv6Addr;
use std::time::Duration;

/// How long a visit may last, for the player to choose from.
pub const VISIT_CHOICES: [u32; 5] = [3600, 4 * 3600, 8 * 3600, DAY_SECONDS, 7 * DAY_SECONDS];
const DAY_SECONDS: u32 = 24 * 3600;
/// The choice until the player makes another.
pub const VISIT_SECONDS: u32 = VISIT_CHOICES[0];

/// A code opens Work once and only this long, however long the visit may last. After that it is
/// either used or lapsed, so there is nothing left to show or copy.
pub const CODE_SECONDS: u32 = 3600;

/// The choices for a PC. On one without `browser_code_expiry` an unused code stays good until the
/// visit's end, so only the default is left there.
pub fn visit_choices(code_expiry: bool) -> &'static [u32] {
    if code_expiry {
        &VISIT_CHOICES
    } else {
        &VISIT_CHOICES[..1]
    }
}

/// The remembered choice; anything that isn't one of the PC's choices means the default.
pub fn visit_seconds(saved: u32, code_expiry: bool) -> u32 {
    if visit_choices(code_expiry).contains(&saved) {
        saved
    } else {
        VISIT_SECONDS
    }
}

/// What is left of a visit, rounded up: minutes below an hour, then hours and minutes, and from a
/// day on days and hours. Parts that are zero are left out of the words.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TimeLeft {
    pub days: u32,
    pub hours: u32,
    pub minutes: u32,
}

impl TimeLeft {
    pub fn of(remaining: Duration) -> Self {
        let minutes = u32::try_from(remaining.as_millis().div_ceil(60_000)).unwrap_or(u32::MAX);
        if minutes < 24 * 60 {
            return Self {
                days: 0,
                hours: minutes / 60,
                minutes: minutes % 60,
            };
        }
        let hours = minutes.div_ceil(60);
        Self {
            days: hours / 24,
            hours: hours % 24,
            minutes: 0,
        }
    }
}

/// Work uses the public HTTPS listener, distinct from the console and native Work TLS.
pub fn address(host: &str, http_port: u16) -> Option<String> {
    let port = http_port.checked_add(2).filter(|_| http_port != 0)?;
    let bare = host
        .strip_prefix('[')
        .and_then(|s| s.strip_suffix(']'))
        .unwrap_or(host);
    if let Ok(ip) = bare.parse::<Ipv6Addr>() {
        return Some(format!("https://[{ip}]:{port}/work/"));
    }
    if host.len() > 254
        || host
            .strip_suffix('.')
            .unwrap_or(host)
            .split('.')
            .any(|label| {
                label.is_empty()
                    || label.len() > 63
                    || label.starts_with('-')
                    || label.ends_with('-')
                    || !label
                        .bytes()
                        .all(|c| c.is_ascii_alphanumeric() || c == b'-')
            })
    {
        return None;
    }
    Some(format!("https://{host}:{port}/work/"))
}

/// A grant may be shown only in response to its original issue operation. An idempotent
/// retry of an already-executed issue omits `issued` so the one-time secret is returned
/// once; a revoke response must never replace a secret with an unrelated new invitation.
pub fn matches_request(request: &BrowserRequest, reply: &Browser) -> bool {
    if request.generation != reply.generation || request.request_id != reply.request_id {
        return false;
    }
    match (&request.operation, &reply.issued) {
        (BrowserOperation::Issue { .. }, Some(grant)) => {
            grant.expires_unix_ms != 0
                && !grant.token.is_empty()
                && grant.token.len() <= rubylight_native_api::workstation::MAX_ATTACHMENT_BYTES
                && grant.token.bytes().all(|b| b.is_ascii_graphic())
        }
        (BrowserOperation::Issue { .. } | BrowserOperation::Revoke { .. }, None) => true,
        (BrowserOperation::Revoke { .. }, Some(_)) => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rubylight_native_api::workstation::{
        BrowserGrant, MAX_BROWSER_SECONDS, MIN_BROWSER_SECONDS,
    };

    #[test]
    fn visits_last_an_hour_up_to_a_week_and_every_choice_fits_the_format() {
        assert_eq!(VISIT_CHOICES, [3600, 14_400, 28_800, 86_400, 604_800]);
        for seconds in VISIT_CHOICES {
            assert_eq!(visit_seconds(seconds, true), seconds);
            assert_eq!(visit_seconds(seconds, false), 3600);
            assert!((MIN_BROWSER_SECONDS..=MAX_BROWSER_SECONDS).contains(&seconds));
            let request = BrowserRequest {
                attachment: "paired".into(),
                generation: 1,
                request_id: 2,
                operation: BrowserOperation::Issue { seconds },
            };
            assert!(request.validate().is_ok());
            // Android counts in milliseconds.
            assert!(i32::try_from(u64::from(seconds) * 1000).is_ok());
        }
        for damaged in [0, 1, 3599, 7200, 604_801, u32::MAX] {
            assert_eq!(visit_seconds(damaged, true), 3600);
        }
        assert_eq!(visit_choices(true), VISIT_CHOICES);
        assert_eq!(visit_choices(false), [CODE_SECONDS]);
    }

    #[test]
    fn time_left_fits_its_length() {
        let left = |seconds: u64| {
            let t = TimeLeft::of(Duration::from_secs(seconds));
            (t.days, t.hours, t.minutes)
        };
        assert_eq!(left(1), (0, 0, 1));
        assert_eq!(left(59 * 60), (0, 0, 59));
        assert_eq!(left(3600), (0, 1, 0));
        assert_eq!(left(4 * 3600 - 61), (0, 3, 59));
        assert_eq!(left(23 * 3600 + 1), (0, 23, 1));
        assert_eq!(left(86_400 - 1), (1, 0, 0));
        assert_eq!(left(86_400 + 1), (1, 1, 0));
        assert_eq!(left(604_800), (7, 0, 0));
        assert_eq!(left(604_800 - 3600), (6, 23, 0));
    }

    #[test]
    fn public_page_uses_the_current_base_port_and_brackets_ipv6_once() {
        assert_eq!(
            address("pc.example", 47989).as_deref(),
            Some("https://pc.example:47991/work/")
        );
        for name in ["2001:db8::1", "[2001:db8::1]"] {
            assert_eq!(
                address(name, 48523).as_deref(),
                Some("https://[2001:db8::1]:48525/work/")
            );
        }
        for name in [
            "",
            "pc:8443",
            "pc.example/other",
            "pc@other",
            "pc\nname",
            "pc?",
        ] {
            assert!(address(name, 47989).is_none());
        }
        assert!(address("pc", 0).is_none());
        assert!(address("pc", u16::MAX).is_none());
    }

    #[test]
    fn code_must_match_the_visit_and_request_and_be_absent_on_revoke() {
        let mut request = BrowserRequest {
            attachment: "paired".into(),
            generation: 1,
            request_id: 2,
            operation: BrowserOperation::Issue {
                seconds: VISIT_SECONDS,
            },
        };
        assert!(request.validate().is_ok());
        let mut reply = Browser {
            revision: 3,
            generation: 1,
            request_id: 2,
            grants: vec![],
            issued: Some(BrowserGrant {
                token: "opaque".into(),
                expires_unix_ms: 20,
            }),
        };
        assert!(matches_request(&request, &reply));
        reply.request_id = 1;
        assert!(!matches_request(&request, &reply));
        reply.request_id = 2;
        reply.generation = 2;
        assert!(!matches_request(&request, &reply));
        reply.generation = 1;
        reply.issued.as_mut().unwrap().token.push('\n');
        assert!(!matches_request(&request, &reply));
        reply.issued.as_mut().unwrap().token.pop();
        let retry_reply = Browser {
            issued: None,
            ..reply.clone()
        };
        assert!(matches_request(&request, &retry_reply));
        request.operation = BrowserOperation::Revoke {
            token: "opaque".into(),
        };
        assert!(!matches_request(&request, &reply));
        reply.issued = None;
        assert!(matches_request(&request, &reply));
    }
}
