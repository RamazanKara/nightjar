//! Every setting an assistant sees reads, writes and goes back as the player had it.
use super::*;
use crate::config::{CodecPreference, DESKTOP_SETTING_KEYS, ErrorCorrection};

fn change(setting: &str, value: &str) -> AssistChange {
    AssistChange {
        setting: setting.to_owned(),
        value: value.to_owned(),
        device: None,
    }
}

fn one(settings: &Settings, setting: &str, value: &str) -> Result<Change, String> {
    propose(settings, &[change(setting, value)], "because").map(|(mut list, _)| list.remove(0))
}

fn step(change: &Change, back: bool) -> [Step; 1] {
    let (expected, next) = if back {
        (&change.to, &change.from)
    } else {
        (&change.from, &change.to)
    };
    [Step {
        setting: change.setting,
        expected: expected.clone(),
        next: next.clone(),
    }]
}

#[test]
fn every_setting_exists_and_its_default_is_a_value_it_takes() {
    let defaults = Settings::default();
    for tunable in &TUNABLES {
        assert!(
            tunable.setting == RESOLUTION || DESKTOP_SETTING_KEYS.contains(&tunable.setting),
            "{}",
            tunable.setting
        );
        assert!(!tunable.setting.starts_with("mcp_"));
        let default = read(&defaults, tunable.setting).unwrap();
        let mut next = defaults.clone();
        write(&mut next, tunable.setting, &default).unwrap();
        assert_eq!(next, defaults, "{}", tunable.setting);
    }
}

#[test]
fn every_choice_is_one_the_settings_file_reads() {
    for tunable in &TUNABLES {
        let Kind::Choice(choices) = tunable.kind else {
            continue;
        };
        for (value, _) in choices {
            let mut next = Settings::default();
            write(&mut next, tunable.setting, value).unwrap();
            assert_eq!(
                read(&next, tunable.setting).as_deref(),
                Some(*value),
                "{}",
                tunable.setting
            );
        }
    }
}

#[test]
fn a_change_applies_and_goes_back() {
    let settings = Settings {
        width: 2560,
        height: 1440,
        error_correction: ErrorCorrection::Percent(7),
        bitrate_kbps: 1_500,
        ..Settings::default()
    };
    for (setting, value) in [
        ("resolution", "75%"),
        ("resolution", "native"),
        ("resolution", "1920x1080"),
        ("fps", "60"),
        ("bitrate_kbps", "20000"),
        ("lower_bitrate", "sooner"),
        ("codec", "Hevc"),
        ("error_correction", "20"),
        ("error_correction", "Auto"),
        ("wifi_keepawake", "true"),
    ] {
        let change = one(&settings, setting, value).unwrap();
        let next = with(&settings, &step(&change, false)).unwrap();
        assert_eq!(read(&next, setting).as_deref(), Some(value), "{setting}");
        assert_eq!(
            with(&next, &step(&change, true)).unwrap(),
            settings,
            "{setting}"
        );
    }
}

#[test]
fn the_player_reads_the_words_of_the_settings_page() {
    let settings = Settings::default();
    let bitrate = one(&settings, "bitrate_kbps", "25500").unwrap();
    assert_eq!(bitrate.label, "Bitrate");
    assert_eq!(bitrate.from_words, "Automatic");
    assert_eq!(bitrate.to_words, "25.5 Mbps");
    assert_eq!(one(&settings, "codec", "Hevc").unwrap().to_words, "HEVC");
    assert_eq!(
        one(&settings, "resolution", "50%").unwrap().from_words,
        "Native resolution"
    );
}

#[test]
fn an_empty_value_is_the_default() {
    let settings = Settings {
        codec: CodecPreference::H264,
        ..Settings::default()
    };
    let change = one(&settings, "codec", "").unwrap();
    assert_eq!(change.to.as_deref(), Some("Auto"));
}

#[test]
fn nothing_outside_the_list_or_its_ranges_is_proposed() {
    let settings = Settings::default();
    for (setting, value) in [
        ("mcp_computer_use_enabled", "true"),
        ("mcp_troubleshooting_enabled", "true"),
        ("audio_output_device", "Speakers"),
        ("fps", "5"),
        ("fps", "sixty"),
        ("bitrate_kbps", "100"),
        ("bitrate_kbps", "4000000000"),
        ("codec", "PyroWave"),
        ("codec", "0"),
        ("error_correction", "99"),
        ("resolution", "0x0"),
        ("resolution", "1921x1080"),
        ("resolution", "60%"),
        ("hdr", "maybe"),
        ("fps", "0"),
        ("client_command_start", "calc.exe"),
        ("client_command_end", "calc.exe"),
        ("client_command_wait", "true"),
    ] {
        assert!(one(&settings, setting, value).is_err(), "{setting} {value}");
    }
    let mut own = change("fps", "60");
    own.device = Some("device-1".to_owned());
    assert!(propose(&settings, &[own], "because").is_err());
    assert!(
        propose(
            &settings,
            &[change("fps", "60"), change("fps", "30")],
            "because"
        )
        .is_err()
    );
    assert!(propose(&settings, &[change("fps", "60")], " ").is_err());
    assert!(propose(&settings, &[], "because").is_err());
}

#[test]
fn the_overview_names_values_defaults_and_choices() {
    let settings = Settings {
        fps: 120,
        ..Settings::default()
    };
    let value = overview(&settings);
    let list = value["settings"].as_array().unwrap();
    assert_eq!(list.len(), TUNABLES.len());
    let fps = list.iter().find(|entry| entry["setting"] == "fps").unwrap();
    assert_eq!(fps["value"], "120");
    assert_ne!(fps["default"], "120");
    let codec = list
        .iter()
        .find(|entry| entry["setting"] == "codec")
        .unwrap();
    assert_eq!(codec["choices"][0]["value"], "Auto");
}
