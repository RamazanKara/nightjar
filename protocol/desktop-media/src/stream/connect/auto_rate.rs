//! Use the launch calculation on the idle worker too. Never retain a bitrate on the page.

use super::*;
use crate::network::{Network, Route};
use nightjar_policy::{bitrate::wired_start_kbps, rate_check::AutoRate};

pub(super) fn with_limits(
    record: &config::HostRecord,
    network: &Network,
    settings: &Settings,
    usual: u32,
    port: u32,
) -> u32 {
    let bitrate = wired_start_kbps(usual, port);
    if settings.stream_tips
        && let Ok(dir) = crate::config::config_dir()
    {
        crate::config::Store::tips_in(&dir).start(
            record,
            network,
            bitrate,
            nightjar_desktop_config::tips::now(),
        )
    } else {
        bitrate
    }
}

fn for_path(
    record: &config::HostRecord,
    network: &Network,
    route: &Route,
    wanted_kbps: u32,
    link_mbps: u32,
) -> AutoRate {
    let ip = record.address.parse().ok();
    let remote = network.cellular
        || route.vpn
        || location_override() == Location::Remote
        || ip.is_none_or(|ip| {
            nightjar_core::internet::is_tunnel(ip)
                || !(nightjar_core::session::is_private(ip) || ip.is_loopback())
        });
    // A numeric peer, on the same adapter the OS gave a cost for. A DNS name
    // can pick another peer at launch. A tunnel can change underneath us.
    let path = network
        .unmetered_path
        .as_ref()
        .filter(|p| {
            !network.cellular
                && !network.metered
                && !network.data_saver
                && network.error.is_none()
                && !p.adapter.is_empty()
                && !p.connection.is_empty()
                && route.adapter == p.adapter
                && !record.unique_id.is_empty()
                && !route.vpn
                && route.toward.is_ok()
                && ip.is_some_and(|ip| !nightjar_core::internet::is_tunnel(ip))
        })
        .map_or_else(String::new, |p| {
            format!(
                "{}/{}/{}/{}/{}",
                record.unique_id, record.address, record.http_port, p.adapter, p.connection
            )
        });
    AutoRate {
        wanted_kbps,
        path,
        remote,
        mobile: network.cellular,
        link_mbps,
    }
}

/// The actual stream can still ask its paired PC on an unknown route.
pub(super) fn launch(
    plan: &LaunchPlan,
    route: &Route,
    kbps: u32,
    link_mbps: u32,
) -> Option<AutoRate> {
    (plan.info.capabilities.has(Feature::AutoRateCheck)
        && plan.info.current_game == 0
        && plan
            .info
            .current_game_uuid
            .as_ref()
            .is_none_or(|id| id.is_empty())
        && !plan.settings.codec.is_pyrowave()
        && !plan.network.data_saver
        && plan.bitrate_limit_kbps == 0
        && plan.audio_only.is_none()
        && !plan.small_stream_input_only
        && plan.pause_and_play.is_none()
        && !plan.confirm_replace)
        .then(|| for_path(&plan.record, &plan.network, route, kbps, link_mbps))
}

/// Called on a dedicated worker only. Recheck the OS connection before sending,
/// since the player could have changed networks since the launcher last polled.
pub fn idle_auto_rate(
    record: &config::HostRecord,
    settings: &Settings,
    display: Display,
    network: &Network,
) -> Option<AutoRate> {
    if settings.bitrate_kbps != 0
        || settings.lower_bitrate.keeps()
        || settings.codec.is_pyrowave()
        || network.unmetered_path.is_none()
        || nightjar_policy::hosts::literal_ip(&record.address).is_none()
    {
        return None;
    }
    let route = crate::network::route(&record.address);
    let toward = network.toward(route.toward);
    let link = link_hints(
        true,
        toward.wired_link_mbps(),
        hint_env("NIGHTJAR_PYROWAVE_LINK_MBPS"),
        0,
        None,
    );
    let (w, h, fps, _) = stream_mode(settings, display);
    let (usual, _) = launch_bitrate(settings, (w, h, fps), false, link.link_mbps, 0, false);
    let kbps = with_limits(
        record,
        &toward,
        settings,
        usual,
        run::wired_port_mbps(&route, false),
    );
    let plan = for_path(record, network, &route, kbps, link.sent_link_mbps);
    (!plan.path.is_empty() && crate::network::still_unmetered(network)).then_some(plan)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::network::{Toward, UnmeteredPath};

    #[test]
    fn defaults_and_saved_defaults_use_the_final_budget_and_require_a_known_idle_path() {
        let mut p = super::super::replace_tests::launch_plan();
        let route = Route {
            adapter: "eth0".into(),
            vpn: false,
            toward: Ok(Toward {
                wireless: false,
                link_mbps: 10,
            }),
        };
        p.info.current_game = 0;
        p.record.unique_id = "paired".to_owned();
        p.record.address = "192.168.1.1".into();
        assert!(launch(&p, &route, 8_000, 10).is_none());
        let xml = include_str!(
            "../../../../../app/src/test/resources/protocol/rubylight-30-serverinfo.xml"
        )
        .replace(
            "</root>",
            "<AutoRateCheckVersion>1</AutoRateCheckVersion></root>",
        );
        p.info.capabilities =
            nightjar_policy::http::HostCapabilities::from_server_info_xml(&xml).unwrap();
        p.network.unmetered_path = Some(UnmeteredPath {
            adapter: "eth0".into(),
            connection: "first".into(),
        });
        for settings in [
            Settings::default(),
            serde_json::from_str(r#"{"bitrate_kbps":0}"#).unwrap(),
        ] {
            p.settings = settings;
            assert!(run::fresh_auto_start(&p, AppRole::Stream, false));
            let (w, h, fps, _) = stream_mode(&p.settings, p.display);
            let (usual, _) = launch_bitrate(&p.settings, (w, h, fps), false, 10, 0, false);
            let kbps = with_limits(&p.record, &p.network, &p.settings, usual, 10);
            let start = launch(&p, &route, kbps, 10).unwrap();
            assert_eq!(start.wanted_kbps, usual.min(8_000));
            assert_eq!(start.link_mbps, 10);
            assert!(!start.path.is_empty());
            assert!(!start.remote);
        }
        let path = |p: &LaunchPlan| launch(p, &route, 8_000, 10).unwrap().path;
        let first = path(&p);
        p.network.unmetered_path.as_mut().unwrap().connection = "second".into();
        assert_ne!(first, path(&p));
        p.network.unmetered_path.as_mut().unwrap().adapter = "other".into();
        assert!(path(&p).is_empty());
        p.network.unmetered_path = None;
        assert!(path(&p).is_empty());
        p.network.cellular = true;
        let mobile = launch(&p, &route, 8_000, 0).unwrap();
        assert!(mobile.mobile && mobile.remote && mobile.path.is_empty());
        p.bitrate_limit_kbps = 100_000;
        assert!(launch(&p, &route, 8_000, 0).is_none());
        p.bitrate_limit_kbps = 0;
        p.network.data_saver = true;
        assert!(launch(&p, &route, 8_000, 0).is_none());
    }
}
