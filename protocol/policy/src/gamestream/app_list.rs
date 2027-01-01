//! Moonlight's `/applist` reply (NvHTTP.getAppListByReader).

use crate::http::{App, AppControl, Error, HostCapabilities, app_control, xml};

/// The zero-width characters a host's `legacy_ordering` puts before each app title.
pub const LEGACY_ORDERING: [char; 2] = ['\u{200b}', '\u{200c}'];

/// Parses an app list reply; incomplete entries (no valid ID) are dropped.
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
