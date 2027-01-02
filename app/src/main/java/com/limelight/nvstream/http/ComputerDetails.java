package com.limelight.nvstream.http;

import java.security.cert.X509Certificate;
import java.util.ArrayList;
import java.util.List;
import java.util.Objects;


/**
 * Persistent and transient state for a paired or discovered streaming host, including addresses,
 * pinned certificate, capabilities, permissions, and running session metadata.
 */
public class ComputerDetails {
    public static final int PERMISSION_CONTROLLER = 1 << 8;
    public static final int PERMISSION_INPUT = 0x00001F00;
    public static final int PERMISSION_CLIPBOARD_SET = 1 << 16;
    public static final int PERMISSION_CLIPBOARD_READ = 1 << 17;
    public static final int PERMISSION_SERVER_COMMAND = 1 << 20;
    public static final int PERMISSION_LIST = 1 << 24;
    public static final int PERMISSION_VIEW = 1 << 25;
    public static final int PERMISSION_LAUNCH = 1 << 26;
    // Masks in the order of the host_permission_names string array
    public static final int[] PERMISSION_DISPLAY_MASKS = {1 << 8, 1 << 9, 1 << 10, 1 << 11, 1 << 12,
            PERMISSION_CLIPBOARD_SET, PERMISSION_CLIPBOARD_READ, PERMISSION_SERVER_COMMAND, PERMISSION_LIST,
            PERMISSION_VIEW | PERMISSION_LAUNCH, PERMISSION_LAUNCH};

    public enum State {
        ONLINE, OFFLINE, UNKNOWN
    }

    public static class AddressTuple {
        public String address;
        public int port;

        public AddressTuple(String address, int port) {
            if (address == null) {
                throw new IllegalArgumentException("Address cannot be null");
            }
            if (port <= 0 || port > 65535) {
                throw new IllegalArgumentException("Invalid port");
            }

            // If this was an escaped IPv6 address, remove the brackets
            if (address.startsWith("[") && address.endsWith("]")) {
                address = address.substring(1, address.length() - 1);
            }

            this.address = address;
            this.port = port;
        }

        @Override
        public int hashCode() {
            return Objects.hash(address, port);
        }

        @Override
        public boolean equals(Object obj) {
            if (!(obj instanceof AddressTuple)) {
                return false;
            }

            AddressTuple that = (AddressTuple) obj;
            return address.equals(that.address) && port == that.port;
        }

        public String toString() {
            if (address.contains(":")) {
                // IPv6
                return "[" + address + "]:" + port;
            }
            else {
                // IPv4 and hostnames
                return address + ":" + port;
            }
        }
    }

    // Persistent attributes
    /** Local registry key, including any port the host manager assigned. */
    public String uuid;
    /** Exact serverinfo uniqueid supplied by the registry. Never derive it from a key's spelling. */
    public String serverId;

    public String serverId() {
        return serverId != null ? serverId : uuid;
    }

    public String name;
    /**
     * The name this device shows instead of {@link #name}, set by the user and kept in HostNames. It is
     * not persistent in the database and {@link #update} leaves it alone, so a poll that renames the
     * PC cannot replace it.
     */
    public String alias;
    public AddressTuple localAddress;
    public AddressTuple remoteAddress;
    public AddressTuple manualAddress;
    /** Only while a typed address is added: it named no port, so the ports beside another host are asked too. */
    public boolean typedWithoutPort;
    public AddressTuple ipv6Address;
    /**
     * The known address the user chose to always connect through, or null for the automatic pick
     * (Moonlight V+ PC's pinned address). Kept beside the database ({@code PinnedAddresses}).
     */
    public AddressTuple pinnedAddress;
    public String macAddress;
    public X509Certificate serverCert;

    // Transient attributes
    public State state;
    public AddressTuple activeAddress;
    public int httpsPort;
    public int externalPort;
    public PairingManager.PairState pairState;
    public int runningGameId;
    public boolean sessionIdle;
    public String runningGameUuid;
    public String rawAppList;
    public boolean nvidiaServer;
    public long permission = -1;
    // What the host can do, from its last serverinfo reply; offline PCs keep their cached copy.
    public HostCapabilities caps = HostCapabilities.UNKNOWN;
    public boolean encoderBitrateSupported;
    public int encoderBitrateKbps;
    public int initialEncoderBitrateKbps;
    public ArrayList<String> serverCommands = new ArrayList<>();
    public boolean frameLimiterEnabled;
    public boolean virtualDisplayFrameLimiterEnabled;
    public long frameLimiterFpsLimitMilliHz;
    public long pyroWaveHostLinkMbps;
    /** How the last poll reached the PC (InternetPlay.path): "lan", "ipv6", "mapped" or "punched". Not saved. */
    public String internetPath;
    /** Why no path reached a PC that gave this device internet play details, in words; null otherwise. Not saved. */
    public String unreachable;
    /** The PC gave this device its key for Play over the internet. Not saved here: the engine keeps it. */
    public boolean internetKey;
    /** Last paired private-network hint, without network addresses or identities. */
    public String privateNetworkHint;
    /** The PC has an address outside its network that the player gave it, such as a VPN's (away.rs). Not saved here. */
    public boolean ownWay;
    /** The last poll found this PC offline, from another network than the PC's own. Not saved. */
    public boolean fromAway;
    /**
     * What to do about an offline PC from another network, for Away.adviceText; Away.NONE for nothing. A PC that is not
     * known to be offline yet has it only while it is looked for over the internet. Not saved.
     */
    public int awayAdvice = -1;
    /**
     * The last poll reached none of the PC's addresses, and at one of them another certificate than the pinned one
     * answered: another PC or program answers in its place. Not saved.
     */
    public volatile boolean anotherCertificate;
    public int pyroWaveBandwidthProbeBytes;
    /** Frame-shaped UDP probes with the handshake (Vibeshine), and the FEC its wire budget counts. */
    public boolean pyroWaveBurstProbe;
    public int pyroWaveCriticalFecPercentage;
    public int pyroWaveMinParityShards;
    /**
     * The packed full-chroma modes the host offers (Rubylight's {@code Packed444Modes}: HEVC 8-bit 1,
     * HEVC 10-bit 2, AV1 8-bit 4, AV1 10-bit 8), or -1 when its serverinfo does not say.
     */
    public int packed444Modes = -1;
    /**
     * Operating system advertised in {@code <HostPlatform>} ({@code "windows"}, {@code "linux"},
     * {@code "macos"}, or {@code "unknown"} / empty when omitted).
     */
    public String hostPlatform = "";
    /**
     * Why this device's latest stream on the host failed, in the host's words (Rubylight's
     * {@code RustHostLastFailure}), or empty when it does not say.
     */
    public String hostLastFailure = "";

    /** The owner's PC keeps this certificate so it can be allowed again. */
    public boolean accessEnded() {
        return pairState != PairingManager.PairState.PAIRED && ACCESS_ENDED.equals(hostLastFailure);
    }
    public static final String ACCESS_ENDED = "Your access to this PC has ended.";

    /**
     * Whether the host reports a running game. Apollo hides the game while its input-only mode is
     * on: it sends game ID 0 and a free state, but still the game's UUID.
     */
    public boolean hasRunningGame() {
        return runningGameId != 0 || (runningGameUuid != null && !runningGameUuid.isEmpty());
    }

    public boolean supportsHardwareMetrics() {
        return caps.has(HostCapabilities.Feature.HARDWARE_METRICS) && pairState == PairingManager.PairState.PAIRED &&
                hasPermission(PERMISSION_VIEW | PERMISSION_LAUNCH);
    }

    public boolean supportsPyroWaveBandwidthProbe() {
        return caps.has(HostCapabilities.Feature.PYROWAVE_BANDWIDTH_PROBE) &&
                pairState == PairingManager.PairState.PAIRED &&
                pyroWaveBandwidthProbeBytes == NvHTTP.PYROWAVE_BANDWIDTH_PROBE_BYTES;
    }

    public boolean supportsPyroWavePaceCalibration() {
        return caps.has(HostCapabilities.Feature.PYROWAVE) && pairState == PairingManager.PairState.PAIRED &&
                pyroWaveBurstProbe;
    }

    /** Offline PCs can lack live pairing and permission data. Explicit denials still apply. */
    public boolean allowsGameShortcuts() {
        return uuid != null && !uuid.isEmpty() && (pairState == null || pairState == PairingManager.PairState.PAIRED)
                && hasPermission(PERMISSION_LAUNCH);
    }

    public boolean hasPermission(int mask) {
        // Hosts without Apollo permissions retain their existing behavior.
        return permission == -1 || (permission & mask) != 0;
    }

    /** True when paired to view/join a running game without launch permission (e.g. an invited friend). */
    public boolean isJoinOnlyGuest() {
        return hasPermission(PERMISSION_LIST)
                && hasPermission(PERMISSION_VIEW)
                && !hasPermission(PERMISSION_LAUNCH);
    }

    /**
     * Whether Quit game reaches what the PC runs. A PC that names its game for Quit names it only to the device that
     * may quit it; an older PC decides when it is asked.
     */
    public boolean canQuitGame() {
        return hasPermission(PERMISSION_LAUNCH) && caps.gameQuitTarget().canQuit();
    }

    /** Whether the PC says that what it runs is its desktop: quitting it only ends the session. */
    public boolean runsDesktop() {
        return hasRunningGame() && caps.gameQuitTarget().isDesktop();
    }

    public boolean canReadClipboard() {
        return permission != -1 && hasPermission(PERMISSION_CLIPBOARD_READ) &&
                hasPermission(PERMISSION_VIEW | PERMISSION_LAUNCH);
    }

    public boolean canWriteClipboard() {
        return permission != -1 && hasPermission(PERMISSION_CLIPBOARD_SET) &&
                hasPermission(PERMISSION_VIEW | PERMISSION_LAUNCH);
    }

    public boolean canRunServerCommand(int index) {
        return index >= 0 && index < Math.min(serverCommands.size(), 256) &&
                hasPermission(PERMISSION_SERVER_COMMAND);
    }

    public byte[] serverCommandPayload(int index) {
        if (!canRunServerCommand(index)) {
            throw new IllegalArgumentException("Server command unavailable or permission denied");
        }
        // Hosts with one-byte server commands accept a single index byte; Apollo/Artemis uses three trailing zero bytes.
        return caps.oneByteServerCommands() ? new byte[] {(byte) index} :
                new byte[] {(byte) index, 0, 0, 0};
    }

    public ComputerDetails() {
        // Use defaults
        state = State.UNKNOWN;
    }

    public ComputerDetails(ComputerDetails details) {
        // Copy details from the other computer
        this.pinnedAddress = details.pinnedAddress;
        update(details);
        this.alias = details.alias;
        this.typedWithoutPort = details.typedWithoutPort;
    }

    /** The PC's known addresses without repeats, in the automatic pick's order: local, manual, remote, IPv6. */
    public List<AddressTuple> knownAddresses() {
        List<AddressTuple> known = new ArrayList<>();
        for (AddressTuple address : new AddressTuple[] {localAddress, manualAddress, remoteAddress, ipv6Address}) {
            if (address != null && !known.contains(address)) {
                known.add(address);
            }
        }
        return known;
    }

    /** The addresses a poll tries: only the pinned one while the user pinned it, else every known one in order. */
    public List<AddressTuple> pollAddresses() {
        if (pinnedAddress != null) {
            List<AddressTuple> pinned = new ArrayList<>();
            pinned.add(pinnedAddress);
            return pinned;
        }
        return knownAddresses();
    }

    /** What this device calls the PC: the name the user gave it, else the PC's own. */
    public String displayName() {
        return alias != null && !alias.isEmpty() ? alias : name;
    }

    public void update(ComputerDetails details) {
        this.state = details.state;
        this.internetPath = details.internetPath;
        this.unreachable = details.unreachable;
        this.internetKey = details.internetKey;
        this.privateNetworkHint = details.privateNetworkHint;
        this.ownWay = details.ownWay;
        this.fromAway = details.fromAway;
        this.awayAdvice = details.awayAdvice;
        this.anotherCertificate = details.anotherCertificate;
        this.name = details.name;
        this.uuid = details.uuid;
        this.serverId = details.serverId;
        if (details.activeAddress != null) {
            this.activeAddress = details.activeAddress;
        }
        // A pinned PC keeps its address whatever answered (an mDNS rediscovery, another poll).
        if (pinnedAddress != null) {
            this.activeAddress = pinnedAddress;
        }
        // We can get IPv4 loopback addresses with GS IPv6 Forwarder
        if (details.localAddress != null && !details.localAddress.address.startsWith("127.")) {
            this.localAddress = details.localAddress;
        }
        if (details.remoteAddress != null) {
            this.remoteAddress = details.remoteAddress;
        }
        else if (this.remoteAddress != null && details.externalPort != 0) {
            // If we have a remote address already (perhaps via STUN) but our updated details
            // don't have a new one (because GFE doesn't send one), propagate the external
            // port to the current remote address. We may have tried to guess it previously.
            this.remoteAddress = new AddressTuple(this.remoteAddress.address, details.externalPort);
        }
        if (details.manualAddress != null) {
            this.manualAddress = details.manualAddress;
        }
        if (details.ipv6Address != null) {
            this.ipv6Address = details.ipv6Address;
        }
        if (details.macAddress != null && !details.macAddress.equals("00:00:00:00:00:00")) {
            this.macAddress = details.macAddress;
        }
        if (details.serverCert != null) {
            this.serverCert = details.serverCert;
        }
        this.externalPort = details.externalPort;
        this.httpsPort = details.httpsPort;
        this.pairState = details.pairState;
        this.runningGameId = details.runningGameId;
        this.sessionIdle = details.sessionIdle;
        this.runningGameUuid = details.runningGameUuid;
        this.nvidiaServer = details.nvidiaServer;
        this.rawAppList = details.rawAppList;
        this.permission = details.permission;
        // Details that never reached the host (mDNS, a manual address) keep what is known.
        if (details.caps.isKnown() || !this.caps.isKnown()) {
            this.caps = details.caps;
        }
        this.encoderBitrateSupported = details.encoderBitrateSupported;
        this.encoderBitrateKbps = details.encoderBitrateKbps;
        this.initialEncoderBitrateKbps = details.initialEncoderBitrateKbps;
        this.serverCommands = new ArrayList<>(details.serverCommands);
        this.frameLimiterEnabled = details.frameLimiterEnabled;
        this.virtualDisplayFrameLimiterEnabled = details.virtualDisplayFrameLimiterEnabled;
        this.frameLimiterFpsLimitMilliHz = details.frameLimiterFpsLimitMilliHz;
        this.pyroWaveHostLinkMbps = details.pyroWaveHostLinkMbps;
        this.pyroWaveBandwidthProbeBytes = details.pyroWaveBandwidthProbeBytes;
        this.pyroWaveBurstProbe = details.pyroWaveBurstProbe;
        this.pyroWaveCriticalFecPercentage = details.pyroWaveCriticalFecPercentage;
        this.pyroWaveMinParityShards = details.pyroWaveMinParityShards;
        this.packed444Modes = details.packed444Modes;
        this.hostPlatform = details.hostPlatform;
        this.hostLastFailure = details.hostLastFailure;
    }

    /**
     * Every field's value as it is now, for telling whether a poll brought news: two PCs are the same while
     * {@code Arrays.deepEquals} says so of these. A screen that redraws only on news misses a field left out
     * here, so a new field goes in too; ComputerDetailsFieldsTest fails until it does.
     */
    public Object[] fields() {
        return new Object[] {
                uuid, serverId, name, alias, localAddress, remoteAddress, manualAddress, ipv6Address, pinnedAddress,
                macAddress, serverCert, state, activeAddress, httpsPort, externalPort, pairState, runningGameId,
                sessionIdle, runningGameUuid, rawAppList, nvidiaServer, permission, caps, encoderBitrateSupported,
                encoderBitrateKbps, initialEncoderBitrateKbps, new ArrayList<>(serverCommands), frameLimiterEnabled,
                virtualDisplayFrameLimiterEnabled, frameLimiterFpsLimitMilliHz, pyroWaveHostLinkMbps,
                pyroWaveBandwidthProbeBytes, pyroWaveBurstProbe, pyroWaveCriticalFecPercentage,
                pyroWaveMinParityShards, packed444Modes, hostPlatform, hostLastFailure, internetPath, unreachable,
                anotherCertificate, internetKey, privateNetworkHint, ownWay, fromAway, awayAdvice, typedWithoutPort,
        };
    }

    private static void appendIfKnown(StringBuilder str, String label, Object value) {
        if (value != null) {
            str.append(label).append(value).append("\n");
        }
    }

    @Override
    public String toString() {
        StringBuilder str = new StringBuilder();
        str.append("Name: ").append(name).append("\n");
        str.append("State: ").append(state).append("\n");
        str.append("Active Address: ").append(activeAddress).append("\n");
        str.append("UUID: ").append(uuid).append("\n");
        // Skip addresses the host never reported instead of printing "null"
        appendIfKnown(str, "Local Address: ", localAddress);
        appendIfKnown(str, "Remote Address: ", remoteAddress);
        appendIfKnown(str, "IPv6 Address: ", ipv6Address);
        appendIfKnown(str, "Manual Address: ", manualAddress);
        appendIfKnown(str, "MAC Address: ", macAddress);
        str.append("Pair State: ").append(pairState).append("\n");
        str.append("Running Game ID: ").append(runningGameId).append("\n");
        str.append("HTTPS Port: ").append(httpsPort).append("\n");
        str.append("Host: ").append(caps).append("\n");
        str.append("Permissions: ").append(permission == -1 ? "Not advertised" : "0x" + Long.toHexString(permission)).append("\n");
        if (permission != -1) {
            str.append("List applications: ").append(hasPermission(PERMISSION_LIST)).append("\n");
            str.append("View streams: ").append(hasPermission(PERMISSION_VIEW | PERMISSION_LAUNCH)).append("\n");
            str.append("Launch/quit applications: ").append(hasPermission(PERMISSION_LAUNCH)).append("\n");
            str.append("Controller / touch / pen / mouse / keyboard: ");
            for (int bit = 8; bit <= 12; bit++) {
                str.append(hasPermission(1 << bit)).append(bit == 12 ? "\n" : " / ");
            }
            str.append("Clipboard send/read: ").append(canWriteClipboard()).append(" / ").append(canReadClipboard()).append("\n");
            str.append("Server commands: ").append(hasPermission(PERMISSION_SERVER_COMMAND)).append("\n");
        }
        return str.toString();
    }
}
