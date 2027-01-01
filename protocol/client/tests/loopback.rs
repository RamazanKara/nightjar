//! Consolidated loopback integration tests for `nightjar-core` (`control_loopback`,
//! `enet_outage`, `http_api`). `session_loopback` remains its own binary because
//! `tools/windows_test_paths.py` pins its Windows Firewall executable name.

#[path = "control_loopback.rs"]
mod control_loopback;
#[path = "enet_outage.rs"]
mod enet_outage;
#[path = "http_api.rs"]
mod http_api;
