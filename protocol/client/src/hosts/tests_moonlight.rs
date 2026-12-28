//! Moonlight's settings as Qt writes them on each system, made up here with test keys, and what
//! Nightjar takes from them.

use proptest::prelude::*;

use super::moonlight::{KeyUse, MAX_HOSTS, MAX_VALUE_BYTES, MoonlightSettings};
use super::tests::temp_dir;
use super::{HostStore, IdentityFile, IdentityStore};
use crate::http::ClientIdentity;
use crate::http::der::base64_encode;
use crate::http::identity::tests::{fixture, fixture_host, fixture_other};

const OWN_ID: &str = "00112233aabbccdd";

/// A value as Moonlight hands it to Qt.
#[derive(Clone)]
enum Set {
    Text(String),
    Bytes(Vec<u8>),
    Number(i64),
    Flag(bool),
}

type Values = Vec<(String, Set)>;

fn text(value: &str) -> Set {
    Set::Text(value.into())
}

/// Qt's string for a value that is no number: what the registry holds and the INI file escapes.
fn qt_string(value: &Set) -> Vec<u16> {
    match value {
        Set::Text(text) if text.contains('\0') => {
            format!("@String({text})").encode_utf16().collect()
        }
        Set::Text(text) if text.starts_with('@') => format!("@{text}").encode_utf16().collect(),
        Set::Text(text) => text.encode_utf16().collect(),
        Set::Bytes(bytes) => "@ByteArray("
            .encode_utf16()
            .chain(bytes.iter().map(|&b| u16::from(b)))
            .chain([u16::from(b')')])
            .collect(),
        Set::Number(number) => number.to_string().encode_utf16().collect(),
        Set::Flag(flag) => flag.to_string().encode_utf16().collect(),
    }
}

/// One value as Qt 6 writes it into an INI file. With `latin` every character past ASCII is
/// escaped, as Qt 5 does and Qt 6 for byte arrays.
fn ini_value(units: &[u16], latin: bool) -> Vec<u8> {
    let mut out = Vec::new();
    let mut quotes = false;
    let mut after_escape = false;
    for c in char::decode_utf16(units.iter().copied()) {
        let c = c.unwrap_or(char::REPLACEMENT_CHARACTER);
        quotes |= matches!(c, ';' | ',' | '=');
        if after_escape && c.is_ascii_hexdigit() {
            out.extend(format!("\\x{:x}", c as u32).bytes());
            continue;
        }
        after_escape = false;
        match c {
            '\0' => {
                out.extend(b"\\0");
                after_escape = true;
            }
            '\x07' => out.extend(b"\\a"),
            '\x08' => out.extend(b"\\b"),
            '\x0c' => out.extend(b"\\f"),
            '\n' => out.extend(b"\\n"),
            '\r' => out.extend(b"\\r"),
            '\t' => out.extend(b"\\t"),
            '\x0b' => out.extend(b"\\v"),
            '"' | '\\' => out.extend([b'\\', c as u8]),
            c if c <= '\x1f' || (c >= '\x7f' && latin) => {
                for unit in c.encode_utf16(&mut [0; 2]) {
                    out.extend(format!("\\x{unit:x}").bytes());
                }
                after_escape = true;
            }
            c => out.extend(c.encode_utf8(&mut [0; 4]).bytes()),
        }
    }
    if quotes || out.first() == Some(&b' ') || out.last() == Some(&b' ') {
        out.insert(0, b'"');
        out.push(b'"');
    }
    out
}

fn ini(values: &Values, eol: &str) -> Vec<u8> {
    let mut out = Vec::new();
    let mut section = None;
    for (name, value) in values {
        let (part, name) = name.split_once('/').unwrap_or(("General", name));
        if section != Some(part) {
            if section.is_some() {
                out.extend(eol.bytes());
            }
            out.extend(format!("[{part}]{eol}").bytes());
            section = Some(part);
        }
        out.extend(format!("{}=", name.replace('/', "\\")).bytes());
        out.extend(ini_value(&qt_string(value), matches!(value, Set::Bytes(_))));
        out.extend(eol.bytes());
    }
    out
}

/// What `defaults export` writes for the preferences Qt keeps on a Mac.
fn plist(values: &Values) -> String {
    let xml = |text: &str| {
        text.replace('&', "&amp;")
            .replace('<', "&lt;")
            .replace('>', "&gt;")
    };
    let mut out = String::from(
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<!DOCTYPE plist PUBLIC \"-//Apple//DTD PLIST 1.0//EN\" \"http://www.apple.com/DTDs/PropertyList-1.0.dtd\">\n<plist version=\"1.0\">\n<dict>\n\t<key>NSNavPanel</key>\n\t<dict>\n\t\t<key>hosts.size</key>\n\t\t<integer>9</integer>\n\t\t<array>\n\t\t\t<string>x</string>\n\t\t</array>\n\t</dict>\n",
    );
    for (name, value) in values {
        out += &format!("\t<key>{}</key>\n\t", xml(&name.replace('/', ".")));
        out += &match value {
            Set::Bytes(bytes) => format!("<data>\n\t{}\n\t</data>", base64_encode(bytes)),
            Set::Number(number) => format!("<integer>{number}</integer>"),
            Set::Flag(flag) => format!("<{flag}/>"),
            value => format!(
                "<string>{}</string>",
                xml(&String::from_utf16(&qt_string(value)).unwrap())
            ),
        };
        out.push('\n');
    }
    out + "</dict>\n</plist>\n"
}

/// What the desktop reads out of the registry: numbers as such, the rest as Qt's strings.
fn registry(values: &Values) -> MoonlightSettings {
    let mut settings = MoonlightSettings::new();
    for (name, value) in values {
        match value {
            Set::Number(number) => settings.put_number(name, *number),
            value => settings.put_text(name, &qt_string(value)),
        }
    }
    settings
}

fn everywhere(values: &Values) -> [(&'static str, MoonlightSettings); 4] {
    [
        ("Linux", MoonlightSettings::from_ini(&ini(values, "\n"))),
        (
            "portable",
            MoonlightSettings::from_ini(&ini(values, "\r\n")),
        ),
        ("Mac", MoonlightSettings::from_plist(&plist(values))),
        ("Windows", registry(values)),
    ]
}

fn own(identity: &ClientIdentity) -> Values {
    vec![
        (
            "certificate".into(),
            Set::Bytes(identity.certificate_pem().into()),
        ),
        ("key".into(), Set::Bytes(identity.private_key_pem().into())),
        ("uniqueid".into(), text("1a2b3c")),
        ("width".into(), Set::Number(1920)),
    ]
}

fn pc(list: &str, n: usize, id: &str, name: &str, certificate: Option<&str>) -> Values {
    let at = |value: &str| format!("{list}/{n}/{value}");
    vec![
        (at("hostname"), text(name)),
        (at("customname"), Set::Flag(false)),
        (at("uuid"), text(id)),
        (at("mac"), Set::Bytes(vec![0x40, 0, 0x1a, 0xff, b'"', 0x0a])),
        (at("localaddress"), text("192.0.2.10")),
        (at("localport"), Set::Number(47989)),
        (at("remoteaddress"), text("203.0.113.7")),
        (at("remoteport"), Set::Number(50000)),
        (at("ipv6address"), text("2001:db8::7")),
        (at("ipv6port"), Set::Number(47989)),
        (at("manualaddress"), text("")),
        (at("manualport"), Set::Number(0)),
        (
            at("srvcert"),
            Set::Bytes(certificate.unwrap_or_default().into()),
        ),
        (at("nvidiasw"), Set::Flag(false)),
        (at("apps/1/name"), text("Desktop, \"big\"; = 100 %")),
        (at("apps/size"), Set::Number(1)),
    ]
}

fn size(list: &str, size: i64) -> (String, Set) {
    (format!("{list}/size"), Set::Number(size))
}

fn one_paired() -> Values {
    let mut values = own(&fixture());
    values.extend(pc(
        "hosts",
        1,
        "PC-1",
        "Wohnzimmer Büro 電脳",
        Some(fixture_host().certificate_pem()),
    ));
    values.push(size("hosts", 1));
    values
}

#[test]
fn a_paired_pc_comes_over_whole_from_every_system() {
    for (system, settings) in everywhere(&one_paired()) {
        assert!(settings.is_moonlight(), "{system}");
        let import = settings.import(OWN_ID, false);
        assert_eq!(import.key, KeyUse::Taken, "{system}");
        let identity = import.identity.expect(system);
        assert_eq!(identity.unique_id(), OWN_ID, "{system}: our own ID stays");
        assert_eq!(identity.certificate_der(), fixture().certificate_der());
        assert_eq!(
            identity.private_key_pkcs8(),
            fixture().private_key_pkcs8(),
            "{system}"
        );
        let [host] = import.hosts.as_slice() else {
            panic!("{system}: {:?}", import.hosts);
        };
        let shared = &host.shared;
        assert_eq!(shared.unique_id, "PC-1", "{system}");
        assert_eq!(shared.name, "Wohnzimmer Büro 電脳", "{system}");
        assert_eq!(shared.alias, None, "{system}");
        assert_eq!(shared.mac.as_deref(), Some("40:00:1A:FF:22:0A"), "{system}");
        assert_eq!(
            (shared.address.as_str(), shared.http_port),
            ("192.0.2.10", 47989)
        );
        assert_eq!(shared.other_addresses, ["2001:db8::7"], "{system}");
        assert_eq!(shared.remote_address.as_deref(), Some("203.0.113.7"));
        assert_eq!(host.remote_endpoint.as_ref().map(|e| e.port), Some(50000));
        assert_eq!(
            host.server_certificate_der().as_deref(),
            Some(fixture_host().certificate_der()),
            "{system}"
        );
    }
}

/// Qt 5 escaped every character past ASCII; its files are still around.
#[test]
fn names_written_by_qt_5_read_the_same() {
    for name in ["Büro", "電脳", "🎮 PC", "Bübe 1a"] {
        let units: Vec<u16> = name.encode_utf16().collect();
        let mut file = b"[hosts]\n1\\uuid=a\n1\\localaddress=pc.lan\nsize=1\n1\\hostname=".to_vec();
        // An escape is followed by an escaped hex digit, as Qt writes it.
        file.extend(ini_value(&units, true));
        let hosts = MoonlightSettings::from_ini(&file)
            .import(OWN_ID, false)
            .hosts;
        assert_eq!(hosts[0].shared.name, name);
    }
}

#[test]
fn the_key_is_taken_only_without_a_pairing_here_and_only_when_it_fits() {
    let of = |certificate: &str, key: &str| {
        let mut values = one_paired();
        values[0].1 = Set::Bytes(certificate.into());
        values[1].1 = Set::Bytes(key.into());
        values
    };
    let (mine, other) = (fixture(), fixture_other());
    let good = of(mine.certificate_pem(), mine.private_key_pem());
    let cut = &mine.private_key_pem()[..900];
    for (what, values, paired, want) in [
        ("fits", good.clone(), false, KeyUse::Taken),
        ("fits, but a PC is paired here", good, true, KeyUse::KeptOwn),
        (
            "another certificate's key",
            of(mine.certificate_pem(), other.private_key_pem()),
            false,
            KeyUse::Unusable,
        ),
        (
            "cut off",
            of(mine.certificate_pem(), cut),
            false,
            KeyUse::Unusable,
        ),
        (
            "no key",
            of(mine.certificate_pem(), ""),
            false,
            KeyUse::Unusable,
        ),
        (
            "another kind of key",
            of(
                mine.certificate_pem(),
                "-----BEGIN PRIVATE KEY-----\nMC4CAQAwBQYDK2VwBCIEIAABAgMEBQYHCAkKCwwNDg8QERITFBUWFxgZGhscHR4f\n-----END PRIVATE KEY-----\n",
            ),
            false,
            KeyUse::Unusable,
        ),
    ] {
        for (system, settings) in everywhere(&values) {
            let import = settings.import(OWN_ID, paired);
            assert_eq!(import.key, want, "{what}, {system}");
            let taken = want == KeyUse::Taken;
            assert_eq!(import.identity.is_some(), taken, "{what}, {system}");
            // The PC comes either way, but never as paired with a key that isn't ours.
            assert_eq!(import.hosts.len(), 1, "{what}, {system}");
            let host = &import.hosts[0].shared;
            assert_eq!(host.server_certificate.is_some(), taken, "{what}, {system}");
            assert_eq!(host.manual, !taken, "an unpaired PC is saved: {what}");
            assert!(host.mac.is_some() && host.address == "192.0.2.10");
        }
    }
}

#[test]
fn moonlight_without_a_paired_pc_leaves_our_key_alone() {
    let mut values = own(&fixture());
    values.extend(pc("hosts", 1, "PC-1", "Desk", None));
    values.push(size("hosts", 1));
    for (system, settings) in everywhere(&values) {
        let import = settings.import(OWN_ID, false);
        assert_eq!(import.key, KeyUse::KeptOwn, "{system}");
        assert!(import.identity.is_none() && import.hosts[0].shared.manual);
    }
}

/// Moonlight writes the backup, then the list, then takes the backup away.
#[test]
fn a_backup_that_is_still_there_is_the_list_to_read() {
    let certificate = fixture_host();
    let certificate = Some(certificate.certificate_pem());
    let mut cut_off = own(&fixture());
    // The list lost its size and its second PC when the save was cut off.
    cut_off.extend(pc("hosts", 1, "PC-1", "Desk", certificate));
    cut_off.extend(pc("hostsbackup", 1, "PC-1", "Desk", certificate));
    cut_off.extend(pc("hostsbackup", 2, "PC-2", "Den", certificate));
    cut_off.push(size("hostsbackup", 2));
    for (system, settings) in everywhere(&cut_off) {
        assert_eq!(settings.host_list(), Some(("hostsbackup", 2)), "{system}");
        assert_eq!(settings.import(OWN_ID, false).hosts.len(), 2, "{system}");
    }
    // A backup cut off itself has no size yet: the list is still whole.
    let mut early = one_paired();
    early.extend(pc("hostsbackup", 1, "PC-9", "Half", certificate));
    for (system, settings) in everywhere(&early) {
        assert_eq!(settings.host_list(), Some(("hosts", 1)), "{system}");
        assert_eq!(
            settings.import(OWN_ID, false).hosts[0].shared.unique_id,
            "PC-1"
        );
    }
}

#[test]
fn a_custom_name_becomes_this_devices_name_for_the_pc() {
    let mut values = one_paired();
    let custom = values
        .iter_mut()
        .find(|(name, _)| name.ends_with("customname"))
        .unwrap();
    custom.1 = Set::Flag(true);
    for (system, settings) in everywhere(&values) {
        let hosts = settings.import(OWN_ID, false).hosts;
        assert_eq!(
            hosts[0].shared.alias.as_deref(),
            Some("Wohnzimmer Büro 電脳"),
            "{system}"
        );
    }
}

#[test]
fn limits_hold_and_unusable_pcs_are_left_out() {
    let mut many = own(&fixture());
    for n in 1..=MAX_HOSTS + 1 {
        many.extend(pc("hosts", n, &format!("PC-{n}"), "Desk", None));
    }
    many.push(size("hosts", MAX_HOSTS as i64 + 1));
    for (system, settings) in everywhere(&many) {
        assert_eq!(
            settings.import(OWN_ID, false).hosts.len(),
            MAX_HOSTS,
            "{system}"
        );
    }

    let set = |name: &str, value: Set| {
        let mut values = one_paired();
        let name = format!("hosts/1/{name}");
        values.iter_mut().find(|(n, _)| *n == name).unwrap().1 = value;
        values
    };
    for bad in ["", "two words", "line\nbreak"] {
        for (system, settings) in everywhere(&set("uuid", text(bad))) {
            assert!(
                settings.import(OWN_ID, false).hosts.is_empty(),
                "{bad:?}, {system}"
            );
        }
    }
    // A bad address costs that address only; a bad size costs the list.
    for bad in ["http://192.0.2.1/", "0.0.0.0", "a b"] {
        for (system, settings) in everywhere(&set("localaddress", text(bad))) {
            let host = &settings.import(OWN_ID, false).hosts[0].shared;
            assert_eq!(host.address, "2001:db8::7", "{bad:?}, {system}");
        }
    }
    let name = "\u{202e}Desk\u{7}\n".to_owned() + &"x".repeat(500);
    for (system, settings) in everywhere(&set("hostname", Set::Text(name.clone()))) {
        let host = &settings.import(OWN_ID, false).hosts[0].shared;
        assert!(host.name.starts_with("Deskxx"), "{system}: {:?}", host.name);
        assert_eq!(host.name.chars().count(), 128, "{system}");
    }
    let long = Set::Text("x".repeat(MAX_VALUE_BYTES + 1));
    for (system, settings) in everywhere(&set("uuid", long)) {
        assert!(settings.import(OWN_ID, false).hosts.is_empty(), "{system}");
    }
    for wrong in [-1, 0] {
        let mut values = one_paired();
        values.last_mut().unwrap().1 = Set::Number(wrong);
        for (system, settings) in everywhere(&values) {
            assert!(
                settings.import(OWN_ID, false).hosts.is_empty(),
                "{wrong}, {system}"
            );
        }
    }
}

#[test]
fn another_programs_file_is_not_moonlights() {
    let other = b"[General]\nname=x\n[hosts]\n1\\hostname=y\n; size=3\n";
    assert!(!MoonlightSettings::from_ini(other).is_moonlight());
    assert!(!MoonlightSettings::from_ini(b"").is_moonlight());
    assert!(
        !MoonlightSettings::from_plist("<plist version=\"1.0\"><dict/></plist>").is_moonlight()
    );
    assert!(!MoonlightSettings::from_plist("bplist00").is_moonlight());
}

/// Client commands are desktop Nightjar settings, never part of Moonlight's settings file or a
/// PC taken over from it.
#[test]
fn moonlight_settings_never_carry_client_commands() {
    let mut values = one_paired();
    values.push((
        "client_command_start".into(),
        text("taskkill /im steam.exe"),
    ));
    values.push((
        "hosts/1/client_command_start".into(),
        text("taskkill /im steam.exe"),
    ));
    for (system, settings) in everywhere(&values) {
        let import = settings.import(OWN_ID, true);
        let shown = format!("{:?}", import.hosts);
        assert!(!shown.contains("steam.exe"), "{system}: {shown}");
    }
}

/// Whatever holds the key says nothing of it when it is printed.
#[test]
fn nothing_that_holds_the_key_prints_it() {
    let identity = fixture();
    let secret = identity.private_key_pem().lines().nth(3).unwrap();
    let file = IdentityFile {
        unique_id: identity.unique_id().into(),
        certificate_pem: identity.certificate_pem().into(),
        private_key_pem: identity.private_key_pem().into(),
    };
    let dir = temp_dir("moonlight-debug");
    let store = IdentityStore::open(&dir);
    store.save_identity(&file).unwrap();
    let loaded = store.load_or_create(None, None, None).unwrap();
    let settings = registry(&one_paired());
    let import = settings.import(OWN_ID, false);
    for shown in [
        format!("{settings:?}"),
        format!("{import:?}"),
        format!("{file:?}"),
        format!("{loaded:?}"),
    ] {
        assert!(
            !shown.contains(secret) && !shown.contains("PRIVATE"),
            "{shown}"
        );
        let bytes = format!("{:?}", &identity.private_key_pkcs8()[..8]);
        assert!(!shown.contains(bytes.trim_matches(['[', ']'])), "{shown}");
    }
    let _ = std::fs::remove_dir_all(&dir);
}

/// Two windows that start on a new device each make a key: both go on with the one saved first.
#[test]
fn the_second_window_of_a_new_device_takes_the_first_ones_key() {
    let dir = temp_dir("first-key");
    let file = |identity: &ClientIdentity| IdentityFile {
        unique_id: OWN_ID.into(),
        certificate_pem: identity.certificate_pem().into(),
        private_key_pem: identity.private_key_pem().into(),
    };
    let (first, second) = (file(&fixture()), file(&fixture_other()));
    let windows = [IdentityStore::open(&dir), IdentityStore::open(&dir)];
    assert!(windows[0].save_first(&first).unwrap() == first);
    assert!(windows[1].save_first(&second).unwrap() == first);
    assert!(windows[1].identity().unwrap() == Some(first.clone()));
    // One that can't be read may be recovered, so it is no missing one.
    std::fs::write(dir.join("identity.json"), "{ damaged").unwrap();
    assert!(windows[1].save_first(&second).is_err());
    assert_eq!(
        std::fs::read_to_string(dir.join("identity.json")).unwrap(),
        "{ damaged"
    );
    let _ = std::fs::remove_dir_all(&dir);
}

/// The new key goes in with a copy of the old one kept, and a stop right after leaves no PC that
/// claims to be paired: the offer comes back.
#[test]
fn the_old_key_is_kept_beside_the_new_one() {
    let dir = temp_dir("moonlight-identity");
    let store = IdentityStore::open(&dir);
    let file = |identity: &ClientIdentity| IdentityFile {
        unique_id: OWN_ID.into(),
        certificate_pem: identity.certificate_pem().into(),
        private_key_pem: identity.private_key_pem().into(),
    };
    let (old, new) = (file(&fixture_other()), file(&fixture()));
    store.save_identity(&old).unwrap();
    store.replace_identity(&new).unwrap();
    assert!(store.identity().unwrap() == Some(new.clone()));
    let copy = std::fs::read_to_string(dir.join("identity.json.before-moonlight")).unwrap();
    assert!(serde_json::from_str::<IdentityFile>(&copy).unwrap() == old);
    assert!(HostStore::open(&dir).all().is_empty());

    // Neither a read-only store nor a damaged file is replaced.
    let read_only = IdentityStore::open(&dir).read_only();
    assert!(read_only.replace_identity(&old).is_err());
    std::fs::write(dir.join("identity.json"), "{ damaged").unwrap();
    assert!(store.replace_identity(&new).is_err());
    assert_eq!(
        std::fs::read_to_string(dir.join("identity.json")).unwrap(),
        "{ damaged"
    );
    let _ = std::fs::remove_dir_all(&dir);
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(256))]

    #[test]
    fn any_name_survives_qts_escapes(name in "\\PC{1,40}") {
        let mut values = one_paired();
        let at = values.iter().position(|(n, _)| n == "hosts/1/uuid").unwrap();
        let id: String = name.chars().filter(|c| !c.is_whitespace()).collect();
        prop_assume!(!id.is_empty());
        values[at].1 = Set::Text(id.clone());
        for (system, settings) in everywhere(&values) {
            let hosts = settings.import(OWN_ID, true).hosts;
            prop_assert_eq!(&hosts[0].shared.unique_id, &id, "{}", system);
        }
    }

    #[test]
    fn a_file_cut_off_anywhere_never_gives_a_pairing_without_its_key(at in 0usize..6000) {
        let file = ini(&one_paired(), "\n");
        let settings = MoonlightSettings::from_ini(&file[..at.min(file.len())]);
        let import = settings.import(OWN_ID, false);
        let paired = import.hosts.iter().any(|h| h.shared.server_certificate.is_some());
        prop_assert_eq!(paired, import.identity.is_some());
    }

    #[test]
    fn any_bytes_are_read_without_a_panic(data in proptest::collection::vec(any::<u8>(), 0..600)) {
        let _ = MoonlightSettings::from_ini(&data).import(OWN_ID, false);
        let _ = MoonlightSettings::from_plist(&String::from_utf8_lossy(&data)).import(OWN_ID, false);
    }

    #[test]
    fn any_ini_like_text_is_read_without_a_panic(data in "(\\[|\\]|\"|;|=|,|\\\\|x|0|7|f|\n|\r|hosts|size|1| ){0,80}") {
        let _ = MoonlightSettings::from_ini(data.as_bytes()).import(OWN_ID, false);
    }

    #[test]
    fn any_xml_like_text_is_read_without_a_panic(data in "(<|>|/|dict|array|key|data|string|&|;|#x1;|1){0,80}") {
        let _ = MoonlightSettings::from_plist(&format!("<dict>{data}")).import(OWN_ID, false);
    }
}
