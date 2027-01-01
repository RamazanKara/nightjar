package com.limelight.nativeapi;

import com.limelight.nvstream.jni.Json;
import com.limelight.nvstream.jni.NightjarConsoleJni;

import java.util.ArrayList;
import java.util.Collections;
import java.util.List;

/** GET /capabilities: what the host speaks and what this device may do on it. */
public final class NativeCapabilities {
    /** GET /library?include=unadded lists the games a host found in its stores but has not added. */
    public static final String LIBRARY_UNADDED = "library.unadded";
    /** POST /library/add adds one of those games. */
    public static final String LIBRARY_ADD = "library.add";
    /** GET /library says which games have an update to finish, and POST /library/update asks a game's store for it. */
    public static final String LIBRARY_UPDATES = "library.updates";
    /** POST /session/couch-menu opens the menu the host draws into this device's stream. */
    public static final String COUCH_MENU = "session.couch_menu";
    /** POST /session/continue-here moves the running game's stream here; GET /session carries playing_on and moved_to. */
    public static final String CONTINUE_HERE = "session.continue_here";
    /** A device that resumes another device's game joins it as a guest; the device playing lets it in. */
    public static final String SESSION_GUESTS = "session.guests";
    /** POST /session/guests/invites: links that pair a friend's Nightjar as a guest over the internet. */
    public static final String GUEST_INVITES = "session.guest-invites";
    /** GET /wake lists the PC's wake targets: every adapter's MAC and subnet broadcasts. */
    public static final String WAKE = "wake";
    /** USB devices this device forwards to the host during a stream (control message 0x553A). */
    public static final String USB = "usb";
    /** The first {@code usb.version} with {@code /usb/attach}. */
    private static final int USB_AHEAD_VERSION = 3;
    /** /actions/clipboard?type=png carries PNG images; the clipboard permissions still decide each request. */
    public static final String CLIPBOARD_IMAGE = "clipboard.image";
    /** GET /folders lists the folders the PC shares while it shares one; this device's grants decide which. */
    public static final String FOLDERS = "folders";
    /** GET /coop lists the PC's Nucleus Co-op sessions and POST /coop/join seats this device in one. */
    public static final String COOP = "coop";
    /** GET /audio and POST /audio/settings carry night mode for this device's stream. */
    public static final String NIGHT_MODE = "audio.night_mode";
    /** GET /audio and POST /audio/settings carry headphone surround for this device's stream. */
    public static final String HEADPHONE_SURROUND = "audio.headphone_surround";
    /** GET/POST /audio/party carry Couch Party Audio mix, per-guest spatial controls, and PC speaker mirroring. */
    public static final String AUDIO_PARTY = "audio.party";
    /** GET /session/suspend reads Quick Suspend's state; POST /session/suspend and /session/resume pause and resume the game. */
    public static final String QUICK_SUSPEND = "session.quick_suspend";
    public static final String PAUSE_AND_PLAY = "session.pause_and_play";
    public static final String TARGETED_QUIT = "session.targeted_quit";
    public static final String TARGETED_END = "session.targeted_end";
    /** POST /workstation/workspaces syncs paired Work controller workspaces while this exact current listing is present. */
    public static final String WORKSTATION_WORKSPACES = "workstation.workspaces.v1";
    /** GET /workstation/status and the /workstation/* POST routes answer for this device while this exact current listing is present. */
    public static final String WORKSTATION_CONTROL = "workstation.control.v1";
    public static final String WORKSTATION_DESKTOP_INPUT = "workstation.desktop_input.v1";
    /** GET and POST /workstation/agent surface host AI agent HUD status and remote human-supervision controls. */
    public static final String WORKSTATION_AGENT = "workstation_agent";

    public final int apiVersion;
    public final String hostName;
    public final String hostVersion;
    /** Optional host OS description advertised by Native API v1 (null on older/third-party hosts). */
    public final String hostOs;
    /** Optional primary host GPU model advertised by Native API v1 (null on older/third-party hosts). */
    public final String hostGpu;
    /** Optional host GPU driver version advertised by Native API v1 (null on older/third-party hosts). */
    public final String hostGpuDriver;
    /** Optional short host git commit hash advertised by Native API v1 (null on older/third-party hosts). */
    public final String hostGitCommit;
    /** Optional lowercase hex SHA-256 of the host Web Console leaf TLS cert (port 47990). */
    public final String consoleCertSha256;
    public final List<String> features;
    public final boolean list;
    public final boolean view;
    public final boolean launch;
    /** The per-device host control permission. It is off by default and Close game needs it. */
    public final boolean hostControl;
    /** The per-device USB permission: only {@code true} allows it. */
    public final boolean usb;
    /** The per-device "Approve new devices" permission. */
    public final boolean pairingApprove;
    /** Where the PC stands with USB devices from this device, or null when it does not say. */
    public final UsbHostState usbState;
    /** What the PC speaks about USB devices ({@code usb.version}); 0 when it does not say. */
    private int usbVersion;

    NativeCapabilities(int apiVersion, String hostName, String hostVersion, List<String> features,
                       boolean list, boolean view, boolean launch, boolean hostControl, boolean usb,
                       boolean pairingApprove) {
        this(apiVersion, hostName, hostVersion, null, null, null, null, null, features,
                list, view, launch, hostControl, usb, pairingApprove, null);
    }

    NativeCapabilities(int apiVersion, String hostName, String hostVersion,
                       String hostOs, String hostGpu, String hostGpuDriver, String hostGitCommit,
                       String consoleCertSha256,
                       List<String> features,
                       boolean list, boolean view, boolean launch, boolean hostControl, boolean usb,
                       boolean pairingApprove, UsbHostState usbState) {
        this.apiVersion = apiVersion;
        this.hostName = hostName;
        this.hostVersion = hostVersion;
        this.hostOs = hostOs;
        this.hostGpu = hostGpu;
        this.hostGpuDriver = hostGpuDriver;
        this.hostGitCommit = hostGitCommit;
        this.consoleCertSha256 = consoleCertSha256;
        this.features = Collections.unmodifiableList(features);
        this.list = list;
        this.view = view;
        this.launch = launch;
        this.hostControl = hostControl;
        this.usb = usb;
        this.pairingApprove = pairingApprove;
        this.usbState = usbState;
    }

    /** Whether this device may make invites to play over the internet: Approve new devices or Host control. */
    public boolean mayInvite() {
        return has(GUEST_INVITES) && (pairingApprove || hostControl);
    }

    /** Whether the host forwards USB devices and lets this device do it. */
    public boolean offersUsbForwarding() {
        return usb && has(USB) && (usbState == null || usbState.missing == 0);
    }

    /** Whether the host takes them before a launch too, so that they are there when the game starts. */
    public boolean takesUsbAhead() {
        return offersUsbForwarding() && usbState == UsbHostState.READY && usbVersion >= USB_AHEAD_VERSION;
    }

    /** What is missing before the host takes this device's USB devices; 0 when nothing is, or it never does. */
    public int usbMissing() {
        return usbState == null ? 0 : usbState.missing;
    }

    /** The device may restore the PC for the foreground game it launched. */
    public boolean offersRestorePc() {
        return launch && has(TARGETED_END);
    }

    /** Whether this device may request a guarded launch. A current game offer is needed too. */
    public boolean offersPauseAndPlay() {
        return launch && has(QUICK_SUSPEND) && has(PAUSE_AND_PLAY);
    }

    /** Whether the host pauses the running game on request and this device may ask: Launch or Host control. */
    public boolean offersQuickSuspend() {
        return (launch || hostControl) && has(QUICK_SUSPEND);
    }

    /** Whether the host offers the audio setting {@code id} and lets this device change it: View or Launch. */
    public boolean offersAudio(String id) {
        return (view || launch) && has(id);
    }

    /**
     * Whether paired Work controller workspace sync is offered: the current native
     * {@code workstation.workspaces.v1} listing and live View streams permission. Launch and Host
     * control alone never enable it.
     */
    public boolean offersWorkstationWorkspaces() {
        return apiVersion == 1 && view && has(WORKSTATION_WORKSPACES);
    }

    /** Whether host AI agent HUD status and supervision controls are offered for this device. */
    public boolean offersWorkstationAgent() {
        return apiVersion == 1 && has(WORKSTATION_AGENT) && (view || launch || hostControl);
    }

    /** Whether {@code knownJson} ({@link KnownCapabilities#of}) offers moving the game's stream to this device, which takes View and Launch. */
    public static boolean offersContinueHere(String knownJson) {
        if (knownJson == null) {
            return false;
        }
        try {
            NativeCapabilities capabilities = parse(knownJson);
            return capabilities.view && capabilities.launch && capabilities.has(CONTINUE_HERE);
        } catch (Json.SyntaxException e) {
            return false;
        }
    }

    /** Whether a host's stored capabilities say a stream of another device's game joins it as a guest ({@code session.guests}). */
    public static boolean offersSessionGuests(String knownJson) {
        if (knownJson == null) {
            return false;
        }
        try {
            return parse(knownJson).has(SESSION_GUESTS);
        } catch (Json.SyntaxException e) {
            return false;
        }
    }

    /**
     * Whether a device without Launch can join a game someone plays there: as a guest ({@code session.guests}), or as a
     * friend with an invite, whom the host lets ask even while other devices may not ({@code session.guest-invites}).
     */
    public static boolean offersJoining(String knownJson) {
        NativeCapabilities capabilities = parseOptional(knownJson);
        return capabilities != null && (capabilities.has(SESSION_GUESTS) || capabilities.has(GUEST_INVITES));
    }

    /** Whether the host advertises {@code feature} (one of the constants here, or any other name). */
    public boolean has(String feature) {
        return features.contains(feature);
    }

    private static String optNonEmpty(Json.Obj obj, String key) {
        if (obj == null) return null;
        String value = obj.optString(key, null);
        return (value == null || value.trim().isEmpty()) ? null : value.trim();
    }

    /**
     * Extracts the host Web Console TLS certificate SHA-256 hex fingerprint advertised in
     * {@code knownJson} ({@link KnownCapabilities#of}), or {@code null} when absent or invalid.
     */
    public static String consoleCertSha256(String knownJson) {
        NativeCapabilities caps = parseOptional(knownJson);
        return caps != null ? caps.consoleCertSha256 : null;
    }

    /**
     * Parses cached `/capabilities` JSON for optional host metadata, returning {@code null} when absent or invalid.
     * Falls back to direct JSON parsing of the {@code host} object when the native JNI parser is unavailable.
     */
    public static NativeCapabilities parseOptional(String raw) {
        if (raw == null || raw.trim().isEmpty()) {
            return null;
        }
        try {
            return parse(raw);
        } catch (UnsatisfiedLinkError | NoClassDefFoundError ignored) {
            try {
                Json.Obj src = Json.parseObject(raw);
                Json.Obj host = src.optObject("host");
                if (host == null) return null;
                return new NativeCapabilities(
                        src.optInt("api_version", 0),
                        optNonEmpty(host, "name"),
                        optNonEmpty(host, "version"),
                        optNonEmpty(host, "os"),
                        optNonEmpty(host, "gpu"),
                        optNonEmpty(host, "gpu_driver"),
                        optNonEmpty(host, "git_commit"),
                        optNonEmpty(host, "console_cert_sha256"),
                        Collections.emptyList(),
                        false, false, false, false, false, false, null);
            } catch (Json.SyntaxException ignoredJson) {
                return null;
            }
        } catch (Json.SyntaxException ignored) {
            return null;
        }
    }

    static NativeCapabilities parse(String raw) {
        Json.Obj env = Json.parseObject(NightjarConsoleJni.parseCapabilitiesLenient(raw));
        Json.Obj ok = env.optObject("ok");
        if (ok == null) {
            Json.Obj err = env.optObject("error");
            throw new Json.SyntaxException(err != null ? err.optString("message", "malformed capabilities") : "malformed capabilities");
        }
        Json.Obj src = Json.parseObject(raw);
        Json.Obj host = src.optObject("host");
        Json.Obj permissions = ok.getObject("permissions");
        Json.Obj usb = src.optObject("usb");
        List<String> features = new ArrayList<>();
        Json.Arr array = ok.optArray("features");
        for (int i = 0; array != null && i < array.length(); i++) {
            String feature = array.getString(i);
            if (!feature.isEmpty()) features.add(feature);
        }
        NativeCapabilities parsed = new NativeCapabilities(ok.optInt("api_version", 0),
                optNonEmpty(host, "name"),
                optNonEmpty(host, "version"),
                optNonEmpty(host, "os"),
                optNonEmpty(host, "gpu"),
                optNonEmpty(host, "gpu_driver"),
                optNonEmpty(host, "git_commit"),
                optNonEmpty(host, "console_cert_sha256"),
                features,
                permissions.optBoolean("list"), permissions.optBoolean("view"), permissions.optBoolean("launch"),
                permissions.optBoolean("host_control"), permissions.optBoolean("usb"),
                permissions.optBoolean("pairing_approve"),
                usb == null ? null : UsbHostState.of(usb.optString("state", "")));
        if (usb != null) parsed.usbVersion = usb.optInt("version", 0);
        return parsed;
    }

    static NativeCapabilities parse(Json.Obj json) {
        return parse(json.toString());
    }
}
