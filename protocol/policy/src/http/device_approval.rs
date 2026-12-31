//! Approving a device from this one (native `GET /pairing/requests`, `POST /pairing/approve` and
//! `/pairing/deny`), offered while the host lists the feature `pairing.approve` and this device
//! holds Host control.

pub use super::native_api::feature::PAIRING_APPROVE as FEATURE_PAIRING_APPROVE;
pub use super::native_api::pairing::{
    PairingApprove, PairingApproved, PairingDeny, PairingRequest, PairingRequests,
};

/// A Moonlight PIN: four digits, which is all the host accepts too.
pub fn valid_pairing_pin(pin: &str) -> bool {
    pin.len() == 4 && pin.bytes().all(|b| b.is_ascii_digit())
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
    fn requests_read_the_hosts_fixture_shape() {
        let read: PairingRequests = serde_json::from_str(
            r#"{"requests":[{"id":"a1","name":"TV","address":"192.168.6.116","age_seconds":12}]}"#,
        )
        .unwrap();
        assert_eq!(read.requests[0].name, "TV");
        assert_eq!(read.requests[0].age_seconds, 12);
    }
}
