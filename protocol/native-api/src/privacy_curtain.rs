//! `GET` and `POST /session/privacy-curtain`: read and toggle the host's physical monitor
//! privacy curtain (`off` / `blank` / `poster`) for the active streaming session.
//!
//! Advertised by [`crate::feature::PRIVACY_CURTAIN`].
use serde::{Deserialize, Serialize};

/// Mode of the physical monitor privacy curtain.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PrivacyCurtainMode {
    Off,
    Blank,
    Poster,
    #[serde(other)]
    Unknown,
}

/// `GET /session/privacy-curtain` and `POST /session/privacy-curtain` response.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PrivacyCurtainStatus {
    pub mode: PrivacyCurtainMode,
    pub active: bool,
    pub emergency_dismissed: bool,
    pub can_toggle: bool,
    pub monitors_covered: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub monitors_total: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub coverage_complete: Option<bool>,
}

/// `POST /session/privacy-curtain` request body.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PrivacyCurtainToggleRequest {
    pub mode: PrivacyCurtainMode,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn status_decodes_documented_shape_and_forward_compatible_unknowns() {
        let status: PrivacyCurtainStatus =
            serde_json::from_str(include_str!("../tests/fixtures/privacy_curtain.json")).unwrap();
        assert_eq!(status.mode, PrivacyCurtainMode::Off);
        assert!(!status.active);
        assert_eq!(status.monitors_total, Some(0));
        assert_eq!(status.coverage_complete, Some(false));
        assert!(!status.emergency_dismissed);
        assert!(!status.can_toggle);
        assert_eq!(status.monitors_covered, 0);

        let newer: PrivacyCurtainStatus = serde_json::from_str(
            r#"{"mode":"blur","active":true,"emergency_dismissed":false,"can_toggle":true,"monitors_covered":2,"future_field":1}"#,
        )
        .unwrap();
        assert_eq!(newer.mode, PrivacyCurtainMode::Unknown);
        assert!(newer.active);
        assert_eq!(newer.coverage_complete, None);
        assert_eq!(newer.monitors_total, None);
        assert_eq!(newer.monitors_covered, 2);
    }

    #[test]
    fn toggle_request_rejects_unknown_fields() {
        let ok: PrivacyCurtainToggleRequest = serde_json::from_str(r#"{"mode":"blank"}"#).unwrap();
        assert_eq!(ok.mode, PrivacyCurtainMode::Blank);
        assert!(
            serde_json::from_str::<PrivacyCurtainToggleRequest>(r#"{"mode":"blank","typo":true}"#)
                .is_err()
        );
    }
}
