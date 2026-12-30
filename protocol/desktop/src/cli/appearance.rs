//! Local look preview is a launcher mode, never a stream or link argument.

#[cfg(any(test, not(any(target_os = "ios", target_os = "tvos"))))]
use std::ffi::OsString;
use std::{path::PathBuf, sync::OnceLock};

static OVERRIDE: OnceLock<(bool, Option<PathBuf>)> = OnceLock::new();

pub(crate) fn appearance() -> (bool, Option<PathBuf>) {
    OVERRIDE.get().cloned().unwrap_or_default()
}

#[cfg(not(any(target_os = "ios", target_os = "tvos")))]
pub(crate) fn appearance_args(args: Vec<OsString>) -> Result<Vec<OsString>, &'static str> {
    let Some(mode) = parse(&args)? else {
        return Ok(args);
    };
    let _ = OVERRIDE.set(mode);
    Ok(Vec::new())
}

#[cfg(any(test, not(any(target_os = "ios", target_os = "tvos"))))]
fn parse(args: &[OsString]) -> Result<Option<(bool, Option<PathBuf>)>, &'static str> {
    match args.first().and_then(|v| v.to_str()) {
        Some("--own-look") if args.len() == 1 => Ok(Some((true, None))),
        Some("--plugin") if args.len() == 2 && !args[1].is_empty() => {
            Ok(Some((false, Some(PathBuf::from(&args[1])))))
        }
        Some("--plugin" | "--own-look") => Err("usage: nightjar --plugin <folder> | --own-look"),
        _ => Ok(None),
    }
}

#[cfg(test)]
#[test]
fn plugin_arguments_leave_other_modes_alone() {
    assert_eq!(
        parse(&["--plugin".into(), "new look".into()]),
        Ok(Some((false, Some("new look".into()))))
    );
    assert_eq!(parse(&["--own-look".into()]), Ok(Some((true, None))));
    assert!(parse(&["--plugin".into()]).is_err());
    assert_eq!(
        parse(&["stream".into(), "PC".into(), "--plugin".into()]),
        Ok(None)
    );
}
