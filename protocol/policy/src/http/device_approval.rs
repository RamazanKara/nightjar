//! Approving a device from this one (native `GET /pairing/requests`, `POST /pairing/approve` and
//! `/pairing/deny`), offered while the host lists the feature `pairing.approve` and this device
//! holds Host control.

pub use super::native_api::feature::PAIRING_APPROVE as FEATURE_PAIRING_APPROVE;
pub use super::native_api::pairing::{
    PairingApprove, PairingApproved, PairingDeny, PairingInviteInfo, PairingRequest,
    PairingRequests,
};

/// Value sent in `PairingApprove.pin` for one-click friend-invite approval.
pub const INVITE_ONE_CLICK: &str = "allow";

/// A Moonlight PIN: four digits, which is all the host accepts too.
pub fn valid_pairing_pin(pin: &str) -> bool {
    pin.len() == 4 && pin.bytes().all(|b| b.is_ascii_digit())
}

/// Normalizes a 6-digit invite confirmation code (accepting optional `-` or spaces).
pub fn normalize_invite_code(code: &str) -> Option<String> {
    let digits: String = code
        .chars()
        .filter(|c| !matches!(c, '-' | ' ' | '\t'))
        .collect();
    (digits.len() == 6 && digits.bytes().all(|b| b.is_ascii_digit())).then_some(digits)
}

/// Whether `code` is a valid 6-digit invite confirmation code.
pub fn valid_invite_code(code: &str) -> bool {
    normalize_invite_code(code).is_some()
}

/// Whether `pin` is a valid approval submission for `invite` (`None` = ordinary 4-digit PIN,
/// `Some` with `require_code == false` = one-click `"allow"`/empty or 6-digit code,
/// `Some` with `require_code == true` = 6-digit code only).
pub fn valid_pairing_approval(invite: Option<&PairingInviteInfo>, pin: &str) -> bool {
    match invite {
        None => valid_pairing_pin(pin),
        Some(inv) if inv.require_code => valid_invite_code(pin),
        Some(_) => {
            let trimmed = pin.trim();
            trimmed.is_empty()
                || trimmed.eq_ignore_ascii_case(INVITE_ONE_CLICK)
                || valid_invite_code(trimmed)
        }
    }
}

/// Whether `pin` could be valid for either an ordinary PIN or an invite approval (used by
/// thin bridges that do not hold the pending request metadata; the host validates strictly).
pub fn valid_any_pairing_approval(pin: &str) -> bool {
    let trimmed = pin.trim();
    valid_pairing_pin(pin)
        || trimmed.eq_ignore_ascii_case(INVITE_ONE_CLICK)
        || valid_invite_code(trimmed)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_pin_is_four_ascii_digits() {
        assert!(valid_pairing_pin("0123"));
        for pin in ["", "123", "12345", "12a4", "١٢٣٤"] {
            assert!(!valid_pairing_pin(pin), "{pin}");
        }
    }

    #[test]
    fn invite_approval_matches_one_click_and_six_digit_rules() {
        let mut info = PairingInviteInfo {
            invite_id: 1,
            code: "482-917".into(),
            permission: "controller".into(),
            action: "Wants to play with a controller".into(),
            expires: 1_900_000_000,
            from_internet: true,
            origin: "From the internet".into(),
            require_code: false,
            reason: None,
        };
        assert!(valid_pairing_approval(Some(&info), INVITE_ONE_CLICK));
        assert!(valid_pairing_approval(Some(&info), ""));
        assert!(valid_pairing_approval(Some(&info), "482-917"));
        assert!(valid_pairing_approval(Some(&info), "482917"));
        assert!(!valid_pairing_approval(Some(&info), "1234"));

        info.require_code = true;
        assert!(!valid_pairing_approval(Some(&info), INVITE_ONE_CLICK));
        assert!(!valid_pairing_approval(Some(&info), ""));
        assert!(valid_pairing_approval(Some(&info), "482-917"));
        assert!(valid_pairing_approval(Some(&info), "482917"));
        assert!(!valid_pairing_approval(Some(&info), "48291"));

        assert!(valid_pairing_approval(None, "1234"));
        assert!(!valid_pairing_approval(None, INVITE_ONE_CLICK));
        assert!(!valid_pairing_approval(None, "482917"));

        assert!(valid_any_pairing_approval("1234"));
        assert!(valid_any_pairing_approval(INVITE_ONE_CLICK));
        assert!(valid_any_pairing_approval("482-917"));
        assert!(!valid_any_pairing_approval("123"));
    }

    #[test]
    fn requests_read_the_hosts_fixture_shape() {
        let read: PairingRequests = serde_json::from_str(
            r#"{"requests":[{"id":"a1","name":"TV","address":"192.168.6.116","age_seconds":12}]}"#,
        )
        .unwrap();
        assert_eq!(read.requests[0].name, "TV");
        assert_eq!(read.requests[0].age_seconds, 12);
        assert!(read.requests[0].invite.is_none());
    }
}
