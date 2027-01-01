//! Registration for a fixed helper installed next to this desktop program.
//! Never interpolate a browser value, an IPC address, or a program found on PATH.

use base64::{Engine, engine::general_purpose::STANDARD};
use serde::Serialize;
use std::path::Path;

use super::McpTarget;

#[derive(Clone, Debug, Serialize)]
pub struct Setup {
    pub cursor: String,
    pub vscode: String,
    pub claude_code: String,
    pub codex: String,
    pub other: String,
}

impl Setup {
    pub fn installed(target: McpTarget) -> Option<Self> {
        let exe = std::env::current_exe().ok()?;
        let root = exe.parent()?;
        let folder = match target {
            McpTarget::Host => root.to_owned(),
            #[cfg(target_os = "macos")]
            McpTarget::Nightjar => root.parent()?.join("Helpers"),
            #[cfg(not(target_os = "macos"))]
            McpTarget::Nightjar => root.join("assistant"),
        };
        let helper = folder.join(if cfg!(windows) {
            "rubylight-mcp.exe"
        } else {
            "rubylight-mcp"
        });
        if !helper.is_file() || helper.is_symlink() || folder.is_symlink() {
            return None;
        }
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            if helper.metadata().ok()?.permissions().mode() & 0o111 == 0 {
                return None;
            }
        }
        Self::at(&helper, target)
    }

    fn at(helper: &Path, target: McpTarget) -> Option<Self> {
        let command = helper.to_str()?;
        if !helper.is_absolute()
            || command.chars().any(|c| {
                c.is_control() || matches!(c, '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}')
            })
        {
            return None;
        }
        #[cfg(windows)]
        let quoted = {
            // Only a local drive. Reject cmd environment substitution and PowerShell interpolation.
            if !matches!(helper.components().next(), Some(std::path::Component::Prefix(p)) if matches!(p.kind(), std::path::Prefix::Disk(_)))
                || command.contains(['"', '%', '!', '$', '`'])
            {
                return None;
            }
            format!("\"{command}\"")
        };
        #[cfg(not(windows))]
        let quoted = format!("'{}'", command.replace('\'', "'\\''"));
        let (name, id) = match target {
            McpTarget::Host => ("rubylight", "host"),
            McpTarget::Nightjar => ("nightjar", "nightjar"),
        };
        let args = ["--assistant", "--target", id];
        let other = format!("{quoted} {}", args.join(" "));
        let mut config = serde_json::json!({"command":command,"args":args});
        let cursor = format!(
            "cursor://anysphere.cursor-deeplink/mcp/install?name={name}&config={}",
            encode(&STANDARD.encode(config.to_string()))
        );
        config["name"] = name.into();
        let vscode = format!("vscode:mcp/install?{}", encode(&config.to_string()));
        Some(Self {
            cursor,
            vscode,
            claude_code: format!("claude mcp add --transport stdio {name} -- {other}"),
            codex: format!("codex mcp add {name} -- {other}"),
            other,
        })
    }
}

fn encode(value: &str) -> String {
    use std::fmt::Write;
    let mut escaped = String::new();
    for byte in value.bytes() {
        if byte.is_ascii_alphanumeric() || b"-_.~".contains(&byte) {
            escaped.push(char::from(byte));
        } else {
            write!(escaped, "%{byte:02X}").unwrap();
        }
    }
    escaped
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_local_absolute_program_and_two_fixed_targets() {
        assert!(Setup::at(Path::new("rubylight-mcp"), McpTarget::Host).is_none());
        let root = if cfg!(windows) { "C:\\Apps" } else { "/opt" };
        for (target, name, id) in [
            (McpTarget::Host, "rubylight", "host"),
            (McpTarget::Nightjar, "nightjar", "nightjar"),
        ] {
            let path = Path::new(root)
                .join("A player's games")
                .join("rubylight-mcp");
            let setup = Setup::at(&path, target).unwrap();
            assert!(
                setup
                    .other
                    .ends_with(&format!(" --assistant --target {id}"))
            );
            assert_eq!(
                setup.codex,
                format!("codex mcp add {name} -- {}", setup.other)
            );
            assert!(setup.cursor.starts_with(&format!(
                "cursor://anysphere.cursor-deeplink/mcp/install?name={name}&config="
            )));
            assert!(setup.vscode.starts_with("vscode:mcp/install?%7B"));
            assert!(setup.vscode.contains("%20"));
            assert!(!setup.vscode.contains(' '));
            assert!(Setup::at(&path.join("bad\npath"), target).is_none());
            #[cfg(unix)]
            assert_eq!(
                setup.other,
                format!("'/opt/A player'\\''s games/rubylight-mcp' --assistant --target {id}")
            );
            #[cfg(windows)]
            assert!(Setup::at(&path.join("$env:HOME"), target).is_none());
        }
    }
}
