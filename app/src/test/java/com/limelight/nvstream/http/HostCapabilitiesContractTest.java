package com.limelight.nvstream.http;

import com.limelight.nvstream.http.HostCapabilities.Availability;
import com.limelight.nvstream.http.HostCapabilities.Family;
import com.limelight.nvstream.http.HostCapabilities.Feature;
import com.limelight.nvstream.http.HostCapabilities.Reason;

import org.json.JSONObject;
import org.junit.Test;

import java.io.File;
import java.net.URL;
import java.util.ArrayList;
import java.util.Iterator;
import java.util.List;
import java.util.Objects;
import java.util.TreeMap;
import java.util.TreeSet;

import static org.junit.Assert.*;

/**
 * The capabilities contract shared with nightjar-core: every serverinfo fixture has an
 * expected-features JSON in src/test/resources/protocol/capabilities, and both this test and
 * protocol/client/tests/capabilities_contract.rs assert it, so HostCapabilities and
 * http/capabilities.rs cannot drift apart unnoticed. A feature only one side has is an object
 * {"only": "java" | "rust", "availability": ..., "comment": why}. A contract with "nativeCapabilities" (the native
 * API's GET /capabilities body) applies it after serverinfo, as a client does once that API answered: the file
 * transfer features come from there.
 */
public class HostCapabilitiesContractTest {
    private static final String SERVERINFO = "-serverinfo.xml";
    private static final String CONTRACT = "-serverinfo.json";

    /** The contract name of each feature; a feature without one fails every contract. */
    private static String featureName(Feature feature) {
        switch (feature) {
            case PERMISSIONS: return "permissions";
            case OTP_PAIRING: return "otp_pairing";
            case CLIPBOARD: return "clipboard";
            case SERVER_COMMANDS: return "server_commands";
            case APP_UUIDS: return "app_uuids";
            case LAUNCH_BY_UUID: return "launch_by_uuid";
            case GUEST_LAUNCH: return "guest_launch";
            case VIRTUAL_DISPLAY: return "virtual_display";
            case VIRTUAL_DISPLAY_HDR: return "virtual_display_hdr";
            case HOST_DISPLAY_MODES: return "host_display_modes";
            case DISPLAY_SCALE: return "display_scale";
            case FRACTIONAL_REFRESH: return "fractional_refresh";
            case HOST_VRR: return "host_vrr";
            case RUNTIME_BITRATE: return "runtime_bitrate";
            case PYROWAVE: return "pyrowave";
            case PYROWAVE_RECORDS: return "pyrowave_records";
            case PYROWAVE_BANDWIDTH_PROBE: return "pyrowave_bandwidth_probe";
            case HARDWARE_METRICS: return "hardware_metrics";
            case NETWORK_PATH: return "network_path";
            case FRAME_LIMITER_STATUS: return "frame_limiter_status";
            case CONTROLLER_PREPARATION: return "controller_preparation";
            case REMOTE_SESSION_TILES: return "remote_session_tiles";
            case HOST_CONFIRMS_REPLACEMENT: return "host_confirms_replacement";
            case HOST_TIMING: return "host_timing";
            case WEB_UI: return "web_ui";
            case CURSOR_SHAPE: return "cursor_shape";
            case AUTOMATIC_MOUSE: return "automatic_mouse";
            case FRAME_WARP: return "frame_warp";
            case MOTION_COVER: return "motion_cover";
            case NATIVE_API: return "native_api";
            case SLEEP: return "sleep";
            case FILE_UPLOAD: return "file_upload";
            case FILE_DOWNLOAD: return "file_download";
            case DOLBY_VISION: return "dolby_vision";
            case HLG: return "hlg";
            case CLIENT_FEC: return "client_fec";
            case BANDWIDTH_PROBE: return "bandwidth_probe";
            case AUTO_RATE_CHECK: return "auto_rate_check";
            case USB_FORWARDING: return "usb_forwarding";
            case AUDIO_PASSTHROUGH: return "audio_passthrough";
            case SURROUND_714: return "surround_714";
            case TEXT_INPUT: return "text_input";
            case CLIENT_KEYBOARD_LAYOUT: return "client_keyboard_layout";
            case PEN_BARREL_ROLL: return "pen_barrel_roll";
            case CONTROLLER_IDENTITY: return "controller_identity";
            case PIPELINE_RATES: return "pipeline_rates";
            case SECOND_SCREEN: return "second_screen";
            case INTERNET_PLAY: return "internet_play";
            case IMAGE_CLIPBOARD: return "image_clipboard";
            case SHARED_FOLDERS: return "shared_folders";
            case COOP: return "coop";
            case MIC_ONLY: return "mic_only";
            case SPEAKERS_ONLY: return "speakers_only";
            case CONTINUE_HERE: return "continue_here";
            case PC_RESTART: return "pc_restart";
            case PC_SHUTDOWN: return "pc_shutdown";
            case PC_HIBERNATE: return "pc_hibernate";
            case HOST_UPDATE: return "host_update";
            case PAIRING_APPROVE: return "pairing_approve";
            case QUICK_SUSPEND: return "quick_suspend";
            case PAUSE_AND_PLAY: return "pause_and_play";
            case TARGETED_QUIT: return "targeted_quit";
            case TARGETED_END: return "targeted_end";
            case STREAM_DVR: return "stream_dvr";
            case AWAY_WAKE_RELAY: return "away_wake_relay";
            case STREAM_DOCTOR_V2: return "stream_doctor_v2";
            case LAUNCH_CURTAIN: return "launch_curtain";
            case HEADPHONE_SURROUND: return "headphone_surround";
            case HUB_SYNC: return "hub_sync";
            case PARTY_AUDIO: return "party_audio";
            case GF16_FEC: return "gf16_fec";
            case HI_RES_PCM: return "hi_res_pcm";
            case AUDIO_REDUNDANCY: return "audio_redundancy";
            case PAKE_PAIRING: return "pake_pairing";
            case CHACHA_CIPHER: return "chacha_cipher";
            case AEAD_AUDIO: return "aead_audio";
            case ACKED_LTR: return "acked_ltr";
            case INPUT_REPEAT: return "input_repeat";
            case HDR_CALIBRATION: return "hdr_calibration";
            case GAMEPAD_OVERRIDE: return "gamepad_override";
            case WORKSTATION_WORKSPACES: return "workstation_workspaces";
            case WORKSTATION_CONTROL: return "workstation_control";
            case WORKSTATION_DESKTOP_INPUT: return "workstation_desktop_input";
            case PAIRING_GUIDE: return "pairing_guide";
            case WIFI_KEEP_AWAKE: return "wifi_keep_awake";
            case PRIVACY_CURTAIN: return "privacy_curtain";
            case MONITOR_SWITCH: return "monitor_switch";
            case FRAME_GENERATION: return "frame_generation";
            case DVR_DOWNLOAD: return "dvr_download";
            case WORKSTATION_AGENT: return "workstation_agent";
            case GAME_UPDATES: return "game_updates";
            case SCREEN_CHANGE: return "screen_change";
            case GUESTS_CHANGED: return "guests_changed";
            default: return null;
        }
    }

    private static String reasonName(Reason reason) {
        switch (reason) {
            case UPDATE_HOST: return "update_host";
            case PAIR: return "pair";
            case VIEW_PERMISSION: return "view_permission";
            case CLIPBOARD_PERMISSION: return "clipboard_permission";
            case COMMAND_PERMISSION: return "command_permission";
            case NO_COMMANDS: return "no_commands";
            case VIRTUAL_DISPLAY_OFF: return "virtual_display_off";
            case VIRTUAL_DISPLAY_DRIVER: return "virtual_display_driver";
            case HARDWARE_METRICS_OFF: return "hardware_metrics_off";
            case SLEEP_PERMISSION: return "sleep_permission";
            case RESTART_SHUTDOWN_PERMISSION: return "restart_shutdown_permission";
            case PAIRING_APPROVE_PERMISSION: return "pairing_approve_permission";
            case FILE_PERMISSION: return "file_permission";
            case USB_PERMISSION: return "usb_permission";
            case USB_SETUP: return "usb_setup";
            case FOLDER_PERMISSION: return "folder_permission";
            default: throw new AssertionError("Reason " + reason + " has no contract name");
        }
    }

    private static String familyName(Family family) {
        switch (family) {
            case GAMESTREAM: return "gamestream";
            case SUNSHINE: return "sunshine";
            case APOLLO: return "apollo";
            case VIBEPOLLO: return "vibepollo";
            case RUBYLIGHT: return "rubylight";
            case UNKNOWN: return "unknown";
            default: throw new AssertionError("Family " + family + " has no contract name");
        }
    }

    private static String availabilityName(Availability availability) {
        switch (availability.state) {
            case SUPPORTED: return "supported";
            case UNKNOWN: return "unknown";
            default: return availability.reason == null ? "unsupported" : "unsupported:" + reasonName(availability.reason);
        }
    }

    private static File resourceDir(String path) throws Exception {
        URL url = HostCapabilitiesContractTest.class.getResource(path);
        assertNotNull("No resource folder " + path, url);
        return new File(url.toURI());
    }

    private static TreeSet<String> names(File dir, String suffix) {
        TreeSet<String> names = new TreeSet<>();
        for (String name : Objects.requireNonNull(dir.list(), dir.toString())) {
            if (name.endsWith(suffix)) {
                names.add(name.substring(0, name.length() - suffix.length()));
            }
        }
        return names;
    }

    /** The features this side must have, with their availability; Rust-only ones are left out. */
    private static TreeMap<String, String> expectedForJava(String fixture, JSONObject features) throws Exception {
        TreeMap<String, String> expected = new TreeMap<>();
        for (Iterator<String> keys = features.keys(); keys.hasNext(); ) {
            String name = keys.next();
            JSONObject entry = features.optJSONObject(name);
            if (entry == null) {
                expected.put(name, features.getString(name));
                continue;
            }
            String only = entry.optString("only");
            assertTrue(fixture + ": " + name + " needs \"only\": \"java\" or \"rust\"",
                    only.equals("java") || only.equals("rust"));
            assertFalse(fixture + ": platform-specific " + name + " needs a comment",
                    entry.optString("comment").isEmpty());
            if (only.equals("java")) {
                expected.put(name, entry.getString("availability"));
            }
        }
        return expected;
    }

    @Test
    public void javaCapabilitiesMatchTheSharedContract() throws Exception {
        File dir = resourceDir("/protocol/capabilities");
        List<String> drift = new ArrayList<>();
        for (String fixture : names(dir, CONTRACT)) {
            JSONObject contract = new JSONObject(TestHosts.serverInfo("capabilities/" + fixture + CONTRACT));
            assertEquals(fixture + ": serverinfo field", fixture + SERVERINFO, contract.getString("serverinfo"));
            HostCapabilities caps = TestHosts.fixture(fixture + SERVERINFO);
            JSONObject nativeCapabilities = contract.optJSONObject("nativeCapabilities");
            if (nativeCapabilities != null) {
                caps = caps.withNativeCapabilities(nativeCapabilities.toString());
            }
            if (!familyName(caps.family()).equals(contract.getString("family"))) {
                drift.add(fixture + ": family " + familyName(caps.family()) + " != " + contract.getString("family"));
            }
            String hostVersion = contract.isNull("hostVersion") ? null : contract.getString("hostVersion");
            if (!Objects.equals(caps.hostVersion(), hostVersion)) {
                drift.add(fixture + ": hostVersion " + caps.hostVersion() + " != " + hostVersion);
            }
            TreeMap<String, String> expected = expectedForJava(fixture, contract.getJSONObject("features"));
            for (Feature feature : Feature.values()) {
                String name = featureName(feature);
                if (name == null) {
                    drift.add(fixture + ": " + feature + " has no contract name");
                    continue;
                }
                String actual = availabilityName(caps.availability(feature));
                String want = expected.remove(name);
                if (want == null) {
                    drift.add(fixture + ": " + name + " is not in the contract");
                } else if (!want.equals(actual)) {
                    drift.add(fixture + ": " + name + " " + actual + " != " + want);
                }
            }
            for (String name : expected.keySet()) {
                drift.add(fixture + ": " + name + " is in the contract but not in Feature");
            }
        }
        assertTrue("capabilities drift:\n" + String.join("\n", drift), drift.isEmpty());
    }

    @Test
    public void everyServerInfoFixtureHasAContract() throws Exception {
        TreeSet<String> fixtures = names(resourceDir("/protocol"), SERVERINFO);
        assertFalse(fixtures.isEmpty());
        assertEquals(fixtures, names(resourceDir("/protocol/capabilities"), CONTRACT));
    }
}
