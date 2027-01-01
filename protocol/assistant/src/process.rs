//! Allowlisted, ownership-verified process lifecycle helper for the opt-in
//! `dev_process` MCP tool.
//!
//! Only `butterpollo` and `nightjar` process names are permitted, and no shell
//! interpreter is ever spawned. Destructive actions (`stop`, `restart`,
//! `force_kill`) fail closed and operate ONLY on PIDs launched by this
//! `rubylight-mcp` instance or explicitly declared in a `--manifest` JSON file
//! whose canonical full executable path and process creation identity verify
//! against the OS. `launch` and `restart` refuse bare executables and require
//! validated isolated `launch_args` matching the manifest's `profile_dir` and
//! MCP pipe/socket.

use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::Mutex;
use std::time::Duration;

use serde::{Deserialize, Serialize};

/// Error returned whenever a destructive action targets an unowned process.
pub const REFUSE_UNOWNED_ERR: &str =
    "refusing to stop unowned process; pass --manifest or launch an isolated test candidate";

/// Maximum tolerance (ms) when comparing a recorded `started_unix_ms` against
/// the OS-reported process creation timestamp (covers `/proc/stat` `btime`
/// integer-second truncation and launch jitter while rejecting PID reuse).
pub const PROCESS_START_TIME_TOLERANCE_MS: u64 = 2_000;

/// Lowest isolated loopback test port allowed in a [`RunManifest`].
pub const ISOLATED_PORT_MIN: u16 = 48_518;

/// Highest isolated loopback test port allowed in a [`RunManifest`].
pub const ISOLATED_PORT_MAX: u16 = 48_599;

/// Canonical Rubylight host port offsets relative to `--port` (`http`),
/// matching `butterpollo_config::config::Ports::from_base` exactly.
pub const HOST_PORT_OFFSETS: &[(&str, i32)] = &[
    ("https", -5),
    ("http", 0),
    ("web", 1),
    ("guest", 2),
    ("video", 9),
    ("control", 10),
    ("audio", 11),
    ("mic", 13),
    ("rtsp", 21),
];

fn host_port_offset(name: &str) -> Option<i32> {
    HOST_PORT_OFFSETS
        .iter()
        .find_map(|&(key, offset)| (key == name).then_some(offset))
}

/// OS-verified process identity combining full executable path and creation time.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ProcessIdentity {
    pub exe_path: PathBuf,
    pub started_unix_ms: u64,
}

impl ProcessIdentity {
    /// Queries the OS for the canonical executable path and creation timestamp
    /// (Unix ms) of `pid`, failing closed on any lookup error.
    pub fn query(pid: u32) -> Option<Self> {
        query_process_identity(pid)
    }
}

/// Optional JSON run manifest passed via `--manifest <path>` identifying an
/// isolated test candidate stack that `rubylight-mcp` is permitted to inspect
/// and manage.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct RunManifest {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub schema_version: Option<u32>,
    #[serde(default)]
    pub run_id: Option<String>,
    #[serde(default)]
    pub build_sha: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub created_utc: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub isolated: Option<bool>,
    #[serde(default)]
    pub host_pid: Option<u32>,
    #[serde(default)]
    pub host_exe: Option<PathBuf>,
    #[serde(default)]
    pub host_pipe: Option<PathBuf>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub host_started_unix_ms: Option<u64>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub host_launch_args: Vec<String>,
    #[serde(default)]
    pub client_pid: Option<u32>,
    #[serde(default)]
    pub client_exe: Option<PathBuf>,
    #[serde(default)]
    pub client_pipe: Option<PathBuf>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub client_started_unix_ms: Option<u64>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub client_launch_args: Vec<String>,
    #[serde(default)]
    pub profile_dir: Option<PathBuf>,
    #[serde(default)]
    pub ports: BTreeMap<String, u16>,
}

impl RunManifest {
    /// Validates that this manifest represents an isolated E2E candidate run.
    pub fn validate(&self) -> Result<(), String> {
        if self.isolated != Some(true) {
            return Err("manifest must set \"isolated\": true".to_owned());
        }
        if !self
            .run_id
            .as_deref()
            .map(str::trim)
            .is_some_and(|s| !s.is_empty())
        {
            return Err("manifest must set a non-empty \"run_id\"".to_owned());
        }
        let Some(profile_dir) = self.profile_dir.as_deref() else {
            return Err("manifest must set a non-empty isolated \"profile_dir\"".to_owned());
        };
        if profile_dir.to_string_lossy().trim().is_empty() {
            return Err("manifest must set a non-empty isolated \"profile_dir\"".to_owned());
        }
        if is_installed_profile_dir(profile_dir) {
            return Err(format!(
                "manifest profile_dir '{}' must not point to the installed service config",
                profile_dir.display()
            ));
        }
        self.validate_ports()?;
        Ok(())
    }

    /// Validates that `self.ports` is non-empty, stays strictly inside
    /// `ISOLATED_PORT_MIN..=ISOLATED_PORT_MAX` off all installed default ports,
    /// and that any declared Rubylight host service ports match the exact
    /// `Ports::from_base` offsets (`https = base - 5`, `http = base`,
    /// `web = base + 1`, `guest = base + 2`, `video = base + 9`,
    /// `control = base + 10`, `audio = base + 11`, `mic = base + 13`,
    /// `rtsp = base + 21`).
    ///
    /// Returns the inferred host base port (`--port`) when any known host
    /// service port is declared.
    pub fn validate_ports(&self) -> Result<Option<u16>, String> {
        if self.ports.is_empty() {
            return Err(format!(
                "manifest \"ports\" must be non-empty with ports in {ISOLATED_PORT_MIN}..={ISOLATED_PORT_MAX}"
            ));
        }
        for (name, &port) in &self.ports {
            if name.trim().is_empty() {
                return Err("manifest \"ports\" contains an empty port name".to_owned());
            }
            if is_installed_default_port(port) {
                return Err(format!(
                    "manifest port '{name}'={port} collides with installed Rubylight default service port"
                ));
            }
            if !(ISOLATED_PORT_MIN..=ISOLATED_PORT_MAX).contains(&port) {
                return Err(format!(
                    "manifest port '{name}'={port} is outside the isolated port range {ISOLATED_PORT_MIN}..={ISOLATED_PORT_MAX}"
                ));
            }
        }

        let inferred_base: Option<i32> = if let Some(&http_port) = self.ports.get("http") {
            Some(i32::from(http_port))
        } else {
            self.ports.iter().find_map(|(name, &port)| {
                host_port_offset(name).map(|offset| i32::from(port) - offset)
            })
        };

        if let Some(base) = inferred_base {
            for &(svc, offset) in HOST_PORT_OFFSETS {
                let derived = base + offset;
                let Ok(derived_u16) = u16::try_from(derived) else {
                    return Err(format!(
                        "manifest host base port {base} derives out-of-range '{svc}' port {derived}"
                    ));
                };
                if is_installed_default_port(derived_u16) {
                    return Err(format!(
                        "manifest host base port {base} derives '{svc}'={derived_u16} which collides with installed Rubylight default service port"
                    ));
                }
                if !(ISOLATED_PORT_MIN..=ISOLATED_PORT_MAX).contains(&derived_u16) {
                    return Err(format!(
                        "manifest host base port {base} derives '{svc}'={derived_u16} outside the isolated port range {ISOLATED_PORT_MIN}..={ISOLATED_PORT_MAX}"
                    ));
                }
                if let Some(&actual) = self.ports.get(svc)
                    && actual != derived_u16
                {
                    return Err(format!(
                        "manifest port '{svc}'={actual} is inconsistent with host base port {base} (expected {derived_u16} = base {offset:+})"
                    ));
                }
            }
            return Ok(Some(base as u16));
        }

        Ok(None)
    }

    /// Returns the validated isolated host `--port` base port declared by this
    /// manifest, failing closed if no host service port is declared or offsets
    /// are inconsistent.
    pub fn host_base_port(&self) -> Result<u16, String> {
        self.validate_ports()?.ok_or_else(|| {
            format!(
                "manifest \"ports\" must declare an isolated host 'http' base port (deriving {ISOLATED_PORT_MIN}..={ISOLATED_PORT_MAX})"
            )
        })
    }

    /// Loads and validates a JSON run manifest from disk.
    pub fn load(path: &Path) -> Result<Self, String> {
        let raw = std::fs::read_to_string(path)
            .map_err(|err| format!("failed to read --manifest {}: {err}", path.display()))?;
        let manifest: Self = serde_json::from_str(&raw)
            .map_err(|err| format!("invalid --manifest JSON {}: {err}", path.display()))?;
        manifest
            .validate()
            .map_err(|err| format!("invalid --manifest {}: {err}", path.display()))?;
        Ok(manifest)
    }

    /// Returns the declared PID for `target`, if present.
    pub fn pid_for(&self, target: ManagedProcess) -> Option<u32> {
        match target {
            ManagedProcess::Butterpollo => self.host_pid,
            ManagedProcess::Nightjar => self.client_pid,
        }
    }

    /// Returns the declared executable path for `target`, if present.
    pub fn exe_for(&self, target: ManagedProcess) -> Option<&Path> {
        match target {
            ManagedProcess::Butterpollo => self.host_exe.as_deref(),
            ManagedProcess::Nightjar => self.client_exe.as_deref(),
        }
    }

    /// Returns the declared IPC pipe/socket path for `target`, if present.
    pub fn pipe_for(&self, target: ManagedProcess) -> Option<&Path> {
        match target {
            ManagedProcess::Butterpollo => self.host_pipe.as_deref(),
            ManagedProcess::Nightjar => self.client_pipe.as_deref(),
        }
    }

    /// Returns the recorded creation timestamp (Unix ms) for `target`, if present.
    pub fn started_unix_ms_for(&self, target: ManagedProcess) -> Option<u64> {
        match target {
            ManagedProcess::Butterpollo => self.host_started_unix_ms,
            ManagedProcess::Nightjar => self.client_started_unix_ms,
        }
    }

    /// Returns the declared isolated launch arguments for `target`.
    pub fn launch_args_for(&self, target: ManagedProcess) -> &[String] {
        match target {
            ManagedProcess::Butterpollo => &self.host_launch_args,
            ManagedProcess::Nightjar => &self.client_launch_args,
        }
    }

    fn launch_args_field_name(target: ManagedProcess) -> &'static str {
        match target {
            ManagedProcess::Butterpollo => "host_launch_args",
            ManagedProcess::Nightjar => "client_launch_args",
        }
    }

    fn started_unix_ms_field_name(target: ManagedProcess) -> &'static str {
        match target {
            ManagedProcess::Butterpollo => "host_started_unix_ms",
            ManagedProcess::Nightjar => "client_started_unix_ms",
        }
    }
}

/// Allowlisted target processes managed by `dev_process`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ManagedProcess {
    Butterpollo,
    Nightjar,
}

impl ManagedProcess {
    /// Parses a caller-supplied process name strictly against the allowlist.
    pub fn parse_allowlisted(name: &str) -> Result<Self, String> {
        match name.trim().to_ascii_lowercase().as_str() {
            "butterpollo" | "butterpollo.exe" | "rubylight" | "rubylight-host" => {
                Ok(Self::Butterpollo)
            }
            "nightjar" | "nightjar.exe" | "nightjar-desktop" | "nightjar-desktop.exe" => {
                Ok(Self::Nightjar)
            }
            other => Err(format!(
                "process '{other}' is not allowlisted; allowed values are: butterpollo, nightjar"
            )),
        }
    }

    /// Canonical executable name for this target.
    pub fn executable(self) -> &'static str {
        match (self, cfg!(windows)) {
            (Self::Butterpollo, false) => "butterpollo",
            (Self::Butterpollo, true) => "butterpollo.exe",
            (Self::Nightjar, false) => "nightjar",
            (Self::Nightjar, true) => "nightjar.exe",
        }
    }

    /// Matching process name stems checked during status/discovery operations.
    #[cfg(not(windows))]
    fn match_names(self) -> &'static [&'static str] {
        match self {
            Self::Butterpollo => &["butterpollo", "butterpollo.exe"],
            Self::Nightjar => &[
                "nightjar",
                "nightjar.exe",
                "nightjar-desktop",
                "nightjar-desktop.exe",
            ],
        }
    }
}

/// Action supported by `dev_process`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ProcessAction {
    Status,
    Launch,
    Stop,
    Restart,
    ForceKill,
}

/// Result returned by [`ProcessManager::execute`].
#[derive(Clone, Debug, Serialize)]
pub struct ProcessResult {
    pub process: ManagedProcess,
    pub action: ProcessAction,
    pub running: bool,
    pub owned: bool,
    pub pids: Vec<u32>,
    pub owned_pids: Vec<u32>,
    pub unowned_pids: Vec<u32>,
    pub detail: String,
}

#[derive(Debug)]
struct OwnedEntry {
    target: ManagedProcess,
    exe_path: PathBuf,
    started_unix_ms: Option<u64>,
    child: Option<std::process::Child>,
}

/// Tracks processes owned by this `rubylight-mcp` instance or explicitly
/// declared in a [`RunManifest`] so destructive actions never target installed
/// user processes.
pub struct ProcessManager {
    manifest: Option<RunManifest>,
    owned: Mutex<HashMap<u32, OwnedEntry>>,
}

impl ProcessManager {
    /// Creates a process manager backed by an optional run manifest.
    pub fn new(manifest: Option<RunManifest>) -> Self {
        Self {
            manifest,
            owned: Mutex::new(HashMap::new()),
        }
    }

    /// Returns the loaded run manifest, if any.
    pub fn manifest(&self) -> Option<&RunManifest> {
        self.manifest.as_ref()
    }

    fn register_owned_child(
        &self,
        target: ManagedProcess,
        child: std::process::Child,
        exe_path: PathBuf,
    ) -> u32 {
        let pid = child.id();
        self.register_owned_inner(target, pid, exe_path, Some(child));
        pid
    }

    fn register_owned_inner(
        &self,
        target: ManagedProcess,
        pid: u32,
        exe_path: PathBuf,
        child: Option<std::process::Child>,
    ) {
        let identity = query_process_identity(pid);
        let resolved = identity
            .as_ref()
            .map(|id| id.exe_path.clone())
            .unwrap_or(exe_path);
        let canonical = std::fs::canonicalize(&resolved).unwrap_or(resolved);
        let started_unix_ms = identity.map(|id| id.started_unix_ms);
        if let Ok(mut guard) = self.owned.lock() {
            guard.insert(
                pid,
                OwnedEntry {
                    target,
                    exe_path: canonical,
                    started_unix_ms,
                    child,
                },
            );
        }
    }

    /// Reaps any exited direct child processes so they do not linger as zombies.
    fn reap_owned(&self, pids: &[u32]) {
        if let Ok(mut guard) = self.owned.lock() {
            for &pid in pids {
                if let Some(entry) = guard.get_mut(&pid)
                    && let Some(child) = entry.child.as_mut()
                {
                    let _ = child.try_wait();
                }
            }
        }
    }

    /// Removes a PID from the owned table (e.g. after stopping it).
    fn unregister_owned(&self, pid: u32) {
        if let Ok(mut guard) = self.owned.lock() {
            guard.remove(&pid);
        }
    }

    /// Checks whether `pid` is verified as owned by this manager (either spawned
    /// by this instance or declared in the manifest) by checking BOTH full
    /// canonical executable path AND OS process creation time (fail closed).
    pub fn is_verified_owned(&self, target: ManagedProcess, pid: u32) -> bool {
        let expected_owned = self.owned.lock().ok().and_then(|g| {
            g.get(&pid)
                .filter(|e| e.target == target)
                .map(|e| (e.exe_path.clone(), e.started_unix_ms))
        });
        if let Some((expected_exe, expected_started_ms)) = expected_owned {
            let Some(started_ms) = expected_started_ms else {
                return false;
            };
            let actual = query_process_identity(pid);
            return verify_identity(actual.as_ref(), &expected_exe, Some(started_ms));
        }

        if let Some(manifest) = &self.manifest
            && manifest.pid_for(target) == Some(pid)
            && let Some(expected_exe) = manifest.exe_for(target)
        {
            let actual = query_process_identity(pid);
            return verify_identity(
                actual.as_ref(),
                expected_exe,
                manifest.started_unix_ms_for(target),
            );
        }

        false
    }

    /// Validates that `target` has explicit isolated launch configuration in the
    /// loaded [`RunManifest`]:
    /// - `Butterpollo`: requires `--config-dir` matching `profile_dir` (and not
    ///   the installed profile dir) AND `--mcp-pipe`/`--mcp-socket` matching `host_pipe`.
    /// - `Nightjar`: requires `--enable-mcp-bridge` AND `--mcp-socket` matching
    ///   `client_pipe`, rejects `--config-dir`/`--profile-dir` (Nightjar isolates
    ///   via `NIGHTJAR_CONFIG_DIR`, which `dev_process` sets automatically).
    ///
    /// Fails closed whenever any isolation requirement is missing or mismatched.
    pub fn validate_isolated_launch(
        &self,
        target: ManagedProcess,
    ) -> Result<(PathBuf, Vec<String>, PathBuf), String> {
        let Some(manifest) = &self.manifest else {
            return Err(format!(
                "refusing to launch or restart {}: --manifest with isolated launch_args is required (or launch isolated test candidates via tools/mcp_e2e.py)",
                target.executable()
            ));
        };

        if manifest.isolated != Some(true) {
            return Err(format!(
                "refusing to launch or restart {}: manifest must set isolated=true (use tools/mcp_e2e.py to build an isolated RunManifest)",
                target.executable()
            ));
        }

        let Some(exe_path) = manifest.exe_for(target) else {
            return Err(format!(
                "refusing to launch or restart {}: manifest is missing an explicit executable path (or launch via tools/mcp_e2e.py)",
                target.executable()
            ));
        };
        if !is_full_abs_path(exe_path, cfg!(windows)) {
            return Err(format!(
                "refusing to launch or restart {}: manifest executable path '{}' must be an absolute path",
                target.executable(),
                exe_path.display()
            ));
        }

        let Some(profile_dir) = manifest.profile_dir.as_deref() else {
            return Err(format!(
                "refusing to launch or restart {}: manifest is missing an isolated profile_dir (or launch via tools/mcp_e2e.py)",
                target.executable()
            ));
        };
        if profile_dir.to_string_lossy().trim().is_empty() || is_installed_profile_dir(profile_dir)
        {
            return Err(format!(
                "refusing to launch or restart {}: manifest profile_dir '{}' is empty or points to the installed service config",
                target.executable(),
                profile_dir.display()
            ));
        }

        let Some(pipe_path) = manifest.pipe_for(target) else {
            return Err(format!(
                "refusing to launch or restart {}: manifest is missing an isolated IPC pipe/socket path (or launch via tools/mcp_e2e.py)",
                target.executable()
            ));
        };
        if pipe_path.as_os_str().is_empty() {
            return Err(format!(
                "refusing to launch or restart {}: manifest IPC pipe/socket path must not be empty",
                target.executable()
            ));
        }

        let args = manifest.launch_args_for(target);
        let field_name = RunManifest::launch_args_field_name(target);
        match target {
            ManagedProcess::Butterpollo => {
                if args.is_empty() {
                    return Err(format!(
                        "refusing to launch or restart {} bare: manifest '{field_name}' is empty; explicit isolated launch_args with --config-dir, --port, and --mcp-pipe/--mcp-socket matching the manifest are required (or use tools/mcp_e2e.py)",
                        target.executable()
                    ));
                }

                let expected_port = manifest.host_base_port().map_err(|err| {
                    format!(
                        "refusing to launch or restart {}: {err}",
                        target.executable()
                    )
                })?;

                let arg_port_raw = extract_unique_cli_flag_value(args, &["--port"])
                    .map_err(|err| {
                        format!(
                            "refusing to launch or restart {}: manifest '{field_name}' has invalid --port: {err}",
                            target.executable()
                        )
                    })?
                    .ok_or_else(|| {
                        format!(
                            "refusing to launch or restart {}: manifest '{field_name}' must pass --port {expected_port} matching the manifest's isolated HTTP/base port (or use tools/mcp_e2e.py)",
                            target.executable()
                        )
                    })?;
                let arg_port: u16 = arg_port_raw.trim().parse().map_err(|_| {
                    format!(
                        "refusing to launch or restart {}: launch_args --port '{arg_port_raw}' is not a valid port number (expected {expected_port})",
                        target.executable()
                    )
                })?;
                if is_installed_default_port(arg_port) || arg_port != expected_port {
                    return Err(format!(
                        "refusing to launch or restart {}: launch_args --port {arg_port} does not match isolated manifest host base port {expected_port}",
                        target.executable()
                    ));
                }

                let arg_profile = extract_unique_cli_flag_value(args, &["--config-dir"])
                    .map_err(|err| {
                        format!(
                            "refusing to launch or restart {}: manifest '{field_name}' has invalid --config-dir: {err}",
                            target.executable()
                        )
                    })?
                    .ok_or_else(|| {
                        format!(
                            "refusing to launch or restart {}: manifest '{field_name}' must pass --config-dir matching '{}' (or use tools/mcp_e2e.py)",
                            target.executable(),
                            profile_dir.display()
                        )
                    })?;
                let arg_profile_path = Path::new(arg_profile);
                if is_installed_profile_dir(arg_profile_path)
                    || !isolated_paths_equivalent(profile_dir, arg_profile_path, cfg!(windows))
                {
                    return Err(format!(
                        "refusing to launch or restart {}: launch_args --config-dir '{}' does not match isolated manifest profile_dir '{}'",
                        target.executable(),
                        arg_profile,
                        profile_dir.display()
                    ));
                }

                let arg_pipe = extract_unique_cli_flag_value(args, &["--mcp-pipe", "--mcp-socket"])
                    .map_err(|err| {
                        format!(
                            "refusing to launch or restart {}: manifest '{field_name}' has invalid MCP endpoint flag: {err}",
                            target.executable()
                        )
                    })?
                    .ok_or_else(|| {
                        format!(
                            "refusing to launch or restart {}: manifest '{field_name}' must pass --mcp-pipe or --mcp-socket matching '{}' (or use tools/mcp_e2e.py)",
                            target.executable(),
                            pipe_path.display()
                        )
                    })?;
                if !isolated_endpoints_equivalent(pipe_path, Path::new(arg_pipe), cfg!(windows)) {
                    return Err(format!(
                        "refusing to launch or restart {}: launch_args MCP endpoint '{}' does not match manifest host_pipe '{}'",
                        target.executable(),
                        arg_pipe,
                        pipe_path.display()
                    ));
                }
            }
            ManagedProcess::Nightjar => {
                if args.is_empty() {
                    return Err(format!(
                        "refusing to launch or restart {} bare: manifest '{field_name}' is empty; explicit isolated launch_args with --enable-mcp-bridge and --mcp-socket matching the manifest are required (Nightjar isolates via NIGHTJAR_CONFIG_DIR set automatically by dev_process, or use tools/mcp_e2e.py)",
                        target.executable()
                    ));
                }

                if has_cli_flag(args, &["--config-dir", "--profile-dir"]) {
                    return Err(format!(
                        "refusing to launch or restart {}: manifest '{field_name}' must not pass --config-dir or --profile-dir; Nightjar isolates via NIGHTJAR_CONFIG_DIR, which dev_process sets automatically to '{}'",
                        target.executable(),
                        profile_dir.display()
                    ));
                }

                if has_cli_flag(args, &["--mcp-pipe"]) {
                    return Err(format!(
                        "refusing to launch or restart {}: manifest '{field_name}' must not pass --mcp-pipe; Nightjar uses --mcp-socket matching '{}'",
                        target.executable(),
                        pipe_path.display()
                    ));
                }

                if !args.iter().any(|arg| arg == "--enable-mcp-bridge") {
                    return Err(format!(
                        "refusing to launch or restart {}: manifest '{field_name}' must pass --enable-mcp-bridge (or use tools/mcp_e2e.py)",
                        target.executable()
                    ));
                }

                let arg_pipe = extract_unique_cli_flag_value(args, &["--mcp-socket"])
                    .map_err(|err| {
                        format!(
                            "refusing to launch or restart {}: manifest '{field_name}' has invalid --mcp-socket: {err}",
                            target.executable()
                        )
                    })?
                    .ok_or_else(|| {
                        format!(
                            "refusing to launch or restart {}: manifest '{field_name}' must pass --mcp-socket matching '{}' (or use tools/mcp_e2e.py)",
                            target.executable(),
                            pipe_path.display()
                        )
                    })?;
                if !isolated_endpoints_equivalent(pipe_path, Path::new(arg_pipe), cfg!(windows)) {
                    return Err(format!(
                        "refusing to launch or restart {}: launch_args --mcp-socket '{}' does not match manifest client_pipe '{}'",
                        target.executable(),
                        arg_pipe,
                        pipe_path.display()
                    ));
                }
            }
        }

        Ok((
            exe_path.to_path_buf(),
            args.to_vec(),
            profile_dir.to_path_buf(),
        ))
    }

    fn refusal_reason(&self, target: ManagedProcess, unowned_pids: &[u32]) -> String {
        if let Some(manifest) = &self.manifest
            && let Some(mpid) = manifest.pid_for(target)
            && unowned_pids.contains(&mpid)
        {
            let started_field = RunManifest::started_unix_ms_field_name(target);
            match manifest.started_unix_ms_for(target) {
                None | Some(0) => {
                    return format!(
                        "{REFUSE_UNOWNED_ERR}: manifest declares pid {mpid} for {} without a non-zero '{started_field}' process creation timestamp",
                        target.executable()
                    );
                }
                Some(expected_ms) => {
                    if let Some(expected_exe) = manifest.exe_for(target)
                        && let Some(actual) = query_process_identity(mpid)
                        && paths_match_full_with_mode(expected_exe, &actual.exe_path, cfg!(windows))
                        && actual.started_unix_ms.abs_diff(expected_ms)
                            > PROCESS_START_TIME_TOLERANCE_MS
                    {
                        return format!(
                            "{REFUSE_UNOWNED_ERR}: manifest pid {mpid} '{started_field}' ({expected_ms} ms) does not match OS process creation time ({} ms); refusing possible PID reuse",
                            actual.started_unix_ms
                        );
                    }
                }
            }
        }
        REFUSE_UNOWNED_ERR.to_owned()
    }

    /// Partitions running PIDs for `target` into `(owned_pids, unowned_pids)`.
    fn partition_pids(&self, target: ManagedProcess) -> (Vec<u32>, Vec<u32>) {
        let mut candidates = find_pids(target);
        if let Ok(mut guard) = self.owned.lock() {
            guard.retain(|&pid, entry| {
                if let Some(child) = entry.child.as_mut()
                    && matches!(child.try_wait(), Ok(Some(_)))
                {
                    return false;
                }
                if entry.target == target && is_pid_alive(pid) && !candidates.contains(&pid) {
                    candidates.push(pid);
                }
                true
            });
        }
        if let Some(manifest) = &self.manifest
            && let Some(mpid) = manifest.pid_for(target)
            && is_pid_alive(mpid)
            && !candidates.contains(&mpid)
        {
            candidates.push(mpid);
        }
        candidates.sort_unstable();
        candidates.dedup();

        let mut owned = Vec::new();
        let mut unowned = Vec::new();
        for pid in candidates {
            if self.is_verified_owned(target, pid) {
                owned.push(pid);
            } else {
                unowned.push(pid);
            }
        }
        (owned, unowned)
    }

    /// Executes an allowlisted, ownership-verified process lifecycle action
    /// without invoking any shell.
    pub async fn execute(
        &self,
        target: ManagedProcess,
        action: ProcessAction,
    ) -> Result<ProcessResult, String> {
        match action {
            ProcessAction::Status => {
                let (owned_pids, unowned_pids) = self.partition_pids(target);
                let mut pids = owned_pids.clone();
                pids.extend_from_slice(&unowned_pids);
                pids.sort_unstable();
                let owned = !owned_pids.is_empty();
                let running = !pids.is_empty();
                let detail = if !running {
                    format!("{} is not running", target.executable())
                } else if owned && unowned_pids.is_empty() {
                    format!(
                        "{} running (owned pids: {owned_pids:?})",
                        target.executable()
                    )
                } else if owned {
                    format!(
                        "{} running (owned pids: {owned_pids:?}, unowned pids: {unowned_pids:?})",
                        target.executable()
                    )
                } else {
                    format!(
                        "{} running (unowned pids: {unowned_pids:?}; observation-only)",
                        target.executable()
                    )
                };
                Ok(ProcessResult {
                    process: target,
                    action,
                    running,
                    owned,
                    pids,
                    owned_pids,
                    unowned_pids,
                    detail,
                })
            }
            ProcessAction::Launch => {
                let (exe_path, launch_args, profile_dir) = self.validate_isolated_launch(target)?;
                let (owned_pids, unowned_pids) = self.partition_pids(target);
                if !owned_pids.is_empty() {
                    let mut pids = owned_pids.clone();
                    pids.extend_from_slice(&unowned_pids);
                    pids.sort_unstable();
                    return Ok(ProcessResult {
                        process: target,
                        action,
                        running: true,
                        owned: true,
                        pids,
                        owned_pids,
                        unowned_pids,
                        detail: format!("{} candidate is already running", target.executable()),
                    });
                }
                let run_id = self.manifest.as_ref().and_then(|m| m.run_id.as_deref());
                let (child, resolved_exe) =
                    launch_process(&exe_path, &launch_args, &profile_dir, run_id, target)?;
                let pid = self.register_owned_child(target, child, resolved_exe.clone());
                let mut pids = vec![pid];
                pids.extend_from_slice(&unowned_pids);
                pids.sort_unstable();
                Ok(ProcessResult {
                    process: target,
                    action,
                    running: true,
                    owned: true,
                    pids,
                    owned_pids: vec![pid],
                    unowned_pids,
                    detail: format!("launched owned {} (pid {pid})", resolved_exe.display()),
                })
            }
            ProcessAction::Stop => self.stop_owned(target, false, action).await,
            ProcessAction::ForceKill => self.stop_owned(target, true, action).await,
            ProcessAction::Restart => self.restart_owned(target, signal_pids).await,
        }
    }

    async fn restart_owned<FSignal>(
        &self,
        target: ManagedProcess,
        signal: FSignal,
    ) -> Result<ProcessResult, String>
    where
        FSignal: FnMut(&[u32], bool) -> Result<(), String>,
    {
        // Validate isolated launch config BEFORE stopping anything so bare/invalid
        // manifests fail closed without disrupting any running process.
        let (exe_path, launch_args, profile_dir) = self.validate_isolated_launch(target)?;
        let (owned_pids, unowned_pids) = self.partition_pids(target);
        if owned_pids.is_empty() && !unowned_pids.is_empty() {
            return Err(self.refusal_reason(target, &unowned_pids));
        }
        if !owned_pids.is_empty() {
            let stop_res = restart_stop_sequence(
                &owned_pids,
                signal,
                |pids| self.reap_owned(pids),
                |pid| is_pid_alive(pid) && self.is_verified_owned(target, pid),
                Duration::from_millis(300),
                Duration::from_millis(150),
            )
            .await;
            for &pid in &owned_pids {
                if !(is_pid_alive(pid) && self.is_verified_owned(target, pid)) {
                    self.unregister_owned(pid);
                }
            }
            stop_res?;
        }
        let run_id = self.manifest.as_ref().and_then(|m| m.run_id.as_deref());
        let (child, resolved_exe) =
            launch_process(&exe_path, &launch_args, &profile_dir, run_id, target)?;
        let pid = self.register_owned_child(target, child, resolved_exe.clone());
        let mut pids = vec![pid];
        pids.extend_from_slice(&unowned_pids);
        pids.sort_unstable();
        Ok(ProcessResult {
            process: target,
            action: ProcessAction::Restart,
            running: true,
            owned: true,
            pids,
            owned_pids: vec![pid],
            unowned_pids,
            detail: format!("restarted owned {} (pid {pid})", resolved_exe.display()),
        })
    }

    async fn stop_owned(
        &self,
        target: ManagedProcess,
        force: bool,
        action: ProcessAction,
    ) -> Result<ProcessResult, String> {
        let (owned_pids, unowned_pids) = self.partition_pids(target);
        if owned_pids.is_empty() {
            if !unowned_pids.is_empty() {
                return Err(self.refusal_reason(target, &unowned_pids));
            }
            return Ok(ProcessResult {
                process: target,
                action,
                running: false,
                owned: false,
                pids: Vec::new(),
                owned_pids: Vec::new(),
                unowned_pids: Vec::new(),
                detail: format!("{} is already stopped", target.executable()),
            });
        }

        // Re-verify immediately before signaling.
        let verified: Vec<u32> = owned_pids
            .into_iter()
            .filter(|&pid| self.is_verified_owned(target, pid))
            .collect();
        if verified.is_empty() {
            return Err(REFUSE_UNOWNED_ERR.to_owned());
        }

        signal_pids(&verified, force)?;
        let wait_ms = if force { 100 } else { 250 };
        tokio::time::sleep(Duration::from_millis(wait_ms)).await;
        self.reap_owned(&verified);

        let remaining_owned: Vec<u32> = verified
            .iter()
            .copied()
            .filter(|&pid| is_pid_alive(pid) && self.is_verified_owned(target, pid))
            .collect();
        for &pid in &verified {
            if !remaining_owned.contains(&pid) {
                self.unregister_owned(pid);
            }
        }

        let mut pids = remaining_owned.clone();
        pids.extend_from_slice(&unowned_pids);
        pids.sort_unstable();
        let verb = if force { "force-kill" } else { "terminate" };
        Ok(ProcessResult {
            process: target,
            action,
            running: !pids.is_empty(),
            owned: !remaining_owned.is_empty(),
            pids,
            owned_pids: remaining_owned,
            unowned_pids,
            detail: format!("sent {verb} signal to owned pids {verified:?}"),
        })
    }
}

fn launch_process(
    exe: &Path,
    args: &[String],
    profile_dir: &Path,
    run_id: Option<&str>,
    target: ManagedProcess,
) -> Result<(std::process::Child, PathBuf), String> {
    let mut cmd = std::process::Command::new(exe);
    cmd.args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    if matches!(target, ManagedProcess::Nightjar) {
        cmd.env("NIGHTJAR_CONFIG_DIR", profile_dir);
    }
    if let Some(id) = run_id.map(str::trim).filter(|s| !s.is_empty()) {
        cmd.env("RUBYLIGHT_RUN_ID", id);
        if matches!(target, ManagedProcess::Nightjar) {
            cmd.env("NIGHTJAR_MCP_RUN_ID", id);
        }
    }
    let child = cmd
        .spawn()
        .map_err(|err| format!("failed to launch '{}': {err}", exe.display()))?;
    let pid = child.id();
    #[cfg(unix)]
    wait_for_exec(pid);
    let resolved = query_process_identity(pid)
        .map(|id| id.exe_path)
        .or_else(|| std::fs::canonicalize(exe).ok())
        .unwrap_or_else(|| exe.to_path_buf());
    Ok((child, resolved))
}

/// `spawn` can return while the child is still a copy of this process. Its path would then be
/// noted as the child's, and the child refused as somebody else's later. Waits at most 1 s.
#[cfg(unix)]
fn wait_for_exec(pid: u32) {
    let Ok(own) = std::env::current_exe() else {
        return;
    };
    for _ in 0..500 {
        if query_process_identity(pid).is_none_or(|id| id.exe_path != own) {
            return;
        }
        std::thread::sleep(Duration::from_millis(2));
    }
}

fn has_cli_flag(args: &[String], names: &[&str]) -> bool {
    for arg in args {
        if arg == "--" {
            break;
        }
        if names.iter().any(|&flag| {
            arg == flag
                || arg
                    .strip_prefix(flag)
                    .is_some_and(|rest| rest.starts_with('='))
        }) {
            return true;
        }
    }
    false
}

fn is_installed_default_port(port: u16) -> bool {
    (47_984..=47_991).contains(&port) || matches!(port, 47_998 | 47_999 | 48_000 | 48_002 | 48_010)
}

fn extract_unique_cli_flag_value<'a>(
    args: &'a [String],
    names: &[&str],
) -> Result<Option<&'a str>, String> {
    let mut found: Option<&'a str> = None;
    let mut iter = args.iter();
    while let Some(arg) = iter.next() {
        if arg == "--" {
            break;
        }
        for &flag in names {
            if arg == flag {
                let val = iter
                    .next()
                    .map(String::as_str)
                    .filter(|v| !v.trim().is_empty())
                    .ok_or_else(|| format!("flag '{flag}' requires a non-empty value"))?;
                if found.replace(val).is_some() {
                    return Err(format!(
                        "duplicate CLI flag matching {:?} is not allowed",
                        names
                    ));
                }
                break;
            }
            if let Some(rest) = arg.strip_prefix(flag)
                && let Some(val) = rest.strip_prefix('=')
            {
                if val.trim().is_empty() {
                    return Err(format!("flag '{flag}' requires a non-empty value"));
                }
                if found.replace(val).is_some() {
                    return Err(format!(
                        "duplicate CLI flag matching {:?} is not allowed",
                        names
                    ));
                }
                break;
            }
        }
    }
    Ok(found)
}

fn path_matches_installed_profile_marker(normalized_forward: &str) -> bool {
    let norm = normalized_forward
        .replace('\\', "/")
        .trim_end_matches('/')
        .to_ascii_lowercase();
    let marker = "programdata/butterpollo/config";
    norm == marker
        || norm.ends_with(&format!("/{marker}"))
        || norm.contains(&format!("/{marker}/"))
        || norm.starts_with(&format!("{marker}/"))
}

fn lexical_normalize_forward(raw: &str) -> String {
    let replaced = raw.replace('\\', "/");
    let mut prefix = String::new();
    let rest = if let Some(after) = replaced.strip_prefix("//?/UNC/") {
        prefix.push_str("//");
        after
    } else if let Some(after) = replaced.strip_prefix("//?/") {
        after
    } else if let Some(after) = replaced.strip_prefix("//") {
        prefix.push_str("//");
        after
    } else if let Some(after) = replaced.strip_prefix('/') {
        prefix.push('/');
        after
    } else {
        replaced.as_str()
    };

    let mut stack: Vec<&str> = Vec::new();
    let mut has_drive = false;
    for (idx, part) in rest.split('/').enumerate() {
        if part.is_empty() || part == "." {
            continue;
        }
        if idx == 0
            && prefix.is_empty()
            && part.len() == 2
            && part.as_bytes()[0].is_ascii_alphabetic()
            && part.as_bytes()[1] == b':'
        {
            has_drive = true;
            stack.push(part);
            continue;
        }
        if part == ".." {
            let min_len = usize::from(has_drive);
            if stack.len() > min_len && stack.last() != Some(&"..") {
                stack.pop();
            } else if prefix.is_empty() && !has_drive {
                stack.push("..");
            }
            continue;
        }
        stack.push(part);
    }
    format!("{prefix}{}", stack.join("/"))
}

fn resolve_filesystem_path(path: &Path) -> PathBuf {
    let abs = if path.is_absolute() {
        path.to_path_buf()
    } else if let Ok(cwd) = std::env::current_dir() {
        cwd.join(path)
    } else {
        path.to_path_buf()
    };

    if let Ok(canon) = std::fs::canonicalize(&abs) {
        return canon;
    }

    // Walk up to the nearest existing ancestor, canonicalize it to follow any
    // symlinks/junctions, and re-append the non-existent tail components.
    let mut tail = Vec::new();
    let mut cur = abs.as_path();
    while let Some(name) = cur.file_name() {
        tail.push(name.to_os_string());
        let Some(parent) = cur.parent() else {
            break;
        };
        if let Ok(canon_parent) = std::fs::canonicalize(parent) {
            let mut resolved = canon_parent;
            for seg in tail.into_iter().rev() {
                resolved.push(seg);
            }
            return resolved;
        }
        cur = parent;
    }
    abs
}

fn is_installed_profile_dir(path: &Path) -> bool {
    let raw = path.to_string_lossy();
    if path_matches_installed_profile_marker(&lexical_normalize_forward(&raw)) {
        return true;
    }
    let resolved = resolve_filesystem_path(path);
    let resolved_str = resolved.to_string_lossy();
    path_matches_installed_profile_marker(&lexical_normalize_forward(&resolved_str))
}

fn normalize_windows_abs_path(path: &Path) -> Option<String> {
    let raw = path.to_string_lossy().replace('/', "\\");
    let stripped = if let Some(unc) = raw.strip_prefix(r"\\?\UNC\") {
        format!(r"\\{unc}")
    } else if let Some(rest) = raw.strip_prefix(r"\\?\") {
        rest.to_owned()
    } else {
        raw
    };
    let trimmed = stripped.trim_end_matches('\\');
    let bytes = trimmed.as_bytes();
    let is_drive_abs =
        bytes.len() >= 3 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':' && bytes[2] == b'\\';
    let is_unc_abs = trimmed.starts_with(r"\\") && trimmed.len() > 2;
    if !is_drive_abs && !is_unc_abs {
        return None;
    }
    Some(trimmed.to_ascii_lowercase())
}

fn is_full_abs_path(path: &Path, windows_semantics: bool) -> bool {
    if windows_semantics {
        normalize_windows_abs_path(path).is_some()
    } else {
        path.is_absolute()
    }
}

fn isolated_paths_equivalent(a: &Path, b: &Path, windows_semantics: bool) -> bool {
    let a_canon = resolve_filesystem_path(a);
    let b_canon = resolve_filesystem_path(b);
    let a_norm = lexical_normalize_forward(&a_canon.to_string_lossy());
    let b_norm = lexical_normalize_forward(&b_canon.to_string_lossy());
    if windows_semantics {
        if let (Some(na), Some(nb)) = (
            normalize_windows_abs_path(Path::new(&a_norm)),
            normalize_windows_abs_path(Path::new(&b_norm)),
        ) {
            return na == nb;
        }
        return a_norm
            .trim_end_matches('/')
            .eq_ignore_ascii_case(b_norm.trim_end_matches('/'));
    }
    a_norm == b_norm
}

fn isolated_endpoints_equivalent(a: &Path, b: &Path, windows_semantics: bool) -> bool {
    let a_str = a.to_string_lossy();
    let b_str = b.to_string_lossy();
    if windows_semantics
        || a_str.starts_with(r"\\.\pipe\")
        || b_str.starts_with(r"\\.\pipe\")
        || a_str.starts_with("//./pipe/")
        || b_str.starts_with("//./pipe/")
    {
        return a_str
            .replace('/', "\\")
            .trim_end_matches('\\')
            .eq_ignore_ascii_case(b_str.replace('/', "\\").trim_end_matches('\\'));
    }
    isolated_paths_equivalent(a, b, false)
}

/// Strictly compares full executable paths without EVER falling back to
/// filename-only matching. Both paths must be absolute.
fn paths_match_full_with_mode(expected: &Path, actual: &Path, windows_semantics: bool) -> bool {
    if !is_full_abs_path(expected, windows_semantics)
        || !is_full_abs_path(actual, windows_semantics)
    {
        return false;
    }

    let expected_canon = std::fs::canonicalize(expected).unwrap_or_else(|_| expected.to_path_buf());
    let actual_canon = std::fs::canonicalize(actual).unwrap_or_else(|_| actual.to_path_buf());

    if windows_semantics {
        let Some(exp) = normalize_windows_abs_path(&expected_canon) else {
            return false;
        };
        let Some(act) = normalize_windows_abs_path(&actual_canon) else {
            return false;
        };
        return act == exp;
    }

    if !expected_canon.is_absolute() || !actual_canon.is_absolute() {
        return false;
    }
    actual_canon == expected_canon
}

/// Verifies an OS-queried [`ProcessIdentity`] against an expected full
/// executable path and required non-zero creation timestamp (fail closed).
fn verify_identity_with_mode(
    actual: Option<&ProcessIdentity>,
    expected_exe: &Path,
    expected_started_unix_ms: Option<u64>,
    windows_semantics: bool,
) -> bool {
    let Some(actual) = actual else {
        return false;
    };
    if actual.started_unix_ms == 0 {
        return false;
    }
    let Some(expected_ms) = expected_started_unix_ms.filter(|&ms| ms > 0) else {
        return false;
    };
    if !paths_match_full_with_mode(expected_exe, &actual.exe_path, windows_semantics) {
        return false;
    }
    if actual.started_unix_ms.abs_diff(expected_ms) > PROCESS_START_TIME_TOLERANCE_MS {
        return false;
    }
    true
}

fn verify_identity(
    actual: Option<&ProcessIdentity>,
    expected_exe: &Path,
    expected_started_unix_ms: Option<u64>,
) -> bool {
    verify_identity_with_mode(
        actual,
        expected_exe,
        expected_started_unix_ms,
        cfg!(windows),
    )
}

// Linux /proc/<pid>/exe + /proc/<pid>/stat + /proc/stat lookup for exact
// executable path and process creation timestamp verification.
#[cfg(target_os = "linux")]
fn parse_linux_proc_stat(stat_contents: &str) -> Option<(char, u64)> {
    let close_paren = stat_contents.rfind(')')?;
    let rest = stat_contents.get(close_paren + 1..)?.trim_start();
    let mut fields = rest.split_whitespace();
    let state = fields.next()?.chars().next()?;
    // Field 3 (`state`) is index 0; field 22 (`starttime`) is index 19 (18 skips after `state`).
    let start_ticks = fields.nth(18)?.parse::<u64>().ok()?;
    Some((state, start_ticks))
}

#[cfg(target_os = "linux")]
fn linux_boot_time_secs() -> Option<u64> {
    let raw = std::fs::read_to_string("/proc/stat").ok()?;
    for line in raw.lines() {
        if let Some(val) = line.strip_prefix("btime ") {
            return val.trim().parse::<u64>().ok();
        }
    }
    None
}

// Linux /proc identity query (exe path + creation time); fails closed on any error.
#[cfg(target_os = "linux")]
pub(crate) fn query_process_identity(pid: u32) -> Option<ProcessIdentity> {
    if pid == 0 {
        return None;
    }
    let exe_path = std::fs::read_link(format!("/proc/{pid}/exe")).ok()?;
    if !exe_path.is_absolute() {
        return None;
    }
    let stat_raw = std::fs::read_to_string(format!("/proc/{pid}/stat")).ok()?;
    let (state, start_ticks) = parse_linux_proc_stat(&stat_raw)?;
    if state == 'Z' {
        return None;
    }
    let btime_secs = linux_boot_time_secs()?;
    // SAFETY: sysconf(_SC_CLK_TCK) has no preconditions on POSIX systems.
    let clk_tck_raw = unsafe { libc::sysconf(libc::_SC_CLK_TCK) };
    let clk_tck = u64::try_from(clk_tck_raw).ok().filter(|&v| v > 0)?;
    let started_unix_ms = btime_secs
        .checked_mul(1_000)?
        .checked_add((start_ticks.saturating_mul(1_000)) / clk_tck)?;
    (started_unix_ms > 0).then_some(ProcessIdentity {
        exe_path,
        started_unix_ms,
    })
}

// macOS ps lookup for full executable path and elapsed time without invoking a shell.
#[cfg(target_os = "macos")]
fn parse_ps_etime_secs(raw: &str) -> Option<u64> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return None;
    }
    let (days, hms) = match trimmed.split_once('-') {
        Some((d, rest)) => (d.parse::<u64>().ok()?, rest),
        None => (0, trimmed),
    };
    let parts: Vec<u64> = hms
        .split(':')
        .map(|p| p.parse::<u64>().ok())
        .collect::<Option<Vec<_>>>()?;
    let secs = match parts.as_slice() {
        [m, s] => m.checked_mul(60)?.checked_add(*s)?,
        [h, m, s] => h
            .checked_mul(3600)?
            .checked_add(m.checked_mul(60)?)?
            .checked_add(*s)?,
        _ => return None,
    };
    days.checked_mul(86_400)?.checked_add(secs)
}

// macOS ps identity query (absolute comm path + creation time); fails closed on any error.
#[cfg(target_os = "macos")]
pub(crate) fn query_process_identity(pid: u32) -> Option<ProcessIdentity> {
    if pid == 0 {
        return None;
    }
    let comm_out = std::process::Command::new("ps")
        .args(["-p", &pid.to_string(), "-o", "comm="])
        .output()
        .ok()?;
    if !comm_out.status.success() {
        return None;
    }
    let exe_str = String::from_utf8_lossy(&comm_out.stdout).trim().to_owned();
    let exe_path = PathBuf::from(&exe_str);
    if exe_str.is_empty() || !exe_path.is_absolute() {
        return None;
    }
    let etime_out = std::process::Command::new("ps")
        .args(["-p", &pid.to_string(), "-o", "etime="])
        .output()
        .ok()?;
    if !etime_out.status.success() {
        return None;
    }
    let elapsed_secs = parse_ps_etime_secs(&String::from_utf8_lossy(&etime_out.stdout))?;
    let now_ms = crate::image_util::current_unix_ms();
    let started_unix_ms = now_ms.checked_sub(elapsed_secs.checked_mul(1_000)?)?;
    (started_unix_ms > 0).then_some(ProcessIdentity {
        exe_path,
        started_unix_ms,
    })
}

// Windows RAII handle guard ensuring OpenProcess handles are always closed.
#[cfg(windows)]
struct WinHandle(windows_sys::Win32::Foundation::HANDLE);

#[cfg(windows)]
impl Drop for WinHandle {
    fn drop(&mut self) {
        if !self.0.is_null() {
            // SAFETY: self.0 is a live Win32 handle obtained from OpenProcess.
            unsafe {
                windows_sys::Win32::Foundation::CloseHandle(self.0);
            }
        }
    }
}

#[cfg(windows)]
fn filetime_to_unix_ms(ft: windows_sys::Win32::Foundation::FILETIME) -> Option<u64> {
    const WINDOWS_EPOCH_DIFF_100NS: u64 = 116_444_736_000_000_000;
    let ticks = (u64::from(ft.dwHighDateTime) << 32) | u64::from(ft.dwLowDateTime);
    let unix_100ns = ticks.checked_sub(WINDOWS_EPOCH_DIFF_100NS)?;
    let ms = unix_100ns / 10_000;
    (ms > 0).then_some(ms)
}

// Windows Win32 process identity query (OpenProcess + QueryFullProcessImageNameW +
// GetProcessTimes). Fails closed on any API failure or non-absolute image path.
#[cfg(windows)]
pub(crate) fn query_process_identity(pid: u32) -> Option<ProcessIdentity> {
    use std::ffi::OsString;
    use std::os::windows::ffi::OsStringExt;
    use windows_sys::Win32::Foundation::{
        ERROR_INSUFFICIENT_BUFFER, FILETIME, GetLastError, STILL_ACTIVE,
    };
    use windows_sys::Win32::System::Threading::{
        GetExitCodeProcess, GetProcessTimes, OpenProcess, PROCESS_NAME_WIN32,
        PROCESS_QUERY_LIMITED_INFORMATION, QueryFullProcessImageNameW,
    };

    if pid == 0 {
        return None;
    }
    // SAFETY: OpenProcess with PROCESS_QUERY_LIMITED_INFORMATION is a read-only query.
    let raw_handle = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid) };
    if raw_handle.is_null() {
        return None;
    }
    let handle = WinHandle(raw_handle);

    let mut exit_code: u32 = 0;
    // SAFETY: handle.0 is a valid open process handle and exit_code is a valid out pointer.
    if unsafe { GetExitCodeProcess(handle.0, &mut exit_code) } == 0
        || exit_code != STILL_ACTIVE as u32
    {
        return None;
    }

    let mut cap: usize = 1024;
    let exe_path = loop {
        let mut buf = vec![0u16; cap];
        let mut len = u32::try_from(buf.len()).ok()?;
        // SAFETY: handle.0 is valid and buf has `len` writable UTF-16 code units.
        let ok = unsafe {
            QueryFullProcessImageNameW(handle.0, PROCESS_NAME_WIN32, buf.as_mut_ptr(), &mut len)
        };
        if ok != 0 {
            let used = len as usize;
            if used == 0 || used > buf.len() {
                return None;
            }
            break PathBuf::from(OsString::from_wide(&buf[..used]));
        }
        // SAFETY: GetLastError has no preconditions.
        let err = unsafe { GetLastError() };
        if err == ERROR_INSUFFICIENT_BUFFER && cap < 32_768 {
            cap *= 2;
            continue;
        }
        return None;
    };
    normalize_windows_abs_path(&exe_path)?;

    let mut creation = FILETIME::default();
    let mut exit = FILETIME::default();
    let mut kernel = FILETIME::default();
    let mut user = FILETIME::default();
    // SAFETY: handle.0 is valid and all four FILETIME pointers are valid out pointers.
    if unsafe { GetProcessTimes(handle.0, &mut creation, &mut exit, &mut kernel, &mut user) } == 0 {
        return None;
    }
    let started_unix_ms = filetime_to_unix_ms(creation)?;

    Some(ProcessIdentity {
        exe_path,
        started_unix_ms,
    })
}

// Fallback for non-Linux/macOS Unix platforms: always fail closed.
#[cfg(all(unix, not(any(target_os = "linux", target_os = "macos"))))]
pub(crate) fn query_process_identity(_pid: u32) -> Option<ProcessIdentity> {
    None
}

// POSIX liveness probe via kill(pid, 0) (plus zombie check on Linux).
#[cfg(unix)]
fn is_pid_alive(pid: u32) -> bool {
    let Ok(raw_pid) = i32::try_from(pid) else {
        return false;
    };
    if raw_pid <= 0 {
        return false;
    }
    // SAFETY: signal 0 checks process existence without sending any signal.
    let rc = unsafe { libc::kill(raw_pid, 0) };
    if rc == 0 {
        #[cfg(target_os = "linux")]
        if let Ok(stat_raw) = std::fs::read_to_string(format!("/proc/{pid}/stat"))
            && let Some((state, _)) = parse_linux_proc_stat(&stat_raw)
            && state == 'Z'
        {
            return false;
        }
        return true;
    }
    std::io::Error::last_os_error().raw_os_error() == Some(libc::EPERM)
}

// Windows liveness probe via Win32 OpenProcess + GetExitCodeProcess.
#[cfg(windows)]
fn is_pid_alive(pid: u32) -> bool {
    use windows_sys::Win32::Foundation::{ERROR_ACCESS_DENIED, GetLastError, STILL_ACTIVE};
    use windows_sys::Win32::System::Threading::{
        GetExitCodeProcess, OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION,
    };

    if pid == 0 {
        return false;
    }
    // SAFETY: OpenProcess with PROCESS_QUERY_LIMITED_INFORMATION is a read-only query.
    let raw_handle = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid) };
    if raw_handle.is_null() {
        // SAFETY: GetLastError has no preconditions.
        return unsafe { GetLastError() } == ERROR_ACCESS_DENIED;
    }
    let handle = WinHandle(raw_handle);
    let mut exit_code: u32 = 0;
    // SAFETY: handle.0 is valid and exit_code is a valid out pointer.
    unsafe { GetExitCodeProcess(handle.0, &mut exit_code) != 0 && exit_code == STILL_ACTIVE as u32 }
}

// Linux /proc scan for allowlisted process names without spawning external commands.
#[cfg(target_os = "linux")]
fn find_pids(target: ManagedProcess) -> Vec<u32> {
    let mut pids = Vec::new();
    let my_pid = std::process::id();
    let Ok(entries) = std::fs::read_dir("/proc") else {
        return pids;
    };
    let stems = target.match_names();
    for entry in entries.flatten() {
        let file_name = entry.file_name();
        let Some(name_str) = file_name.to_str() else {
            continue;
        };
        let Ok(pid) = name_str.parse::<u32>() else {
            continue;
        };
        if pid == my_pid {
            continue;
        }
        let comm_path = entry.path().join("comm");
        let matched = std::fs::read_to_string(comm_path)
            .ok()
            .map(|s| s.trim().to_ascii_lowercase())
            .is_some_and(|comm| stems.iter().any(|stem| comm == *stem));
        if matched {
            pids.push(pid);
        }
    }
    pids.sort_unstable();
    pids
}

// POSIX kill(2) for graceful SIGTERM or forced SIGKILL on verified owned PIDs.
#[cfg(unix)]
fn signal_pids(pids: &[u32], force: bool) -> Result<(), String> {
    let sig = if force { libc::SIGKILL } else { libc::SIGTERM };
    for &pid in pids {
        let Ok(raw_pid) = i32::try_from(pid) else {
            continue;
        };
        if raw_pid <= 0 {
            continue;
        }
        // SAFETY: sending SIGTERM/SIGKILL to a validated positive owned PID has no memory unsafety.
        let rc = unsafe { libc::kill(raw_pid, sig) };
        if rc != 0 {
            let err = std::io::Error::last_os_error();
            if err.raw_os_error() != Some(libc::ESRCH) {
                return Err(format!("failed to signal pid {pid}: {err}"));
            }
        }
    }
    Ok(())
}

// macOS pgrep lookup for allowlisted process names without invoking a shell.
#[cfg(target_os = "macos")]
fn find_pids(target: ManagedProcess) -> Vec<u32> {
    let mut pids = Vec::new();
    for &stem in target.match_names() {
        if let Ok(output) = std::process::Command::new("pgrep")
            .arg("-x")
            .arg(stem)
            .output()
            && output.status.success()
        {
            for line in String::from_utf8_lossy(&output.stdout).lines() {
                if let Ok(pid) = line.trim().parse::<u32>()
                    && pid != std::process::id()
                {
                    pids.push(pid);
                }
            }
        }
    }
    pids.sort_unstable();
    pids.dedup();
    pids
}

// Fallback for non-Linux/macOS Unix platforms.
#[cfg(all(unix, not(any(target_os = "linux", target_os = "macos"))))]
fn find_pids(_target: ManagedProcess) -> Vec<u32> {
    Vec::new()
}

// Windows tasklist lookup for allowlisted process names (observation-only discovery;
// ownership verification uses Win32 OpenProcess + QueryFullProcessImageNameW + GetProcessTimes).
#[cfg(windows)]
fn find_pids(target: ManagedProcess) -> Vec<u32> {
    let mut pids = Vec::new();
    let exe = target.executable();
    if let Ok(output) = std::process::Command::new("tasklist")
        .args(["/FI", &format!("IMAGENAME eq {exe}"), "/FO", "CSV", "/NH"])
        .output()
        && output.status.success()
    {
        for line in String::from_utf8_lossy(&output.stdout).lines() {
            let mut cols = line.split(',');
            let _name = cols.next();
            if let Some(pid_col) = cols.next()
                && let Ok(pid) = pid_col.trim().trim_matches('"').parse::<u32>()
                && pid != std::process::id()
            {
                pids.push(pid);
            }
        }
    }
    pids.sort_unstable();
    pids.dedup();
    pids
}

/// Graceful-then-forced stop sequence used by `ProcessAction::Restart`.
///
/// Treats non-forced graceful signal errors (such as Windows `taskkill` without `/F`
/// refusing a windowless process) as non-fatal while PIDs stay alive, falling through
/// to the grace wait and forced `/F` kill. Already-exited PIDs are skipped cleanly.
async fn restart_stop_sequence<FSignal, FReap, FAlive>(
    owned_pids: &[u32],
    mut signal: FSignal,
    mut reap: FReap,
    mut still_owned_alive: FAlive,
    grace_wait: Duration,
    force_wait: Duration,
) -> Result<(), String>
where
    FSignal: FnMut(&[u32], bool) -> Result<(), String>,
    FReap: FnMut(&[u32]),
    FAlive: FnMut(u32) -> bool,
{
    let live_initial: Vec<u32> = owned_pids
        .iter()
        .copied()
        .filter(|&pid| still_owned_alive(pid))
        .collect();
    if live_initial.is_empty() {
        reap(owned_pids);
        return Ok(());
    }
    // Non-forced signal errors are non-fatal for Restart (on Windows, `taskkill` without
    // `/F` fails for windowless/console processes); fall through to grace wait + forced kill.
    let _ = signal(&live_initial, false);
    tokio::time::sleep(grace_wait).await;
    reap(&live_initial);
    let still_alive: Vec<u32> = live_initial
        .iter()
        .copied()
        .filter(|&pid| still_owned_alive(pid))
        .collect();
    if !still_alive.is_empty() {
        signal(&still_alive, true)?;
        tokio::time::sleep(force_wait).await;
        reap(&still_alive);
        let survivors: Vec<u32> = still_alive
            .iter()
            .copied()
            .filter(|&pid| still_owned_alive(pid))
            .collect();
        if !survivors.is_empty() {
            return Err(format!(
                "refusing to restart: owned process(es) {survivors:?} survived forced termination"
            ));
        }
    }
    Ok(())
}

// Windows taskkill invocation for verified owned PIDs without invoking a shell.
#[cfg(windows)]
fn signal_pids(pids: &[u32], force: bool) -> Result<(), String> {
    for &pid in pids {
        if !is_pid_alive(pid) {
            continue;
        }
        let mut cmd = std::process::Command::new("taskkill");
        cmd.args(["/PID", &pid.to_string()]);
        if force {
            cmd.arg("/F");
        }
        let status = cmd
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .map_err(|err| format!("failed to run taskkill for pid {pid}: {err}"))?;
        if !status.success() {
            if !is_pid_alive(pid) {
                continue;
            }
            return Err(format!("taskkill exited with {status} for pid {pid}"));
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn allowlist_accepts_known_and_rejects_arbitrary_names() {
        assert_eq!(
            ManagedProcess::parse_allowlisted("butterpollo").unwrap(),
            ManagedProcess::Butterpollo
        );
        assert_eq!(
            ManagedProcess::parse_allowlisted("nightjar").unwrap(),
            ManagedProcess::Nightjar
        );
        assert_eq!(
            ManagedProcess::parse_allowlisted("nightjar.exe").unwrap(),
            ManagedProcess::Nightjar
        );
        assert_eq!(
            ManagedProcess::parse_allowlisted("nightjar-desktop").unwrap(),
            ManagedProcess::Nightjar
        );
        assert_eq!(
            ManagedProcess::parse_allowlisted("NIGHTJAR").unwrap(),
            ManagedProcess::Nightjar
        );
        assert!(ManagedProcess::parse_allowlisted("sh").is_err());
        assert!(ManagedProcess::parse_allowlisted("bash -c id").is_err());
        assert!(ManagedProcess::parse_allowlisted("cmd.exe").is_err());
        assert!(ManagedProcess::parse_allowlisted("notepad.exe").is_err());

        let expected_nightjar = if cfg!(windows) {
            "nightjar.exe"
        } else {
            "nightjar"
        };
        assert_eq!(ManagedProcess::Nightjar.executable(), expected_nightjar);
    }

    #[test]
    fn manifest_load_validates_isolation_profile_dir_and_port_range() {
        let dir = tempfile::tempdir().expect("tempdir");
        let path = dir.path().join("manifest.json");
        let mut ports = BTreeMap::new();
        ports.insert("https".to_owned(), 48518);
        ports.insert("http".to_owned(), 48523);
        ports.insert("web".to_owned(), 48524);
        ports.insert("max_ok".to_owned(), 48599);

        let manifest = RunManifest {
            schema_version: Some(1),
            run_id: Some("run-123".to_owned()),
            build_sha: Some("deadbeef".to_owned()),
            created_utc: Some("2026-12-20T00:00:00Z".to_owned()),
            isolated: Some(true),
            host_pid: Some(4242),
            host_exe: Some(PathBuf::from("/tmp/butterpollo")),
            host_pipe: Some(PathBuf::from("/tmp/host.sock")),
            host_started_unix_ms: Some(1_700_000_000_123),
            host_launch_args: vec![
                "--config-dir".to_owned(),
                "/tmp/profile".to_owned(),
                "--mcp-socket".to_owned(),
                "/tmp/host.sock".to_owned(),
            ],
            client_pid: Some(5353),
            client_exe: Some(PathBuf::from("/tmp/nightjar")),
            client_pipe: Some(PathBuf::from("/tmp/client.sock")),
            client_started_unix_ms: Some(1_700_000_000_456),
            client_launch_args: vec![
                "--enable-mcp-bridge".to_owned(),
                "--mcp-socket=/tmp/client.sock".to_owned(),
            ],
            profile_dir: Some(PathBuf::from("/tmp/profile")),
            ports,
        };
        std::fs::write(&path, serde_json::to_string_pretty(&manifest).unwrap()).unwrap();
        let loaded = RunManifest::load(&path).expect("load valid isolated manifest");
        assert_eq!(loaded, manifest);

        // Reject isolated: false
        let bad_iso_path = dir.path().join("bad-iso.json");
        let bad_iso = RunManifest {
            isolated: Some(false),
            ..manifest.clone()
        };
        std::fs::write(&bad_iso_path, serde_json::to_string(&bad_iso).unwrap()).unwrap();
        let err = RunManifest::load(&bad_iso_path).expect_err("isolated=false must fail");
        assert!(err.contains("isolated"), "unexpected error: {err}");

        // Reject omitted isolated / minimal JSON
        let minimal_path = dir.path().join("minimal.json");
        std::fs::write(&minimal_path, r#"{"run_id":"empty-ports"}"#).unwrap();
        assert!(RunManifest::load(&minimal_path).is_err());

        // Reject missing/empty run_id
        let no_run_path = dir.path().join("no-run.json");
        let no_run = RunManifest {
            run_id: Some("   ".to_owned()),
            ..manifest.clone()
        };
        std::fs::write(&no_run_path, serde_json::to_string(&no_run).unwrap()).unwrap();
        let err = RunManifest::load(&no_run_path).expect_err("empty run_id must fail");
        assert!(err.contains("run_id"), "unexpected error: {err}");

        // Reject installed profile_dir (including parent traversal and symlinked paths!)
        let installed_prof_path = dir.path().join("installed-prof.json");
        let installed_prof = RunManifest {
            profile_dir: Some(PathBuf::from(r"C:\ProgramData\Butterpollo\config")),
            ..manifest.clone()
        };
        std::fs::write(
            &installed_prof_path,
            serde_json::to_string(&installed_prof).unwrap(),
        )
        .unwrap();
        let err =
            RunManifest::load(&installed_prof_path).expect_err("installed profile_dir must fail");
        assert!(
            err.contains("installed service config"),
            "unexpected error: {err}"
        );

        let traversal_prof_path = dir.path().join("traversal-prof.json");
        let traversal_prof = RunManifest {
            profile_dir: Some(PathBuf::from(r"C:\ProgramData\Butterpollo\sub\..\config")),
            ..manifest.clone()
        };
        std::fs::write(
            &traversal_prof_path,
            serde_json::to_string(&traversal_prof).unwrap(),
        )
        .unwrap();
        assert!(
            RunManifest::load(&traversal_prof_path).is_err(),
            "parent traversal resolving to installed profile dir must fail"
        );

        #[cfg(unix)]
        {
            let real_installed = dir.path().join("ProgramData/Butterpollo/config");
            std::fs::create_dir_all(&real_installed).unwrap();
            let link_path = dir.path().join("innocent-looking-profile");
            std::os::unix::fs::symlink(&real_installed, &link_path).unwrap();
            let symlink_prof_path = dir.path().join("symlink-prof.json");
            let symlink_prof = RunManifest {
                profile_dir: Some(link_path.join("subdir")),
                ..manifest.clone()
            };
            std::fs::write(
                &symlink_prof_path,
                serde_json::to_string(&symlink_prof).unwrap(),
            )
            .unwrap();
            assert!(
                RunManifest::load(&symlink_prof_path).is_err(),
                "symlink pointing into ProgramData/Butterpollo/config must fail"
            );
        }

        // Reject empty ports
        let empty_ports_path = dir.path().join("empty-ports.json");
        let empty_ports = RunManifest {
            ports: BTreeMap::new(),
            ..manifest.clone()
        };
        std::fs::write(
            &empty_ports_path,
            serde_json::to_string(&empty_ports).unwrap(),
        )
        .unwrap();
        let err = RunManifest::load(&empty_ports_path).expect_err("empty ports must fail");
        assert!(err.contains("ports"), "unexpected error: {err}");

        // Reject installed default ports (47989, 48010) and out-of-range ports (48517, 50000)
        for bad_port in [47989u16, 48010, 48517, 50000] {
            let mut bad_ports = BTreeMap::new();
            bad_ports.insert("http".to_owned(), bad_port);
            let bad_port_manifest = RunManifest {
                ports: bad_ports,
                ..manifest.clone()
            };
            let bad_port_path = dir.path().join(format!("bad-port-{bad_port}.json"));
            std::fs::write(
                &bad_port_path,
                serde_json::to_string(&bad_port_manifest).unwrap(),
            )
            .unwrap();
            assert!(
                RunManifest::load(&bad_port_path).is_err(),
                "port {bad_port} must be rejected by RunManifest::load"
            );
        }
    }

    #[test]
    fn identity_verification_refuses_filename_only_different_dirs_and_unverifiable() {
        // Windows semantics: same filename in a different directory MUST BE REFUSED.
        let win_installed = ProcessIdentity {
            exe_path: PathBuf::from(r"C:\Program Files\Rubylight\butterpollo.exe"),
            started_unix_ms: 1_700_000_000_000,
        };
        let win_isolated_exe = Path::new(r"C:\Temp\e2e\butterpollo.exe");
        assert!(
            !verify_identity_with_mode(
                Some(&win_installed),
                win_isolated_exe,
                Some(1_700_000_000_000),
                true,
            ),
            "filename-only match across different Windows directories must be refused"
        );

        // Windows semantics: filename-only actual path (like old tasklist output) MUST BE REFUSED.
        let win_filename_only = ProcessIdentity {
            exe_path: PathBuf::from("butterpollo.exe"),
            started_unix_ms: 1_700_000_000_000,
        };
        assert!(
            !verify_identity_with_mode(
                Some(&win_filename_only),
                win_isolated_exe,
                Some(1_700_000_000_000),
                true,
            ),
            "relative/filename-only Windows path must be refused"
        );

        // Windows semantics: matching full path (including \\?\ verbatim prefix) + matching start time PASSES.
        let win_verbatim = ProcessIdentity {
            exe_path: PathBuf::from(r"\\?\C:\Temp\e2e\Butterpollo.exe"),
            started_unix_ms: 1_700_000_000_500,
        };
        assert!(verify_identity_with_mode(
            Some(&win_verbatim),
            win_isolated_exe,
            Some(1_700_000_000_000),
            true,
        ));

        // Windows semantics: missing (None) or zero expected creation timestamp MUST BE REFUSED even with matching exe!
        assert!(
            !verify_identity_with_mode(Some(&win_verbatim), win_isolated_exe, None, true),
            "missing expected started_unix_ms must fail closed"
        );
        assert!(
            !verify_identity_with_mode(Some(&win_verbatim), win_isolated_exe, Some(0), true),
            "zero expected started_unix_ms must fail closed"
        );

        // Windows semantics: mismatched process creation timestamp MUST BE REFUSED (PID reuse guard).
        assert!(
            !verify_identity_with_mode(
                Some(&win_verbatim),
                win_isolated_exe,
                Some(1_700_000_050_000),
                true,
            ),
            "mismatched creation time must be refused"
        );

        // Unix semantics: same basename in different directory MUST BE REFUSED.
        let unix_installed = ProcessIdentity {
            exe_path: PathBuf::from("/usr/local/bin/nightjar"),
            started_unix_ms: 1_700_000_000_000,
        };
        assert!(
            !verify_identity_with_mode(
                Some(&unix_installed),
                Path::new("/tmp/isolated/nightjar"),
                Some(1_700_000_000_000),
                false,
            ),
            "filename-only match across different Unix directories must be refused"
        );

        // Unix semantics: matching exe path with missing (None) or zero start time MUST BE REFUSED.
        let unix_isolated = ProcessIdentity {
            exe_path: PathBuf::from("/tmp/isolated/nightjar"),
            started_unix_ms: 1_700_000_000_000,
        };
        assert!(
            !verify_identity_with_mode(
                Some(&unix_isolated),
                Path::new("/tmp/isolated/nightjar"),
                None,
                false,
            ),
            "missing expected started_unix_ms must fail closed on Unix"
        );
        assert!(
            !verify_identity_with_mode(
                Some(&unix_isolated),
                Path::new("/tmp/isolated/nightjar"),
                Some(0),
                false,
            ),
            "zero expected started_unix_ms must fail closed on Unix"
        );

        // Unverifiable identity (None or zero actual start time) MUST BE REFUSED.
        assert!(!verify_identity_with_mode(
            None,
            Path::new("/tmp/isolated/nightjar"),
            Some(1_700_000_000_000),
            false,
        ));
        assert!(!verify_identity_with_mode(
            None,
            win_isolated_exe,
            Some(1_700_000_000_000),
            true,
        ));
        let zero_start = ProcessIdentity {
            exe_path: PathBuf::from("/tmp/isolated/nightjar"),
            started_unix_ms: 0,
        };
        assert!(!verify_identity_with_mode(
            Some(&zero_start),
            Path::new("/tmp/isolated/nightjar"),
            Some(1_700_000_000_000),
            false,
        ));
    }

    #[tokio::test]
    async fn bare_manifest_and_missing_isolation_args_refuse_launch_and_restart() {
        let dir = tempfile::tempdir().expect("tempdir");
        let profile = dir.path().join("config");
        let sock = dir.path().join("client.sock");
        let fake_exe = dir.path().join("nightjar");

        // 1. No manifest -> launch & restart refused without spawning.
        let no_manifest = ProcessManager::new(None);
        let err_launch = no_manifest
            .execute(ManagedProcess::Nightjar, ProcessAction::Launch)
            .await
            .expect_err("no-manifest launch must fail");
        assert!(err_launch.contains("launch_args"));
        let err_restart = no_manifest
            .execute(ManagedProcess::Nightjar, ProcessAction::Restart)
            .await
            .expect_err("no-manifest restart must fail");
        assert!(err_restart.contains("launch_args"));

        // 2. Bare manifest entry (empty launch_args) -> launch & restart refused without spawning.
        let bare = ProcessManager::new(Some(RunManifest {
            isolated: Some(true),
            profile_dir: Some(profile.clone()),
            client_exe: Some(fake_exe.clone()),
            client_pipe: Some(sock.clone()),
            ..RunManifest::default()
        }));
        let err_bare_launch = bare
            .execute(ManagedProcess::Nightjar, ProcessAction::Launch)
            .await
            .expect_err("bare launch must fail");
        assert!(err_bare_launch.contains("client_launch_args"));
        assert!(err_bare_launch.contains("tools/mcp_e2e.py"));
        let err_bare_restart = bare
            .execute(ManagedProcess::Nightjar, ProcessAction::Restart)
            .await
            .expect_err("bare restart must fail");
        assert!(err_bare_restart.contains("client_launch_args"));

        // 3. Butterpollo: missing --mcp-socket / mismatched --config-dir / --profile-dir -> refused.
        let missing_pipe_arg = ProcessManager::new(Some(RunManifest {
            isolated: Some(true),
            profile_dir: Some(profile.clone()),
            host_exe: Some(dir.path().join("butterpollo")),
            host_pipe: Some(dir.path().join("host.sock")),
            host_launch_args: vec![
                "--config-dir".to_owned(),
                profile.to_string_lossy().into_owned(),
            ],
            ..RunManifest::default()
        }));
        assert!(
            missing_pipe_arg
                .validate_isolated_launch(ManagedProcess::Butterpollo)
                .is_err()
        );

        let wrong_profile = ProcessManager::new(Some(RunManifest {
            isolated: Some(true),
            profile_dir: Some(profile.clone()),
            host_exe: Some(dir.path().join("butterpollo")),
            host_pipe: Some(dir.path().join("host.sock")),
            host_launch_args: vec![
                "--config-dir".to_owned(),
                r"C:\ProgramData\Butterpollo\config".to_owned(),
                "--mcp-pipe".to_owned(),
                dir.path().join("host.sock").to_string_lossy().into_owned(),
            ],
            ..RunManifest::default()
        }));
        assert!(
            wrong_profile
                .validate_isolated_launch(ManagedProcess::Butterpollo)
                .is_err()
        );

        // 4. Nightjar: --config-dir / --profile-dir MUST BE REJECTED (uses NIGHTJAR_CONFIG_DIR env var).
        let nightjar_with_config_dir = ProcessManager::new(Some(RunManifest {
            isolated: Some(true),
            profile_dir: Some(profile.clone()),
            client_exe: Some(fake_exe.clone()),
            client_pipe: Some(sock.clone()),
            client_launch_args: vec![
                "--config-dir".to_owned(),
                profile.to_string_lossy().into_owned(),
                "--enable-mcp-bridge".to_owned(),
                "--mcp-socket".to_owned(),
                sock.to_string_lossy().into_owned(),
            ],
            ..RunManifest::default()
        }));
        let err_nj_cfg = nightjar_with_config_dir
            .validate_isolated_launch(ManagedProcess::Nightjar)
            .expect_err("Nightjar must reject --config-dir");
        assert!(
            err_nj_cfg.contains("NIGHTJAR_CONFIG_DIR"),
            "error should explain NIGHTJAR_CONFIG_DIR: {err_nj_cfg}"
        );

        // Duplicate --mcp-socket on Nightjar MUST BE REJECTED (prevents first-vs-last flag smuggling).
        let nightjar_dup_socket = ProcessManager::new(Some(RunManifest {
            isolated: Some(true),
            profile_dir: Some(profile.clone()),
            client_exe: Some(fake_exe.clone()),
            client_pipe: Some(sock.clone()),
            client_launch_args: vec![
                "--enable-mcp-bridge".to_owned(),
                "--mcp-socket".to_owned(),
                sock.to_string_lossy().into_owned(),
                "--mcp-socket".to_owned(),
                "/tmp/smuggled-other.sock".to_owned(),
            ],
            ..RunManifest::default()
        }));
        let err_dup_nj = nightjar_dup_socket
            .validate_isolated_launch(ManagedProcess::Nightjar)
            .expect_err("duplicate --mcp-socket must fail");
        assert!(
            err_dup_nj.contains("duplicate"),
            "error should explain duplicate flag: {err_dup_nj}"
        );

        // Passing --mcp-pipe to Nightjar alongside --mcp-socket MUST BE REJECTED too.
        let nightjar_with_mcp_pipe = ProcessManager::new(Some(RunManifest {
            isolated: Some(true),
            profile_dir: Some(profile.clone()),
            client_exe: Some(fake_exe.clone()),
            client_pipe: Some(sock.clone()),
            client_launch_args: vec![
                "--enable-mcp-bridge".to_owned(),
                "--mcp-socket".to_owned(),
                sock.to_string_lossy().into_owned(),
                "--mcp-pipe".to_owned(),
                "/tmp/smuggled-pipe.sock".to_owned(),
            ],
            ..RunManifest::default()
        }));
        let err_pipe_nj = nightjar_with_mcp_pipe
            .validate_isolated_launch(ManagedProcess::Nightjar)
            .expect_err("Nightjar must reject --mcp-pipe");
        assert!(
            err_pipe_nj.contains("--mcp-pipe"),
            "error should explain --mcp-pipe rejection: {err_pipe_nj}"
        );

        // Duplicate --mcp-pipe/--mcp-socket, duplicate --port, missing --port, or wrong --port on Butterpollo MUST BE REJECTED.
        let mut isolated_ports = BTreeMap::new();
        isolated_ports.insert("https".to_owned(), 48_518);
        isolated_ports.insert("http".to_owned(), 48_523);
        isolated_ports.insert("web".to_owned(), 48_524);
        isolated_ports.insert("guest".to_owned(), 48_525);
        isolated_ports.insert("video".to_owned(), 48_532);
        isolated_ports.insert("control".to_owned(), 48_533);
        isolated_ports.insert("audio".to_owned(), 48_534);
        isolated_ports.insert("mic".to_owned(), 48_536);
        isolated_ports.insert("rtsp".to_owned(), 48_544);

        let host_missing_port = ProcessManager::new(Some(RunManifest {
            isolated: Some(true),
            profile_dir: Some(profile.clone()),
            host_exe: Some(dir.path().join("butterpollo")),
            host_pipe: Some(dir.path().join("host.sock")),
            ports: isolated_ports.clone(),
            host_launch_args: vec![
                "--config-dir".to_owned(),
                profile.to_string_lossy().into_owned(),
                "--mcp-socket".to_owned(),
                dir.path().join("host.sock").to_string_lossy().into_owned(),
            ],
            ..RunManifest::default()
        }));
        let err_missing_port = host_missing_port
            .validate_isolated_launch(ManagedProcess::Butterpollo)
            .expect_err("Butterpollo launch without --port must fail");
        assert!(err_missing_port.contains("--port"));

        let host_dup_port = ProcessManager::new(Some(RunManifest {
            isolated: Some(true),
            profile_dir: Some(profile.clone()),
            host_exe: Some(dir.path().join("butterpollo")),
            host_pipe: Some(dir.path().join("host.sock")),
            ports: isolated_ports.clone(),
            host_launch_args: vec![
                "--config-dir".to_owned(),
                profile.to_string_lossy().into_owned(),
                "--port".to_owned(),
                "48523".to_owned(),
                "--port=47989".to_owned(),
                "--mcp-socket".to_owned(),
                dir.path().join("host.sock").to_string_lossy().into_owned(),
            ],
            ..RunManifest::default()
        }));
        let err_dup_port = host_dup_port
            .validate_isolated_launch(ManagedProcess::Butterpollo)
            .expect_err("duplicate --port must fail");
        assert!(err_dup_port.contains("duplicate"));

        let host_wrong_port = ProcessManager::new(Some(RunManifest {
            isolated: Some(true),
            profile_dir: Some(profile.clone()),
            host_exe: Some(dir.path().join("butterpollo")),
            host_pipe: Some(dir.path().join("host.sock")),
            ports: isolated_ports.clone(),
            host_launch_args: vec![
                "--config-dir".to_owned(),
                profile.to_string_lossy().into_owned(),
                "--port".to_owned(),
                "48530".to_owned(),
                "--mcp-socket".to_owned(),
                dir.path().join("host.sock").to_string_lossy().into_owned(),
            ],
            ..RunManifest::default()
        }));
        let err_wrong_port = host_wrong_port
            .validate_isolated_launch(ManagedProcess::Butterpollo)
            .expect_err("mismatched --port must fail");
        assert!(err_wrong_port.contains("48523"));

        let host_prod_port = ProcessManager::new(Some(RunManifest {
            isolated: Some(true),
            profile_dir: Some(profile.clone()),
            host_exe: Some(dir.path().join("butterpollo")),
            host_pipe: Some(dir.path().join("host.sock")),
            ports: isolated_ports.clone(),
            host_launch_args: vec![
                "--config-dir".to_owned(),
                profile.to_string_lossy().into_owned(),
                "--port".to_owned(),
                "47989".to_owned(),
                "--mcp-socket".to_owned(),
                dir.path().join("host.sock").to_string_lossy().into_owned(),
            ],
            ..RunManifest::default()
        }));
        assert!(
            host_prod_port
                .validate_isolated_launch(ManagedProcess::Butterpollo)
                .is_err()
        );

        // Inconsistent manifest port offsets (e.g. old wrong rtsp=48525 instead of 48544) MUST fail.
        let mut inconsistent_ports = isolated_ports.clone();
        inconsistent_ports.insert("rtsp".to_owned(), 48_525);
        let host_bad_offsets = ProcessManager::new(Some(RunManifest {
            isolated: Some(true),
            run_id: Some("bad-offsets".to_owned()),
            profile_dir: Some(profile.clone()),
            host_exe: Some(dir.path().join("butterpollo")),
            host_pipe: Some(dir.path().join("host.sock")),
            ports: inconsistent_ports,
            host_launch_args: vec![
                "--config-dir".to_owned(),
                profile.to_string_lossy().into_owned(),
                "--port=48523".to_owned(),
                "--mcp-socket".to_owned(),
                dir.path().join("host.sock").to_string_lossy().into_owned(),
            ],
            ..RunManifest::default()
        }));
        let err_offsets = host_bad_offsets
            .validate_isolated_launch(ManagedProcess::Butterpollo)
            .expect_err("inconsistent manifest port offsets must fail");
        assert!(
            err_offsets.contains("48544"),
            "unexpected error: {err_offsets}"
        );

        let host_dup_pipe = ProcessManager::new(Some(RunManifest {
            isolated: Some(true),
            profile_dir: Some(profile.clone()),
            host_exe: Some(dir.path().join("butterpollo")),
            host_pipe: Some(dir.path().join("host.sock")),
            ports: isolated_ports.clone(),
            host_launch_args: vec![
                "--config-dir".to_owned(),
                profile.to_string_lossy().into_owned(),
                "--port".to_owned(),
                "48523".to_owned(),
                "--mcp-socket".to_owned(),
                dir.path().join("host.sock").to_string_lossy().into_owned(),
                "--mcp-pipe=/tmp/other.sock".to_owned(),
            ],
            ..RunManifest::default()
        }));
        let err_dup_host = host_dup_pipe
            .validate_isolated_launch(ManagedProcess::Butterpollo)
            .expect_err("duplicate host MCP endpoint flag must fail");
        assert!(
            err_dup_host.contains("duplicate"),
            "error should explain duplicate flag: {err_dup_host}"
        );

        let nightjar_with_profile_dir = ProcessManager::new(Some(RunManifest {
            isolated: Some(true),
            profile_dir: Some(profile.clone()),
            client_exe: Some(fake_exe.clone()),
            client_pipe: Some(sock.clone()),
            client_launch_args: vec![
                format!("--profile-dir={}", profile.display()),
                "--enable-mcp-bridge".to_owned(),
                format!("--mcp-socket={}", sock.display()),
            ],
            ..RunManifest::default()
        }));
        assert!(
            nightjar_with_profile_dir
                .validate_isolated_launch(ManagedProcess::Nightjar)
                .is_err()
        );

        // Nightjar missing --enable-mcp-bridge -> refused.
        let nightjar_no_enable = ProcessManager::new(Some(RunManifest {
            isolated: Some(true),
            profile_dir: Some(profile.clone()),
            client_exe: Some(fake_exe.clone()),
            client_pipe: Some(sock.clone()),
            client_launch_args: vec![format!("--mcp-socket={}", sock.display())],
            ..RunManifest::default()
        }));
        let err_nj_enable = nightjar_no_enable
            .validate_isolated_launch(ManagedProcess::Nightjar)
            .expect_err("Nightjar must require --enable-mcp-bridge");
        assert!(err_nj_enable.contains("--enable-mcp-bridge"));

        // Nightjar using --mcp-pipe instead of --mcp-socket -> refused.
        let nightjar_pipe_flag = ProcessManager::new(Some(RunManifest {
            isolated: Some(true),
            profile_dir: Some(profile.clone()),
            client_exe: Some(fake_exe.clone()),
            client_pipe: Some(sock.clone()),
            client_launch_args: vec![
                "--enable-mcp-bridge".to_owned(),
                format!("--mcp-pipe={}", sock.display()),
            ],
            ..RunManifest::default()
        }));
        assert!(
            nightjar_pipe_flag
                .validate_isolated_launch(ManagedProcess::Nightjar)
                .is_err()
        );

        // 5. Validated isolated launch_args for Butterpollo (including --port) and Nightjar -> accepted.
        let valid_host = ProcessManager::new(Some(RunManifest {
            isolated: Some(true),
            profile_dir: Some(profile.clone()),
            host_exe: Some(dir.path().join("butterpollo")),
            host_pipe: Some(dir.path().join("host.sock")),
            ports: isolated_ports,
            host_launch_args: vec![
                "--config-dir".to_owned(),
                profile.to_string_lossy().into_owned(),
                "--port".to_owned(),
                "48523".to_owned(),
                "--mcp-socket".to_owned(),
                dir.path().join("host.sock").to_string_lossy().into_owned(),
                "--enable-mcp-bridge".to_owned(),
            ],
            ..RunManifest::default()
        }));
        let (exe, args, pdir) = valid_host
            .validate_isolated_launch(ManagedProcess::Butterpollo)
            .expect("valid isolated host launch args");
        assert_eq!(exe, dir.path().join("butterpollo"));
        assert_eq!(pdir, profile);
        assert_eq!(args.len(), 7);

        let valid_nightjar = ProcessManager::new(Some(RunManifest {
            isolated: Some(true),
            profile_dir: Some(profile.clone()),
            client_exe: Some(fake_exe.clone()),
            client_pipe: Some(sock.clone()),
            client_launch_args: vec![
                "--enable-mcp-bridge".to_owned(),
                "--mcp-allow-control".to_owned(),
                format!("--mcp-socket={}", sock.display()),
            ],
            ..RunManifest::default()
        }));
        assert!(
            valid_nightjar
                .validate_isolated_launch(ManagedProcess::Nightjar)
                .is_ok()
        );
    }

    // Unix sleep child test proving manifest PID with matching exe but missing started_unix_ms is refused.
    #[cfg(unix)]
    #[tokio::test]
    async fn manifest_pid_without_started_unix_ms_is_rejected_for_stop_and_restart() {
        let mut child = std::process::Command::new("sleep")
            .arg("30")
            .spawn()
            .expect("spawn sleep");
        let pid = child.id();
        wait_for_exec(pid);
        let identity = query_process_identity(pid).expect("sleep process identity");
        let dir = tempfile::tempdir().expect("tempdir");
        let profile = dir.path().join("profile");
        let sock = dir.path().join("client.sock");

        let manifest_missing_ts = RunManifest {
            isolated: Some(true),
            run_id: Some("missing-ts-run".to_owned()),
            profile_dir: Some(profile),
            client_pid: Some(pid),
            client_exe: Some(identity.exe_path.clone()),
            client_pipe: Some(sock.clone()),
            client_started_unix_ms: None,
            client_launch_args: vec![
                "--enable-mcp-bridge".to_owned(),
                "--mcp-socket".to_owned(),
                sock.to_string_lossy().into_owned(),
            ],
            ..RunManifest::default()
        };
        let mgr = ProcessManager::new(Some(manifest_missing_ts));
        assert!(
            !mgr.is_verified_owned(ManagedProcess::Nightjar, pid),
            "manifest PID without client_started_unix_ms must not verify as owned"
        );

        let err_stop = mgr
            .execute(ManagedProcess::Nightjar, ProcessAction::Stop)
            .await
            .expect_err("stop must reject manifest PID without started_unix_ms");
        assert!(
            err_stop.contains("client_started_unix_ms"),
            "stop error must explain missing client_started_unix_ms: {err_stop}"
        );

        let err_restart = mgr
            .execute(ManagedProcess::Nightjar, ProcessAction::Restart)
            .await
            .expect_err("restart must reject manifest PID without started_unix_ms");
        assert!(
            err_restart.contains("client_started_unix_ms"),
            "restart error must explain missing client_started_unix_ms: {err_restart}"
        );

        let err_kill = mgr
            .execute(ManagedProcess::Nightjar, ProcessAction::ForceKill)
            .await
            .expect_err("force_kill must reject manifest PID without started_unix_ms");
        assert!(
            err_kill.contains("client_started_unix_ms"),
            "force_kill error must explain missing client_started_unix_ms: {err_kill}"
        );

        // Child process must still be alive after all rejected destructive actions.
        assert!(is_pid_alive(pid));
        let _ = child.kill();
        let _ = child.wait();
    }

    // Unix sleep child test verifying owned stop succeeds and mismatched exe or start time refuses.
    #[cfg(unix)]
    #[tokio::test]
    async fn owned_child_can_be_stopped_but_mismatched_exe_or_start_time_is_refused() {
        let mut child = std::process::Command::new("sleep")
            .arg("30")
            .spawn()
            .expect("spawn sleep");
        let pid = child.id();
        wait_for_exec(pid);
        let identity = query_process_identity(pid).expect("sleep process identity");
        let sleep_name = identity.exe_path.file_name().expect("sleep basename");

        // Same filename in a different directory must NOT verify as owned.
        let same_name_wrong_dir = RunManifest {
            client_pid: Some(pid),
            client_exe: Some(PathBuf::from("/nonexistent/dir").join(sleep_name)),
            client_started_unix_ms: Some(identity.started_unix_ms),
            ..RunManifest::default()
        };
        let mgr_wrong_dir = ProcessManager::new(Some(same_name_wrong_dir));
        assert!(!mgr_wrong_dir.is_verified_owned(ManagedProcess::Nightjar, pid));

        // Matching exe path with wrong creation timestamp must NOT verify as owned.
        let wrong_start = RunManifest {
            client_pid: Some(pid),
            client_exe: Some(identity.exe_path.clone()),
            client_started_unix_ms: Some(identity.started_unix_ms.saturating_sub(60_000)),
            ..RunManifest::default()
        };
        let mgr_wrong_start = ProcessManager::new(Some(wrong_start));
        assert!(!mgr_wrong_start.is_verified_owned(ManagedProcess::Nightjar, pid));
        let err_mismatch = mgr_wrong_start
            .execute(ManagedProcess::Nightjar, ProcessAction::Stop)
            .await
            .expect_err("mismatched start timestamp must refuse stop");
        assert!(
            err_mismatch.contains("PID reuse") || err_mismatch.contains("creation time"),
            "expected clear timestamp mismatch error: {err_mismatch}"
        );

        // Unverifiable PID (e.g. non-existent high PID) must fail closed.
        let missing_pid = u32::MAX - 1;
        let mgr_missing = ProcessManager::new(Some(RunManifest {
            client_pid: Some(missing_pid),
            client_exe: Some(identity.exe_path.clone()),
            client_started_unix_ms: Some(identity.started_unix_ms),
            ..RunManifest::default()
        }));
        assert!(!mgr_missing.is_verified_owned(ManagedProcess::Nightjar, missing_pid));

        // Matching full exe path AND creation time DOES verify as owned and stops cleanly.
        let right_manifest = RunManifest {
            client_pid: Some(pid),
            client_exe: Some(identity.exe_path),
            client_started_unix_ms: Some(identity.started_unix_ms),
            ..RunManifest::default()
        };
        let mgr = ProcessManager::new(Some(right_manifest));
        assert!(mgr.is_verified_owned(ManagedProcess::Nightjar, pid));

        let status = mgr
            .execute(ManagedProcess::Nightjar, ProcessAction::Status)
            .await
            .expect("status");
        assert!(status.running);
        assert!(status.owned);
        assert!(status.owned_pids.contains(&pid));

        let stopped = mgr
            .execute(ManagedProcess::Nightjar, ProcessAction::Stop)
            .await
            .expect("stop owned");
        assert!(stopped.detail.contains("owned pids"));
        let _ = child.wait();
    }

    // Unix live launch/restart/stop test proving Nightjar isolated CLI flags + NIGHTJAR_CONFIG_DIR + run_id env injection work end to end.
    #[cfg(unix)]
    #[tokio::test]
    async fn validated_isolated_launch_args_spawn_restart_and_stop_cleanly() {
        let Some(python_path) = ["/usr/bin/python3", "/bin/python3"]
            .into_iter()
            .map(PathBuf::from)
            .find(|p| p.is_file())
        else {
            return;
        };
        let python_canon = std::fs::canonicalize(&python_path).unwrap_or(python_path);
        let dir = tempfile::tempdir().expect("tempdir");
        let profile = dir.path().join("profile");
        let sock = dir.path().join("nightjar.sock");
        let env_dump = dir.path().join("child-env.json");
        let script = format!(
            "import json, os, pathlib, time; \
             pathlib.Path({:?}).write_text(json.dumps({{ \
                 'NIGHTJAR_CONFIG_DIR': os.environ.get('NIGHTJAR_CONFIG_DIR'), \
                 'RUBYLIGHT_RUN_ID': os.environ.get('RUBYLIGHT_RUN_ID'), \
                 'NIGHTJAR_MCP_RUN_ID': os.environ.get('NIGHTJAR_MCP_RUN_ID'), \
             }})); \
             time.sleep(30)",
            env_dump.to_string_lossy()
        );

        let mgr = ProcessManager::new(Some(RunManifest {
            isolated: Some(true),
            run_id: Some("iso-env-run-7".to_owned()),
            profile_dir: Some(profile.clone()),
            client_exe: Some(python_canon),
            client_pipe: Some(sock.clone()),
            client_launch_args: vec![
                "-c".to_owned(),
                script,
                "--enable-mcp-bridge".to_owned(),
                "--mcp-socket".to_owned(),
                sock.to_string_lossy().into_owned(),
            ],
            ..RunManifest::default()
        }));

        let launched = mgr
            .execute(ManagedProcess::Nightjar, ProcessAction::Launch)
            .await
            .expect("launch Nightjar with validated isolated args");
        assert!(launched.running);
        assert!(launched.owned);
        assert_eq!(launched.owned_pids.len(), 1);
        let pid1 = launched.owned_pids[0];
        assert!(mgr.is_verified_owned(ManagedProcess::Nightjar, pid1));

        // Verify NIGHTJAR_CONFIG_DIR and run_id env vars were injected into the spawned child.
        let mut recorded_env = None;
        for _ in 0..40 {
            if let Ok(raw) = std::fs::read_to_string(&env_dump)
                && let Ok(parsed) = serde_json::from_str::<serde_json::Value>(&raw)
            {
                recorded_env = Some(parsed);
                break;
            }
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
        let env_json = recorded_env.expect("child should write injected environment");
        assert_eq!(
            env_json["NIGHTJAR_CONFIG_DIR"].as_str(),
            Some(profile.to_string_lossy().as_ref())
        );
        assert_eq!(env_json["RUBYLIGHT_RUN_ID"].as_str(), Some("iso-env-run-7"));
        assert_eq!(
            env_json["NIGHTJAR_MCP_RUN_ID"].as_str(),
            Some("iso-env-run-7")
        );

        let restarted = mgr
            .execute(ManagedProcess::Nightjar, ProcessAction::Restart)
            .await
            .expect("restart Nightjar with validated isolated args");
        assert!(restarted.running);
        assert!(restarted.owned);
        assert_eq!(restarted.owned_pids.len(), 1);
        let pid2 = restarted.owned_pids[0];
        assert_ne!(pid1, pid2);
        assert!(mgr.is_verified_owned(ManagedProcess::Nightjar, pid2));

        let stopped = mgr
            .execute(ManagedProcess::Nightjar, ProcessAction::ForceKill)
            .await
            .expect("force kill owned child");
        assert!(!stopped.owned);
    }

    #[tokio::test]
    async fn restart_stop_sequence_falls_through_to_force_when_graceful_fails_and_skips_exited() {
        let mut calls: Vec<(Vec<u32>, bool)> = Vec::new();
        let alive = std::cell::RefCell::new(std::collections::BTreeSet::from([101u32]));
        // PID 102 is already exited; PID 101 fails graceful taskkill and dies only on /F.
        restart_stop_sequence(
            &[101, 102],
            |pids, force| {
                calls.push((pids.to_vec(), force));
                if !force {
                    Err("taskkill exited with status 1 (windowless process)".to_owned())
                } else {
                    let mut set = alive.borrow_mut();
                    for p in pids {
                        set.remove(p);
                    }
                    Ok(())
                }
            },
            |_pids| {},
            |pid| alive.borrow().contains(&pid),
            Duration::from_millis(1),
            Duration::from_millis(1),
        )
        .await
        .expect("graceful failure must fall through to forced kill");

        assert_eq!(calls, vec![(vec![101], false), (vec![101], true)]);
        assert!(alive.borrow().is_empty());

        // When all PIDs have already exited, neither graceful nor forced signal runs.
        let mut no_calls = 0usize;
        restart_stop_sequence(
            &[201, 202],
            |_pids, _force| {
                no_calls += 1;
                Ok(())
            },
            |_pids| {},
            |_pid| false,
            Duration::from_millis(1),
            Duration::from_millis(1),
        )
        .await
        .expect("already-exited PIDs must succeed cleanly");
        assert_eq!(no_calls, 0);

        // Forced signal failure still propagates an error.
        let err = restart_stop_sequence(
            &[301],
            |_pids, force| {
                if force {
                    Err("access denied".to_owned())
                } else {
                    Err("windowless".to_owned())
                }
            },
            |_pids| {},
            |_pid| true,
            Duration::from_millis(1),
            Duration::from_millis(1),
        )
        .await
        .unwrap_err();
        assert!(err.contains("access denied"));
    }

    #[tokio::test]
    async fn restart_stop_sequence_errors_when_target_survives_forced_termination() {
        // When a process survives even after forced kill + bounded wait, restart MUST fail
        // so the caller never unregisters a live process or launches a duplicate on top of it.
        let alive = std::cell::RefCell::new(std::collections::BTreeSet::from([401u32, 402u32]));
        let mut calls: Vec<(Vec<u32>, bool)> = Vec::new();
        let err = restart_stop_sequence(
            &[401, 402],
            |pids, force| {
                calls.push((pids.to_vec(), force));
                if force {
                    // Simulate PID 401 exiting on forced kill while PID 402 survives.
                    alive.borrow_mut().remove(&401);
                }
                Ok(())
            },
            |_pids| {},
            |pid| alive.borrow().contains(&pid),
            Duration::from_millis(1),
            Duration::from_millis(1),
        )
        .await
        .expect_err("surviving PID after forced termination must fail restart");

        assert_eq!(calls, vec![(vec![401, 402], false), (vec![401, 402], true)]);
        assert!(
            err.contains("402") && !err.contains("401"),
            "error must report exact surviving PID: {err}"
        );
    }

    // Unix regression test proving `restart_owned` keeps a surviving process registered
    // and never spawns a replacement on top of it.
    #[cfg(unix)]
    #[tokio::test]
    async fn restart_refuses_to_unregister_survivor_or_launch_replacement() {
        let Some(python_path) = ["/usr/bin/python3", "/bin/python3"]
            .into_iter()
            .map(PathBuf::from)
            .find(|p| p.is_file())
        else {
            return;
        };
        let python_canon = std::fs::canonicalize(&python_path).unwrap_or(python_path);
        let dir = tempfile::tempdir().expect("tempdir");
        let profile = dir.path().join("profile");
        let sock = dir.path().join("nightjar.sock");
        let launches = dir.path().join("launches.log");
        let script = format!(
            "import os, pathlib, time; \
             p = pathlib.Path({:?}); \
             p.write_text((p.read_text() if p.exists() else '') + f'{{os.getpid()}}\\n'); \
             time.sleep(30)",
            launches.to_string_lossy()
        );

        let mgr = ProcessManager::new(Some(RunManifest {
            isolated: Some(true),
            run_id: Some("survivor-run-1".to_owned()),
            profile_dir: Some(profile),
            client_exe: Some(python_canon),
            client_pipe: Some(sock.clone()),
            client_launch_args: vec![
                "-c".to_owned(),
                script,
                "--enable-mcp-bridge".to_owned(),
                "--mcp-socket".to_owned(),
                sock.to_string_lossy().into_owned(),
            ],
            ..RunManifest::default()
        }));

        let launched = mgr
            .execute(ManagedProcess::Nightjar, ProcessAction::Launch)
            .await
            .expect("launch initial owned process");
        assert_eq!(launched.owned_pids.len(), 1);
        let pid1 = launched.owned_pids[0];
        assert!(mgr.is_verified_owned(ManagedProcess::Nightjar, pid1));

        // Simulate forced termination returning Ok while the process stays alive past force_wait.
        let err = mgr
            .restart_owned(ManagedProcess::Nightjar, |_pids, _force| Ok(()))
            .await
            .expect_err("restart must fail when owned process survives forced termination");
        assert!(
            err.contains(&pid1.to_string()),
            "restart error must name surviving pid {pid1}: {err}"
        );

        // Survivor must remain registered as owned, and NO replacement process may be spawned.
        assert!(is_pid_alive(pid1));
        assert!(mgr.is_verified_owned(ManagedProcess::Nightjar, pid1));
        let status = mgr
            .execute(ManagedProcess::Nightjar, ProcessAction::Status)
            .await
            .expect("status after failed restart");
        assert_eq!(status.owned_pids, vec![pid1]);

        // Wait briefly to confirm only the single original launch ever happened.
        tokio::time::sleep(Duration::from_millis(50)).await;
        if let Ok(contents) = std::fs::read_to_string(&launches) {
            assert_eq!(
                contents.lines().count(),
                1,
                "no replacement process should have been launched: {contents:?}"
            );
        }

        // Clean up the live child cleanly.
        let stopped = mgr
            .execute(ManagedProcess::Nightjar, ProcessAction::ForceKill)
            .await
            .expect("cleanup force kill");
        assert!(!stopped.owned);
    }

    #[test]
    fn cli_flag_validation_stops_at_double_dash() {
        let args = vec![
            "--flag-before=yes".to_owned(),
            "--".to_owned(),
            "--config-dir".to_owned(),
            "/tmp/fake".to_owned(),
            "--mcp-socket=/tmp/fake.sock".to_owned(),
            "--dev".to_owned(),
        ];
        assert!(has_cli_flag(&args, &["--flag-before"]));
        assert!(!has_cli_flag(&args, &["--dev"]));
        assert_eq!(
            extract_unique_cli_flag_value(&args, &["--flag-before"]).unwrap(),
            Some("yes")
        );
        assert_eq!(
            extract_unique_cli_flag_value(&args, &["--config-dir"]).unwrap(),
            None
        );
        assert_eq!(
            extract_unique_cli_flag_value(&args, &["--mcp-socket"]).unwrap(),
            None
        );
    }

    #[cfg(windows)]
    #[test]
    fn windows_signal_pids_ignores_already_exited_pid() {
        let mut child = std::process::Command::new("cmd.exe")
            .args(["/C", "exit 0"])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .expect("spawn short-lived cmd");
        let pid = child.id();
        let _ = child.wait();
        assert!(!is_pid_alive(pid));
        assert!(signal_pids(&[pid], false).is_ok());
        assert!(signal_pids(&[pid], true).is_ok());
    }
}
