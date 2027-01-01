//! Shared by the standalone client, portable packet tests and Windows loopback suites.
//! Each crate owns its own snapshots. Compare exact bytes, including the final newline.

use std::{env, fs, path::Path};

#[track_caller]
pub fn check(case: &str, actual: &str) {
    let path = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/gamestream")
        .join(format!("{case}.txt"));
    assert!(!actual.contains('\r'), "escape CR in {case}");
    if env::var("RUBYLIGHT_UPDATE_GAMESTREAM").as_deref() == Ok("1") {
        assert!(
            env::var_os("CI").is_none() && env::var_os("GITHUB_ACTIONS").is_none(),
            "GameStream snapshots cannot be updated in CI"
        );
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(&path, actual).unwrap();
        return;
    }
    let expected =
        fs::read_to_string(&path).unwrap_or_else(|error| panic!("{}: {error}", path.display()));
    if expected != actual {
        let offset = expected
            .bytes()
            .zip(actual.bytes())
            .take_while(|(a, b)| a == b)
            .count();
        let line = actual.as_bytes()[..offset]
            .iter()
            .filter(|&&c| c == b'\n')
            .count();
        let at = |s: &str| {
            s.split_inclusive('\n')
                .nth(line)
                .map_or_else(|| "<EOF>".to_owned(), |value| format!("{value:?}"))
        };
        panic!(
            "{} line {}, byte {}\n- {}\n+ {}",
            path.display(),
            line + 1,
            offset,
            at(&expected),
            at(actual)
        );
    }
}
