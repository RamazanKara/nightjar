//! The host's `/applist`, and which entries are control tiles rather than games
//! (NvHTTP.getAppListByReader and NvApp.java).

use super::Error;
use super::capabilities::{Family, Feature, HostCapabilities};
use super::xml;

/// What starting a session for this app does to the stream's role.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum AppRole {
    Stream,
    RemoteMonitor,
    InputOnly,
}

/// Rubylight and Vibepollo control tiles, and Apollo's Remote Input and Terminate apps.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum AppControl {
    None,
    Resume,
    DisconnectMonitor,
    DisconnectInput,
    Terminate,
    Monitor,
    Input,
    RunningGame,
}

const CONTROLS: [AppControl; 8] = [
    AppControl::None,
    AppControl::Resume,
    AppControl::DisconnectMonitor,
    AppControl::DisconnectInput,
    AppControl::Terminate,
    AppControl::Monitor,
    AppControl::Input,
    AppControl::RunningGame,
];

/// Apollo src/process.h.
const APOLLO_REMOTE_INPUT_UUID: &str = "8CB5C136-DA67-4F99-B4A1-F9CD35005CF4";
const APOLLO_TERMINATE_UUID: &str = "E16CBE1B-295D-4632-9A76-EC4180C857D3";

/// One app the host lists.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct App {
    pub name: String,
    pub id: i32,
    pub hdr_supported: bool,
    /// Trimmed; empty when the host sends none.
    pub uuid: String,
    /// The host's display order, when it gives one.
    pub host_index: Option<u32>,
    pub art_version: String,
    /// The PC says the app starts nothing: a stream of it shows the desktop (`IsDesktop`). An older
    /// host says it of none.
    pub desktop: bool,
    pub control: AppControl,
    /// The catalogue has a Disconnect Monitor tile, so Resume rejoins as a monitor.
    pub monitor_resume: bool,
}

impl App {
    /// The role a session for this app takes. `small_stream_input_only` joins an ordinary game
    /// as input only on a host without its own input-only mode.
    pub fn role(&self, small_stream_input_only: bool) -> AppRole {
        if small_stream_input_only && self.control == AppControl::None {
            return AppRole::InputOnly;
        }
        match self.control {
            AppControl::Monitor | AppControl::DisconnectMonitor => AppRole::RemoteMonitor,
            AppControl::Input | AppControl::DisconnectInput => AppRole::InputOnly,
            AppControl::Resume if self.monitor_resume => AppRole::RemoteMonitor,
            _ => AppRole::Stream,
        }
    }

    pub fn is_control_action(&self) -> bool {
        matches!(
            self.control,
            AppControl::DisconnectMonitor | AppControl::DisconnectInput | AppControl::Terminate
        )
    }

    /// Whether this is the game the host reports running; a UUID decides when both have one.
    pub fn matches_running_app(&self, running_id: i32, running_uuid: Option<&str>) -> bool {
        match running_uuid {
            Some(uuid) if !self.uuid.is_empty() && !uuid.is_empty() => {
                self.uuid.eq_ignore_ascii_case(uuid)
            }
            _ => running_id != 0 && self.id == running_id,
        }
    }

    /// The ID and UUID of the game a stream of this tile plays. "Resume" and "Running Game" stand for
    /// the game the host reports running; a monitor or input-only tile stands for itself.
    pub fn played<'a>(&'a self, running_id: i32, running_uuid: Option<&'a str>) -> (i32, &'a str) {
        // A numeric shortcut can outlive a reassigned app ID. Prefer the PC's current UUID
        // only if this is the same app, as Android's ControllerMapLayers.Scope.played does.
        if running_id != 0 && (self.stands_in() || self.number_only() && self.id == running_id) {
            return (running_id, running_uuid.unwrap_or_default());
        }
        (self.id, &self.uuid)
    }

    pub fn number_only(&self) -> bool {
        self.control == AppControl::None && self.uuid.is_empty()
    }

    /// Whether a stream of this tile plays whichever game the host runs.
    pub fn stands_in(&self) -> bool {
        matches!(self.control, AppControl::Resume | AppControl::RunningGame)
            && self.role(false) == AppRole::Stream
    }
}

/// Reserved identities mean something only on hosts that give them that meaning.
pub fn app_control(id: i32, uuid: &str, caps: &HostCapabilities) -> AppControl {
    let family = caps.family();
    let apollo_apps = matches!(family, Family::Apollo | Family::Vibepollo | Family::Unknown);
    if apollo_apps && uuid.eq_ignore_ascii_case(APOLLO_REMOTE_INPUT_UUID) {
        return AppControl::Input;
    }
    if apollo_apps && uuid.eq_ignore_ascii_case(APOLLO_TERMINATE_UUID) {
        return AppControl::Terminate;
    }
    if !caps.may_have(Feature::RemoteSessionTiles) {
        return AppControl::None;
    }
    // Rubylight rust/core/src/remote.rs and Vibepollo remote_session.h keep these stable.
    const CONTROL_UUID_PREFIX: &[u8] = b"9a1c5a25-58fe-40e0-b9aa-7d3f0000000";
    let uuid_digit = match uuid.as_bytes() {
        [prefix @ .., digit] if prefix.eq_ignore_ascii_case(CONTROL_UUID_PREFIX) => *digit,
        _ => 0,
    };
    // When the ID and UUID disagree, the first matching offset wins.
    for offset in 1..=7 {
        if id == 2_147_483_500 + offset
            || id == 2_147_483_600 + offset
            || (matches!(offset, 1 | 4 | 5 | 6) && id == 2_147_483_510 + offset)
            || uuid_digit == b'0' + offset as u8
        {
            return CONTROLS[offset as usize];
        }
    }
    AppControl::None
}

/// Parses an app list reply; incomplete entries (no valid ID) are dropped.
/// The zero-width characters a host's `legacy_ordering` puts before each app title.
pub const LEGACY_ORDERING: [char; 2] = ['\u{200b}', '\u{200c}'];

pub fn parse_app_list(text: &str, caps: &HostCapabilities) -> Result<Vec<App>, Error> {
    parse_app_list_with_uuid(text, caps, |uuid| uuid)
}

/// Apply the client's UUID normalization before classifying control tiles and Resume.
pub fn parse_app_list_with_uuid(
    text: &str,
    caps: &HostCapabilities,
    normalize: fn(&str) -> &str,
) -> Result<Vec<App>, Error> {
    let root = xml::parse_reply(text)?;
    let mut apps = Vec::new();
    for element in root.descendants().into_iter().filter(|e| e.name == "App") {
        let mut name = String::new();
        let mut id = None;
        let mut hdr_supported = false;
        let mut uuid = String::new();
        let mut host_index = None;
        let mut art_version = String::new();
        let mut desktop = false;
        for field in element.descendants() {
            let text = field.text();
            if text.is_empty() {
                continue;
            }
            match field.name.as_str() {
                // A host with `legacy_ordering` puts zero-width spaces before each title to
                // order the list in clients that sort by name.
                "AppTitle" => name = text.trim_start_matches(LEGACY_ORDERING).to_owned(),
                "ID" => id = text.parse::<i32>().ok().or(id),
                "IsHdrSupported" => hdr_supported = text == "1",
                "UUID" => uuid = normalize(text.trim()).to_owned(),
                "IDX" => {
                    host_index = text
                        .trim()
                        .parse::<i32>()
                        .ok()
                        .filter(|&i| i >= 0)
                        .map(|i| i as u32)
                }
                "ArtVersion" => art_version = text,
                "IsDesktop" => desktop = text == "1",
                _ => {}
            }
        }
        if let Some(id) = id {
            let control = app_control(id, &uuid, caps);
            apps.push(App {
                name,
                id,
                hdr_supported,
                uuid,
                host_index,
                art_version,
                desktop,
                control,
                monitor_resume: false,
            });
        }
    }
    let monitor_catalogue = apps
        .iter()
        .any(|a| a.control == AppControl::DisconnectMonitor);
    for app in &mut apps {
        app.monitor_resume = monitor_catalogue;
    }
    Ok(apps)
}

#[cfg(test)]
mod tests {
    use super::super::serverinfo::{ServerInfo, tests::RUBYLIGHT};
    use super::*;

    #[test]
    fn a_legacy_ordering_prefix_is_not_part_of_the_title() {
        let caps = ServerInfo::parse(RUBYLIGHT, 47989).unwrap().capabilities;
        let list = "<?xml version=\"1.0\"?><root status_code=\"200\">\
            <App><AppTitle>&#x200b;&#x200c;MoonDeckStream</AppTitle><ID>5</ID></App>\
            <App><AppTitle>&#x200b;&#x200b;Desktop</AppTitle><ID>6</ID></App></root>";
        let apps = parse_app_list(list, &caps).unwrap();
        assert_eq!(apps[0].name, "MoonDeckStream");
        assert_eq!(apps[1].name, "Desktop");
    }

    #[test]
    fn rubylight_app_list_with_control_tiles() {
        let caps = ServerInfo::parse(RUBYLIGHT, 47989).unwrap().capabilities;
        let list = "<?xml version=\"1.0\"?><root status_code=\"200\">\
            <App><AppTitle>Desktop &amp; Co</AppTitle><UUID> u-1 </UUID><IDX>0</IDX><ID>881448767</ID>\
            <ArtVersion>881448767</ArtVersion><IsHdrSupported>1</IsHdrSupported></App>\
            <App><AppTitle>Resume</AppTitle><UUID></UUID><IDX>1</IDX><ID>2147483501</ID></App>\
            <App><AppTitle>Disconnect Monitor</AppTitle><ID>2147483502</ID></App>\
            <App><AppTitle>Screen</AppTitle><ID>7</ID><IsDesktop>1</IsDesktop></App>\
            <App><AppTitle>Broken</AppTitle><ID>x</ID></App></root>";
        let apps = parse_app_list(list, &caps).unwrap();
        assert_eq!(apps.len(), 4);
        assert_eq!(apps[0].name, "Desktop & Co");
        // The PC says which entry is its desktop; a name never does.
        assert_eq!([0, 1, 2, 3].map(|n| apps[n].desktop), [false, false, false, true]);
        assert_eq!(
            (apps[0].id, apps[0].uuid.as_str(), apps[0].host_index),
            (881_448_767, "u-1", Some(0))
        );
        assert!(apps[0].hdr_supported);
        assert_eq!(apps[0].control, AppControl::None);
        assert_eq!(apps[1].control, AppControl::Resume);
        assert_eq!(
            apps[1].role(false),
            AppRole::RemoteMonitor,
            "a monitor catalogue resumes as a monitor"
        );
        assert_eq!(apps[2].control, AppControl::DisconnectMonitor);
        assert!(apps[2].is_control_action());
        assert_eq!(apps[0].role(true), AppRole::InputOnly);
        assert!(apps[0].matches_running_app(5, Some("u-1")));
        assert!(apps[0].matches_running_app(5, Some("U-1")));
        assert!(!apps[0].matches_running_app(881_448_767, Some("other")));
    }

    #[test]
    fn control_tiles_use_the_first_matching_id_or_uuid_offset() {
        let caps = &HostCapabilities::UNKNOWN;
        let resume = "9a1C5a25-58fe-40e0-b9aa-7d3f00000001";
        let game = "9a1c5a25-58fe-40e0-b9aa-7d3f00000007";
        assert_eq!(app_control(2_147_483_607, resume, caps), AppControl::Resume);
        assert_eq!(app_control(2_147_483_511, game, caps), AppControl::Resume);
        assert_eq!(app_control(1, game, caps), AppControl::RunningGame);
        for uuid in [
            "9a1c5a25-58fe-40e0-b9aa-7d3f00000000",
            "9a1c5a25-58fe-40e0-b9aa-7d3f00000008",
            "9a1c5a25-58fe-40e0-b9aa-7d3f00000001 ",
            "9a1c5a25-58fe-40e0-b9aa-7d3f000000é",
        ] {
            assert_eq!(app_control(1, uuid, caps), AppControl::None);
        }
    }

    #[test]
    fn reserved_ids_are_ordinary_on_sunshine() {
        let sunshine = "<root status_code=\"200\"><appversion>7.1.431.-1</appversion><uniqueid>a</uniqueid>\
            <PairStatus>1</PairStatus><state>SUNSHINE_SERVER_FREE</state></root>";
        let caps = ServerInfo::parse(sunshine, 1).unwrap().capabilities;
        assert_eq!(app_control(2_147_483_502, "", &caps), AppControl::None);
        assert_eq!(
            app_control(1, APOLLO_TERMINATE_UUID, &caps),
            AppControl::None
        );
        assert_eq!(
            app_control(
                1,
                &APOLLO_TERMINATE_UUID.to_lowercase(),
                &HostCapabilities::UNKNOWN
            ),
            AppControl::Terminate
        );
        assert_eq!(
            app_control(2_147_483_606, "", &HostCapabilities::UNKNOWN),
            AppControl::Input
        );
        // A control tile's UUID matches in either case, as the Apollo ones do.
        assert_eq!(
            app_control(
                1,
                "9A1C5A25-58FE-40E0-B9AA-7D3F00000006",
                &HostCapabilities::UNKNOWN
            ),
            AppControl::Input
        );
        assert!(parse_app_list("<root status_code=\"200\"><App>", &caps).is_err());
    }
}
