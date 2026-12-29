//! Application-owned network memberships and the Apple foreground lifecycle.

use super::{Store, platform_hooks, sdl};
use nightjar_core::internet::{self, networks};

pub(super) fn check_requested() -> bool {
    if std::env::args_os().nth(1).as_deref()
        != Some(std::ffi::OsStr::new("--check-private-networks"))
    {
        return false;
    }
    if let Err(provider) = networks::check_libraries() {
        eprintln!("nightjar: could not load {provider}");
        std::process::exit(1);
    }
    true
}

pub(super) fn open(store: &Store, enabled: bool) {
    // Even a build without providers can remove previously saved memberships.
    // The shared loader gates SDK activation and the settings page hides empty lists.
    if store.is_read_only() {
        return;
    }
    #[cfg(target_os = "ios")]
    {
        let root = store.dir().join("networks");
        if std::fs::create_dir_all(&root).is_err() || !super::ios_bridge::exclude_backup(&root) {
            eprintln!("nightjar: could not exclude private networks from backup");
            return;
        }
    }
    #[cfg(target_os = "tvos")]
    {
        use super::ios_bridge::{self, Stored};
        networks::register_keychain(
            |key| ios_bridge::stored_read(Stored::Keychain, key),
            |key, data| ios_bridge::stored_write(Stored::Keychain, key, data),
        );
    }
    let device = crate::hosts::device_name();
    if let Err(error) = networks::init_with_name(store.dir(), Some(&device)) {
        eprintln!("nightjar: could not open private networks: {error}");
        return;
    }
    networks::set_enabled(enabled);
    let _ = platform_hooks::PRIVATE_NETWORK_ROUTES.set(networks::set_routes);
    let _ = platform_hooks::PRIVATE_NETWORKS.set(platform_hooks::PrivateNetworks {
        tailscale: networks::available("tailscale"),
        zerotier: networks::available("zerotier"),
        configure: networks::configure,
        remove: networks::remove,
        status: networks::status,
        sign_in: sdl::open_url,
        login_again: networks::login_again,
    });
}

pub(super) fn setting_changed(on: bool) {
    #[cfg(any(target_os = "ios", target_os = "tvos"))]
    let gate = GATE.lock().unwrap();
    internet::set_enabled(on);
    #[cfg(any(target_os = "ios", target_os = "tvos"))]
    let on = gate.enabled(on);
    networks::set_enabled(on);
}

#[cfg(any(target_os = "ios", target_os = "tvos", test))]
#[derive(Default)]
struct Gate {
    paused: bool,
}

#[cfg(any(target_os = "ios", target_os = "tvos", test))]
impl Gate {
    fn background(&mut self, busy: bool, signing_in: bool) {
        // UIKit freezes workers. Draining a stream would prevent its normal IDR
        // recovery. Closing tsnet during Safari handoff loses its pending key.
        self.paused = !busy && !signing_in;
    }

    fn foreground(&mut self) {
        self.paused = false;
    }

    fn enabled(&self, on: bool) -> bool {
        on && !self.paused
    }
}

#[cfg(any(target_os = "ios", target_os = "tvos"))]
static GATE: std::sync::Mutex<Gate> = std::sync::Mutex::new(Gate { paused: false });

#[cfg(any(target_os = "ios", target_os = "tvos"))]
pub(super) fn background(busy: bool) {
    let mut gate = GATE.lock().unwrap();
    gate.background(busy, networks::awaiting_login());
    networks::set_enabled(gate.enabled(internet::enabled()));
}

#[cfg(any(target_os = "ios", target_os = "tvos"))]
pub(super) fn foreground() {
    let mut gate = GATE.lock().unwrap();
    gate.foreground();
    networks::set_enabled(gate.enabled(internet::enabled()));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn private_networks_preserve_streams_and_browser_login_across_suspension() {
        for (busy, signing_in) in [(true, false), (false, true), (true, true), (false, false)] {
            let mut gate = Gate::default();
            gate.background(busy, signing_in);
            assert_eq!(gate.enabled(true), busy || signing_in);
            // Saving the settings while hidden must respect pause and opt-out.
            assert!(!gate.enabled(false));
            gate.foreground();
            assert!(gate.enabled(true));
            assert!(!gate.enabled(false));
        }
    }
}
