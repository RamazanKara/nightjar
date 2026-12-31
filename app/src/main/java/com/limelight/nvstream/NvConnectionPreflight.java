/**
 * Host preflight, two-step codec/HDR/SharpColor format negotiation, jumbo/link sizing,
 * and native stream bridge start for {@link NvConnection}, calling {@link NightjarSessionJni}.
 */
package com.limelight.nvstream;

import android.content.Context;
import android.net.ConnectivityManager;
import android.net.IpPrefix;
import android.net.LinkProperties;
import android.net.Network;
import android.net.NetworkCapabilities;
import android.net.RouteInfo;
import android.os.Build;

import com.limelight.BuildConfig;
import com.limelight.LimeLog;
import com.limelight.R;
import com.limelight.binding.audio.AndroidAudioRenderer;
import com.limelight.binding.audio.AudioPassthrough;
import com.limelight.binding.audio.SpatialSound;
import com.limelight.binding.audio.Surround714;
import com.limelight.binding.video.PyroWaveDecoderRenderer;
import com.limelight.computers.HostNotices;
import com.limelight.computers.HostPackedModes;
import com.limelight.computers.InternetPlay;
import com.limelight.nativeapi.KnownCapabilities;
import com.limelight.nativeapi.NativeApiClient;
import com.limelight.nativeapi.NativeApiException;
import com.limelight.nativeapi.NativeGuests;
import com.limelight.nvstream.av.audio.AudioRenderer;
import com.limelight.nvstream.av.video.VideoDecoderRenderer;
import com.limelight.nvstream.http.ComputerDetails;
import com.limelight.nvstream.http.FecChoice;
import com.limelight.nvstream.http.HostCapabilities;
import com.limelight.nvstream.http.HostHttpResponseException;
import com.limelight.nvstream.http.NvApp;
import com.limelight.nvstream.http.NvHTTP;
import com.limelight.nvstream.http.PairingManager;
import com.limelight.nvstream.jni.CurtainBridge;
import com.limelight.nvstream.jni.MoonBridge;
import com.limelight.nvstream.jni.NightjarPolicyJni;
import com.limelight.nvstream.jni.NightjarSessionJni;
import com.limelight.preferences.HostDisplayChoice;
import com.limelight.preferences.PreferenceConfiguration;
import com.limelight.utils.NetworkGrace;
import com.limelight.utils.PyroWavePaceStore;
import com.limelight.utils.RecentStreams;
import com.limelight.utils.WiredLink;

import org.json.JSONArray;
import org.json.JSONException;
import org.json.JSONObject;
import org.xmlpull.v1.XmlPullParserException;

import java.io.IOException;
import java.net.InetAddress;
import java.net.InetSocketAddress;
import java.net.Socket;
import java.nio.ByteBuffer;
import java.nio.ByteOrder;

import javax.net.ssl.SSLException;

final class NvConnectionPreflight {
    private NvConnectionPreflight() {}

    interface AddressLookup {
        InetAddress[] resolveAll(String host) throws java.net.UnknownHostException;
        boolean probeReachable(InetAddress addr, int port, int timeoutMs);
    }

    private static final AddressLookup DEFAULT_ADDRESS_LOOKUP = new AddressLookup() {
        @Override
        public InetAddress[] resolveAll(String host) throws java.net.UnknownHostException {
            return InetAddress.getAllByName(host);
        }

        @Override
        public boolean probeReachable(InetAddress addr, int port, int timeoutMs) {
            try (Socket s = new Socket()) {
                s.setSoLinger(true, 0);
                s.connect(new InetSocketAddress(addr, port), timeoutMs);
                return true;
            } catch (IOException e) {
                e.printStackTrace();
                return false;
            }
        }
    };

    static InetAddress resolveServerAddress(ConnectionContext context) throws IOException {
        return resolveServerAddress(context, DEFAULT_ADDRESS_LOOKUP);
    }

    static InetAddress resolveServerAddress(ConnectionContext context, AddressLookup lookup) throws IOException {
        InetAddress[] addrs = lookup.resolveAll(context.serverAddress.address);
        if (addrs.length == 1) {
            return addrs[0];
        }
        for (InetAddress addr : addrs) {
            if (lookup.probeReachable(addr, context.serverAddress.port, 1000)) {
                return addr;
            }
        }
        if (addrs.length > 0) return addrs[0];
        throw new IOException("No addresses found for " + context.serverAddress);
    }

    /** Whether the active (default-route) network is a VPN, as detection sees it. */
    private static boolean activeNetworkIsVpn(Context appContext) {
        ConnectivityManager connMgr =
                (ConnectivityManager) appContext.getSystemService(Context.CONNECTIVITY_SERVICE);
        if (connMgr == null) {
            return false;
        }
        Network activeNetwork = connMgr.getActiveNetwork();
        if (activeNetwork == null) {
            return false;
        }
        NetworkCapabilities netCaps = connMgr.getNetworkCapabilities(activeNetwork);
        return netCaps != null && netCaps.hasTransport(NetworkCapabilities.TRANSPORT_VPN);
    }

    private static int detectServerConnectionType(Context appContext, ConnectionContext context) {
        if (context.serverAddress != null && InternetPlay.isTunnelAddress(context.serverAddress.address)) {
            return StreamConfiguration.STREAM_CFG_REMOTE;
        }
        ConnectivityManager connMgr =
                (ConnectivityManager) appContext.getSystemService(Context.CONNECTIVITY_SERVICE);
        Network activeNetwork = connMgr.getActiveNetwork();
        if (activeNetwork != null) {
            NetworkCapabilities netCaps = connMgr.getNetworkCapabilities(activeNetwork);
            // An active VPN captures the default route (its underlying network may
            // still hold a gateway-less route to the host). Never claim LOCAL from a
            // second network's on-link route while the VPN is the active/default
            // network: AUTO lets the connection itself settle local vs remote, and
            // local/jumbo assumptions must not be applied to tunnel traffic.
            if (netCaps != null && netCaps.hasTransport(NetworkCapabilities.TRANSPORT_VPN)) {
                return StreamConfiguration.STREAM_CFG_AUTO;
            }
            if (netCaps != null && (!netCaps.hasCapability(NetworkCapabilities.NET_CAPABILITY_NOT_VPN)
                    || netCaps.hasTransport(NetworkCapabilities.TRANSPORT_CELLULAR))) {
                return StreamConfiguration.STREAM_CFG_REMOTE;
            }
        }
        InetAddress serverAddress;
        try {
            serverAddress = resolveServerAddress(context);
        } catch (IOException e) {
            e.printStackTrace();
            return StreamConfiguration.STREAM_CFG_AUTO;
        }
        // The active network first, as before: a NAT64 prefix there means the
        // host is reached synthesized, never on-link.
        if (activeNetwork != null) {
            LinkProperties linkProperties = connMgr.getLinkProperties(activeNetwork);
            if (linkProperties != null && Build.VERSION.SDK_INT >= Build.VERSION_CODES.R) {
                IpPrefix nat64Prefix = linkProperties.getNat64Prefix();
                if (nat64Prefix != null && nat64Prefix.contains(serverAddress)) {
                    return StreamConfiguration.STREAM_CFG_REMOTE;
                }
            }
        }
        // Then every network, not only the active one (as WiredLink walks
        // them): a host on-link over a second interface — a wired dock beside
        // Wi-Fi, a local tether — is local even when the default route (and
        // so the checks above) went the other way. An active VPN already
        // returned AUTO above, and VPN/cellular networks are skipped here,
        // so a tunnel's gateway-less routes never claim local.
        for (Network network : connMgr.getAllNetworks()) {
            NetworkCapabilities caps = connMgr.getNetworkCapabilities(network);
            if (caps == null || caps.hasTransport(NetworkCapabilities.TRANSPORT_VPN)
                    || !caps.hasCapability(NetworkCapabilities.NET_CAPABILITY_NOT_VPN)
                    || caps.hasTransport(NetworkCapabilities.TRANSPORT_CELLULAR)) {
                continue;
            }
            LinkProperties properties = connMgr.getLinkProperties(network);
            if (properties != null && hasGatewaylessRoute(properties, serverAddress)) {
                return StreamConfiguration.STREAM_CFG_LOCAL;
            }
        }
        return StreamConfiguration.STREAM_CFG_AUTO;
    }

    /** Whether `properties` reaches `serverAddress` with no gateway: on-link. */
    private static boolean hasGatewaylessRoute(LinkProperties properties, InetAddress serverAddress) {
        for (RouteInfo route : properties.getRoutes()) {
            if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.TIRAMISU
                    && route.getType() != RouteInfo.RTN_UNICAST) {
                continue;
            }
            if (route.matches(serverAddress)) {
                if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.Q) {
                    if (!route.hasGateway()) return true;
                } else {
                    InetAddress gw = route.getGateway();
                    if (gw == null || gw.isAnyLocalAddress()) return true;
                }
            }
        }
        return false;
    }

    private static void applyNegotiationNotices(Context appContext, ConnectionContext context,
            ComputerDetails details, VideoDecoderRenderer renderer, JSONArray notices, String packedHdrDrop) {
        for (int i = 0; i < notices.length(); i++) {
            String tag = notices.optString(i, "");
            switch (tag) {
                case "sdr10_given_way_to_packed":
                    LimeLog.warning("10-bit SDR not used: packed full chroma takes precedence");
                    if (HostNotices.claim(appContext, details.uuid, HostNotices.Notice.SDR10_UNAVAILABLE)) {
                        context.connListener.displayTransientMessage(appContext.getString(
                                R.string.stream_sdr10_unavailable, appContext.getString(R.string.stream_sdr10_reason_packed)));
                    }
                    break;
                case "packed_unavailable_from_host":
                case "packed_unavailable_from_device":
                    if (HostNotices.claim(appContext, details.uuid, HostNotices.Notice.PACKED_UNAVAILABLE)) {
                        context.connListener.displayTransientMessage(appContext.getString(
                                "packed_unavailable_from_host".equals(tag)
                                        ? R.string.sharp_color_unavailable_pc : R.string.sharp_color_unavailable_device));
                    }
                    break;
                case "packed_available":
                    HostNotices.reset(appContext, details.uuid, HostNotices.Notice.PACKED_UNAVAILABLE);
                    break;
                case "pyrowave_hdr_lost":
                    int reason = renderer.pyroWaveHdrFailureReason();
                    LimeLog.warning("PyroWave HDR unavailable, streaming "
                            + Integer.toHexString(context.negotiatedVideoFormats)
                            + (reason != 0 ? ": " + appContext.getString(reason) : ""));
                    // GameOverlays names the active codec once the first picture arrives.
                    break;
                case "pyrowave_hdr_accepted":
                    HostNotices.reset(appContext, details.uuid, HostNotices.Notice.PYROWAVE_HDR_UNAVAILABLE);
                    break;
                case "sdr10_given_way_to_yuv444":
                    if (packedHdrDrop != null) break;
                    LimeLog.warning("10-bit SDR not used: native 4:4:4 takes precedence");
                    if (HostNotices.claim(appContext, details.uuid, HostNotices.Notice.SDR10_UNAVAILABLE)) {
                        context.connListener.displayTransientMessage(appContext.getString(
                                R.string.stream_sdr10_unavailable, appContext.getString(R.string.stream_sdr10_reason_yuv444)));
                    }
                    break;
                case "sdr10_not_accepted":
                    if (packedHdrDrop != null) break;
                    HostNotices.reset(appContext, details.uuid, HostNotices.Notice.SDR10_UNAVAILABLE);
                    LimeLog.warning("10-bit SDR offered, but this PC streams 8-bit");
                    if (HostNotices.claim(appContext, details.uuid, HostNotices.Notice.SDR10_NOT_ACCEPTED)) {
                        context.connListener.displayTransientMessage(appContext.getString(R.string.startup_sdr10_not_accepted));
                    }
                    break;
                case "sdr10_accepted":
                    if (packedHdrDrop != null) break;
                    HostNotices.reset(appContext, details.uuid, HostNotices.Notice.SDR10_UNAVAILABLE);
                    HostNotices.reset(appContext, details.uuid, HostNotices.Notice.SDR10_NOT_ACCEPTED);
                    break;
                case "hdr_unavailable":
                    if (packedHdrDrop != null) break;
                    if (HostNotices.claim(appContext, details.uuid, HostNotices.Notice.HDR_UNAVAILABLE)) {
                        context.connListener.displayTransientMessage(appContext.getString(R.string.startup_hdr_unavailable));
                    }
                    break;
                case "hdr_accepted":
                    if (packedHdrDrop != null) break;
                    HostNotices.reset(appContext, details.uuid, HostNotices.Notice.HDR_UNAVAILABLE);
                    if (!context.streamConfig.isPacked444()) {
                        HostNotices.reset(appContext, details.uuid, HostNotices.Notice.PACKED_HDR_UNAVAILABLE);
                    }
                    break;
                default:
                    break;
            }
        }
    }

    private static void negotiateMediaFormats(
            NvConnection conn, ComputerDetails details, VideoDecoderRenderer renderer) {
        Context appContext = conn.appContext;
        ConnectionContext context = conn.context;
        boolean sharpColor = context.streamConfig.isSharpColor();
        boolean sdr10 = context.streamConfig.isSdr10Bit();
        boolean packedEngine = context.streamConfig.isPacked444();
        int hostPacked = -1;
        boolean refusedBefore = false;
        if (packedEngine) {
            if (sharpColor) {
                HostPackedModes.renew(appContext, details.uuid,
                        HostPackedModes.stamp(BuildConfig.VERSION_NAME, details.caps.hostVersion()));
                refusedBefore = HostPackedModes.refused(appContext, details.uuid);
            }
            hostPacked = NvConnection.hostPackedModesBeforeLaunch(appContext, details);
            renderer.setHostPacked444Modes(hostPacked);
        }
        renderer.setStreamFrameRateMilliHz(NvHTTP.getStreamFrameRateMilliHz(context));
        renderer.setHostCodecModeSupport(context.serverCodecModeSupport);

        NightjarSessionJni.NegotiationCallback cb = new NightjarSessionJni.NegotiationCallback() {
            @Override
            public int preparePackedModes(int probeFormats) {
                return renderer.preparePacked444Modes(probeFormats, context.negotiatedWidth,
                        context.negotiatedHeight, context.streamConfig.getRefreshRate());
            }

            @Override
            public int prepareVideoFormats(int commonFormats, int hostScm) {
                return renderer.prepareVideoFormats(commonFormats, context.negotiatedWidth,
                        context.negotiatedHeight, context.streamConfig.getRefreshRate());
            }

            @Override
            public long pickHdrFormat(int hostHdrFormats, int negotiatedFormats, boolean packed444, boolean frameWarp) {
                int hdrFmt = renderer.pickHdrFormat(hostHdrFormats, negotiatedFormats, packed444, frameWarp);
                int adj = renderer.videoFormatsForHdrFormat(hdrFmt, negotiatedFormats);
                return ((long) hdrFmt << 32) | (adj & 0xffffffffL);
            }

            @Override
            public int videoCapabilities(int negotiatedFormats, int hdrFormat) {
                return renderer.getCapabilities(negotiatedFormats, hdrFormat);
            }
        };

        boolean movesPicture = context.streamConfig.movesPicture(
                details.caps.has(HostCapabilities.Feature.FRAME_WARP), details.caps.has(HostCapabilities.Feature.MOTION_COVER));
        String reply = NightjarSessionJni.negotiateTwoStep(
                context.streamConfig.getSupportedVideoFormats(), context.serverCodecModeSupport,
                details.caps.hdrFormats(), movesPicture,
                sharpColor, sdr10, context.streamConfig.isPyroWaveChosen(), packedEngine,
                hostPacked, refusedBefore, cb);
        try {
            JSONObject out = new JSONObject(reply);
            int offeredFormats = out.getInt("offered_formats");
            context.negotiatedVideoFormats = out.getInt("negotiated_formats");
            context.negotiated10Bit = out.getBoolean("negotiated_10bit");
            context.negotiatedHdr = out.getBoolean("negotiated_hdr");
            context.hdrFormat = out.getInt("hdr_format");
            context.videoCapabilities = out.getInt("video_capabilities");
            boolean packed444 = out.getBoolean("packed_444");
            boolean native444 = out.getBoolean("native_444");
            boolean keepSdr10 = out.getBoolean("keep_sdr10");
            if (sharpColor) {
                LimeLog.info("Sharper colored text: " + out.optString("sharp_pick_text", "neither")
                        + " (hostScm=0x" + Integer.toHexString(context.serverCodecModeSupport)
                        + ", decodable=0x" + Integer.toHexString(out.optInt("sharp_decodable", 0)) + ")");
                renderer.setPacked444(packed444);
                renderer.setNative444(native444);
                renderer.setWithout444(out.isNull("without_444") ? null : out.getString("without_444"));
                context.streamConfig.applySharpColor(packed444, offeredFormats, keepSdr10);
            }
            String packedHdrDrop = renderer.packedHdrDropReason();
            conn.packedHdrDropAtLaunch = packedHdrDrop;
            if (packedHdrDrop != null) {
                NvConnection.announcePackedHdrDrop(appContext, details.uuid, context.connListener, packedHdrDrop);
            }
            JSONArray notices = out.optJSONArray("notices");
            if (notices != null) {
                applyNegotiationNotices(appContext, context, details, renderer, notices, packedHdrDrop);
            }
        } catch (JSONException e) {
            LimeLog.severe("Malformed media negotiation reply: " + e.getMessage());
            throw new IllegalStateException("Malformed media negotiation reply", e);
        }
    }

    /** The stream's own client for its PC, which {@link NvConnection#stop} cancels. `ahead`: before the start. */
    static NvHTTP openHost(NvConnection conn, boolean ahead) throws IOException {
        ConnectionContext context = conn.context;
        NvHTTP h = new NvHTTP(context.serverAddress, context.httpsPort, conn.uniqueId,
                context.serverCert, conn.cryptoProvider);
        h.expectPairedHost(context.streamConfig.hostKey, context.streamConfig.serverId);
        synchronized (conn) {
            // One asked for ahead that comes late never replaces the start's own.
            if (!ahead || conn.http == null) conn.http = h;
            if (conn.stopRequested) h.cancelPendingRequests();
        }
        return h;
    }

    // Only the PC's native listing says whether it renders for headphones; no screen has read it before a cold start.
    private static void readAudioOffer(NvConnection conn, ComputerDetails details) {
        if (KnownCapabilities.of(details.uuid) != null || !details.caps.has(HostCapabilities.Feature.NATIVE_API)) return;
        NativeApiClient client = NvConnectionActions.nativeClient(conn);
        if (client == null) return;
        try {
            client.capabilities();
            details.caps = details.caps.withNativeCapabilities(KnownCapabilities.of(details.uuid));
            conn.context.hostCaps = details.caps;
            conn.context.streamConfig.getApp().setHostCapabilities(details.caps);
        } catch (NativeApiException | JSONException e) {
            LimeLog.warning("Spatial sound: the PC's sound settings could not be read: " + e.getMessage());
        }
    }

    /**
     * The text of a reconnect that ends before it asks the PC to resume, or 0: the PC says
     * ({@code RustHostLastFailure}) that the player or the game ended this guest's place while the
     * connection was lost. A person who presses may ask to join again, as the PC's settings say.
     */
    static int guestStaysOut(StreamConfiguration config, String hostLastFailure) {
        return config.isAutomaticReconnect() && NativeGuests.ended(hostLastFailure)
                ? NativeGuests.noticeText(hostLastFailure) : 0;
    }

    static boolean startApp(NvConnection conn, VideoDecoderRenderer renderer)
            throws XmlPullParserException, IOException, InterruptedException {
        Context appContext = conn.appContext;
        ConnectionContext context = conn.context;
        NightjarSessionJni.beginLaunchTiming();
        NvConnectionPrefetch.Answer asked = conn.takePrefetched();
        NvHTTP h = asked != null ? asked.http : openHost(conn, false);
        String serverInfo = asked != null ? asked.serverInfo : h.getServerInfo(true);
        context.serverAppVersion = h.getServerVersion(serverInfo);
        if (context.serverAppVersion == null) {
            conn.reportStartupFailure(R.string.startup_invalid_host);
            return false;
        }
        ComputerDetails details = h.getComputerDetails(serverInfo);
        String knownNative = KnownCapabilities.of(details.uuid);
        if (knownNative != null && details.caps != null) {
            try {
                details.caps = details.caps.withNativeCapabilities(knownNative);
            } catch (JSONException ignored) {
                // Keep serverinfo capabilities intact if cached native JSON is stale/malformed.
            }
        }
        conn.hostDetails = details;
        context.isNvidiaServerSoftware = details.nvidiaServer;
        context.hostCaps = details.caps;
        LimeLog.info("Host: " + details.caps);
        context.streamConfig.getApp().setHostCapabilities(details.caps);
        context.streamConfig.setHostAudioConfiguration(
                Surround714.forHost(context.streamConfig.getAudioConfiguration(), details.caps));
        if (context.streamConfig.getSpatialSound() && context.streamConfig.getApp().getRole() == NvApp.Role.STREAM) {
            readAudioOffer(conn, details);
            context.spatialSound = new SpatialSound(appContext, context.streamConfig.getAudioOutputDevice(),
                    context.streamConfig.getSoundAsMedia());
            context.streamConfig.setHostAudioConfiguration(
                    context.spatialSound.plan(context.streamConfig.getAudioConfiguration(), details.caps));
        }
        if (conn.canSendControllerInput()
                && details.caps.has(HostCapabilities.Feature.CONTROLLER_PREPARATION)
                && conn.controllerPreparation != null) {
            context.preparedControllers = conn.controllerPreparation.get();
        }
        context.hostDisplay = context.streamConfig.getHostDisplay() != null
                ? context.streamConfig.getHostDisplay() : HostDisplayChoice.load(appContext, details.uuid);
        NvApp.Role role = context.streamConfig.getApp().getRole();
        boolean virtualDisplay = details.caps.has(HostCapabilities.Feature.VIRTUAL_DISPLAY);
        if (virtualDisplay) {
            HostNotices.reset(appContext, details.uuid, HostNotices.Notice.VIRTUAL_DISPLAY_UNAVAILABLE);
        } else if (NvHTTP.wantsVirtualDisplay(context, role)
                && HostNotices.claim(appContext, details.uuid, HostNotices.Notice.VIRTUAL_DISPLAY_UNAVAILABLE)) {
            context.connListener.displayTransientMessage(appContext.getString(R.string.startup_virtual_display_unavailable));
        }
        if (h.getPairState(serverInfo) != PairingManager.PairState.PAIRED) {
            conn.reportStartupFailure(R.string.startup_not_paired);
            return false;
        }
        int stayOut = guestStaysOut(context.streamConfig, details.hostLastFailure);
        if (stayOut != 0) {
            conn.reportStartupFailure(stayOut);
            return false;
        }
        NvApp app = context.streamConfig.getApp();
        NvApp currentApp = null;
        context.launchByUuidOnly = false;
        boolean join = context.streamConfig.isJoinRunning();
        if (!join && context.streamConfig.isResumeOnly()
                && (app.getControl() != NvApp.Control.NONE
                        || !app.matchesRunningApp(details.runningGameId, details.runningGameUuid))) {
            String movedTo = NvConnectionActions.readStreamMovedTo(conn, false);
            if (movedTo != null) {
                context.connListener.displayMessage(NvConnection.movedMessage(appContext, movedTo));
                context.connListener.streamMoved(movedTo);
                return false;
            }
            if (details.runningGameId == 0 && context.streamConfig.isIdleSessionEndAllowed()
                    && NvConnectionActions.hasEndedSession(conn, h)) {
                throw new NvConnection.SessionEndedException();
            }
            conn.reportStartupFailure(R.string.stream_recovery_session_changed);
            return false;
        }
        // A shortcut can outlive the host's numbering. Verify after wake, before the launch
        // planner can resume, cancel or replace anything. PC-only shortcuts have no saved game.
        String shortcutTitle = context.streamConfig.shortcutTitle;
        boolean shortcut = !join && shortcutTitle != null;
        if (shortcut && !details.hasPermission(ComputerDetails.PERMISSION_LAUNCH)) {
            conn.reportStartupFailure(R.string.host_launch_permission_denied);
            return false;
        }
        // A launcher entry someone wrote by hand may hold nothing but the number: that starts as it is.
        boolean numberOnly = shortcut && app.isInitialized() && shortcutTitle.trim().isEmpty();
        if (shortcut && app.getAppUuid().isEmpty() && !numberOnly) {
            currentApp = details.hasPermission(ComputerDetails.PERMISSION_LIST) ? h.getAppById(app.getAppId()) : null;
            if (currentApp == null || currentApp.getAppId() != app.getAppId() || shortcutTitle.trim().isEmpty()
                    || !shortcutTitle.equals(currentApp.getAppName())) {
                conn.reportStartupFailure(R.string.startup_app_missing);
                return false;
            }
            app.setAppUuid(currentApp.getAppUuid());
            app.setMonitorResume(currentApp.getRole() == NvApp.Role.REMOTE_MONITOR);
        } else if (!join && !app.getAppUuid().isEmpty()) {
            if (details.runningGameId != 0 && app.matchesRunningApp(details.runningGameId, details.runningGameUuid)
                    && (!shortcut || app.getAppUuid().equals(details.runningGameUuid))) {
                app.setAppId(details.runningGameId);
            } else if (!shortcut && app.isInitialized() && app.getControl() == NvApp.Control.NONE
                    && context.streamConfig.getPauseAndPlay() == null
                    && details.caps.has(HostCapabilities.Feature.LAUNCH_BY_UUID)
                    && details.caps.has(HostCapabilities.Feature.GUEST_LAUNCH)) {
                // A game from our own list already has its UUID. Leave out the old number:
                // the PC might have assigned it to a different game since we opened the list.
                // Pause and Play still needs a current numeric target.
                context.launchByUuidOnly = true;
            } else {
                currentApp = details.hasPermission(ComputerDetails.PERMISSION_LIST) ? h.getAppByUuid(app.getAppUuid()) : null;
                if (currentApp != null) {
                    app.setAppId(currentApp.getAppId());
                    app.setMonitorResume(currentApp.getRole() == NvApp.Role.REMOTE_MONITOR);
                } else if (details.caps.has(HostCapabilities.Feature.LAUNCH_BY_UUID)) {
                    app.setAppId(0);
                } else if (shortcut) {
                    conn.reportStartupFailure(R.string.startup_app_missing);
                    return false;
                }
            }
        }
        if (!app.isInitialized()) {
            currentApp = h.getAppByName(app.getAppName());
            if (currentApp == null) {
                conn.reportStartupFailure(R.string.startup_app_missing);
                return false;
            }
            app.setAppId(currentApp.getAppId());
            app.setAppUuid(currentApp.getAppUuid());
            app.setMonitorResume(currentApp.getRole() == NvApp.Role.REMOTE_MONITOR);
        }
        if (app.getControl() == NvApp.Control.RESUME) {
            if (currentApp == null) {
                currentApp = app.getAppUuid().isEmpty() ? h.getAppById(app.getAppId()) : h.getAppByUuid(app.getAppUuid());
            }
            if (currentApp == null) {
                conn.reportStartupFailure(R.string.startup_resume_missing);
                return false;
            }
            app.setMonitorResume(currentApp.getRole() == NvApp.Role.REMOTE_MONITOR);
        }

        context.serverCodecModeSupport =
                details.caps.trustedCodecModeSupport((int) h.getServerCodecModeSupport(serverInfo));
        if (app.isSmallStreamInputOnly()) {
            context.negotiatedWidth = context.streamConfig.getWidth();
            context.negotiatedHeight = context.streamConfig.getHeight();
            context.negotiatedVideoFormats = MoonBridge.VIDEO_FORMAT_H264;
        } else if (app.getRole() == NvApp.Role.INPUT_ONLY || app.isControlAction()) {
            context.negotiatedWidth = 1280;
            context.negotiatedHeight = 720;
            context.negotiatedVideoFormats = MoonBridge.VIDEO_FORMAT_H264;
        } else {
            if ((context.streamConfig.getWidth() > 4096 || context.streamConfig.getHeight() > 4096)
                    && (h.getServerCodecModeSupport(serverInfo) & 0x200) == 0 && context.isNvidiaServerSoftware) {
                conn.reportStartupFailure(R.string.startup_host_resolution_unsupported);
                return false;
            } else if ((context.streamConfig.getWidth() > 4096 || context.streamConfig.getHeight() > 4096)
                    && (context.streamConfig.getSupportedVideoFormats() & ~MoonBridge.VIDEO_FORMAT_MASK_H264) == 0) {
                conn.reportStartupFailure(R.string.startup_device_resolution_unsupported);
                return false;
            } else {
                context.negotiatedWidth = context.streamConfig.getWidth();
                context.negotiatedHeight = context.streamConfig.getHeight();
            }
            negotiateMediaFormats(conn, details, renderer);
        }

        context.linkHints = WiredLink.hintsToward(appContext, context.serverAddress.address);
        RecentStreams.noteLink(context.linkHints);
        context.startBitrateKbps = NvConnection.pyroWaveStartKbps(context, context.linkHints.mbps);
        if ((context.negotiatedVideoFormats & MoonBridge.VIDEO_FORMAT_MASK_PYROWAVE) != 0) {
            int[] notice = NightjarSessionJni.pyroWaveLinkNotice(
                    context.negotiatedVideoFormats, context.negotiatedWidth, context.negotiatedHeight,
                    context.streamConfig.getRefreshRate(), context.linkHints.mbps,
                    context.streamConfig.getBitrate(), context.streamConfig.isAutomaticBitrate());
            StringBuilder pyrowaveNotices = new StringBuilder();
            if (notice != null && notice.length >= 2) {
                pyrowaveNotices.append(appContext.getString(R.string.pyrowave_link_notice,
                        context.negotiatedWidth, context.negotiatedHeight,
                        context.streamConfig.getRefreshRate(), (notice[0] + 999) / 1000, (notice[1] + 999) / 1000));
            }
            int minimum = PyroWaveBitrateFloor.minimumKbps(
                    context.negotiatedWidth, context.negotiatedHeight, context.streamConfig.getRefreshRate());
            if (context.startBitrateKbps < minimum) {
                if (pyrowaveNotices.length() > 0) pyrowaveNotices.append('\n');
                pyrowaveNotices.append(appContext.getString(R.string.summary_bitrate_pyrowave_below_minimum,
                        (minimum + 999) / 1000, context.negotiatedWidth, context.negotiatedHeight,
                        context.streamConfig.getRefreshRate()));
            }
            if (pyrowaveNotices.length() > 0) context.connListener.displayTransientMessage(pyrowaveNotices.toString());
        }

        int rawRemote = context.streamConfig.getRemote();
        context.negotiatedRemoteStreaming = rawRemote == StreamConfiguration.STREAM_CFG_AUTO
                ? detectServerConnectionType(appContext, context) : rawRemote;
        int locationOrd = rawRemote == StreamConfiguration.STREAM_CFG_LOCAL ? 1
                : rawRemote == StreamConfiguration.STREAM_CFG_REMOTE ? 2 : 0;
        boolean vpnOrTunnel = rawRemote == StreamConfiguration.STREAM_CFG_AUTO
                && (context.negotiatedRemoteStreaming == StreamConfiguration.STREAM_CFG_REMOTE
                        || activeNetworkIsVpn(appContext));
        if (vpnOrTunnel) {
            // AUTO over a VPN/tunnel is remote for the engine too: detection may leave it AUTO
            // (a VPN captures the default route), but packet sizing already resolves it remote.
            context.negotiatedRemoteStreaming = StreamConfiguration.STREAM_CFG_REMOTE;
        }
        boolean jumboFrames = PreferenceConfiguration.jumboFrames(appContext);
        NightjarSessionJni.LinkProbe paceProbe = new NightjarSessionJni.LinkProbe() {
            @Override public String probeLinkMbps() { return "{\"error\":{\"kind\":\"cancelled\",\"message\":\"\"}}"; }
            @Override public String probePace(int kbps, int size, int fps, int pace) {
                try {
                    PyroWavePace.Result res = h.probePyroWaveUdp(kbps, size, fps, pace);
                    return new JSONObject().put("ok", new JSONObject()
                            .put("expected", res.expected).put("sent", res.sent).put("received", res.received)
                            .put("sender_ms", res.senderMs).put("loss", res.lossPercent)
                            .put("worst_window_loss", res.worstWindowLossPercent).put("frames", res.frames)
                            .put("damaged_frames", res.damagedFrames).put("excessive_loss_frames", res.excessiveLossFrames)
                            .put("missing_tail_frames", res.missingTailFrames).put("worst_frame_loss", res.worstFrameLossPercent)).toString();
                } catch (Throwable t) {
                    return NvConnectionLaunch.errorEnvelope(t);
                }
            }
        };
        // A resume keeps its packet size only on the network that negotiated it: another path may drop
        // jumbo packets whole.
        Network network = RoamingNetworkWatch.defaultNetwork(appContext);
        context.packetNetwork = network != null ? network.getNetworkHandle() : 0;
        boolean keepsPacketSize = context.streamConfig.isResumeOnly() && context.streamConfig.getResumePacketSize() >= 0
                && context.packetNetwork != 0
                && context.packetNetwork == context.streamConfig.getResumePacketNetwork();
        int[] pktRes = NightjarSessionJni.resolvePacketSizePreflight(
                // The real negotiated locality, not "not remote": AUTO fall-through is no private
                // address, so jumbo probes only on a route detection actually found local/on-link.
                locationOrd, context.negotiatedRemoteStreaming == StreamConfiguration.STREAM_CFG_LOCAL,
                vpnOrTunnel,
                context.hostCaps.maxVideoPacket(), details.supportsPyroWavePaceCalibration(),
                context.streamConfig.getMaxPacketSize(), jumboFrames, keepsPacketSize,
                context.streamConfig.getResumePacketSize(),
                // Where a jumbo test this wired path passed is remembered.
                appContext.getNoBackupFilesDir().getPath(), details.uuid, context.serverAddress.address,
                context.linkHints.wireless ? 0 : context.linkHints.mbps, paceProbe);
        context.negotiatedPacketSize = pktRes != null && pktRes.length >= 1
                ? pktRes[0] : context.streamConfig.getMaxPacketSize();
        String networkMark = com.limelight.tips.TipBook.networkMark(appContext, context.serverAddress.address);
        com.limelight.nvstream.jni.NightjarPolicyJni.packetPath(appContext.getNoBackupFilesDir().getPath(),
                details.uuid, networkMark,
                context.linkHints.mbps, !jumboFrames && !vpnOrTunnel);
        context.jumboFallback = pktRes != null && pktRes.length >= 2 && pktRes[1] != 0;
        context.jumboUntested = pktRes != null && pktRes.length >= 3 && pktRes[2] != 0;

        if (!details.hasPermission(ComputerDetails.PERMISSION_VIEW | ComputerDetails.PERMISSION_LAUNCH)) {
            conn.reportStartupFailure(R.string.startup_permission_denied);
            return false;
        }
        return conn.launchOrResume(h, context, details, app, serverInfo);
    }

    static void runConnection(NvConnection conn, AudioRenderer audioRenderer,
            VideoDecoderRenderer videoDecoderRenderer, NvConnectionListener connectionListener) {
        ConnectionContext context = conn.context;
        Context appContext = conn.appContext;
        context.connListener = connectionListener;
        String appName = context.streamConfig.getApp().getAppName();
        boolean acquired = false;
        boolean started = false;
        try {
            if (conn.stopRequested) return;
            context.videoCapabilities = videoDecoderRenderer.getCapabilities();
            context.connListener.stageStarting(appName);
            boolean waits = NvConnection.anotherConnects();
            if (!NvConnection.acquireConnection()) {
                if (!conn.stopRequested) {
                    conn.reportStartupFailure(R.string.stream_stop_timeout);
                    context.connListener.stageFailed(appName, 0, 0);
                }
                return;
            }
            acquired = true;
            // Asked for before the last stream ended, the PC's state may still name its game.
            if (waits) conn.dropPrefetched();
            if (!startApp(conn, videoDecoderRenderer)) {
                if (!conn.stopRequested && !context.launchActionCompleted) {
                    context.connListener.stageFailed(appName, 0, 0);
                }
                return;
            }
            if (conn.stopRequested) return;
            if (audioRenderer instanceof AndroidAudioRenderer output) output.setSpatialSound(context.spatialSound);
            context.connListener.stageComplete(appName);
            if (!context.launchActionCompleted) {
                boolean pyroWave = (context.negotiatedVideoFormats & MoonBridge.VIDEO_FORMAT_MASK_PYROWAVE) != 0;
                WiredLink.Hints linkHints = context.linkHints;
                int pyroWaveLinkMbps = linkHints.mbps;
                boolean wirelessRoute = linkHints.wireless;
                PreferenceConfiguration hintPrefs = PreferenceConfiguration.readPreferences(appContext);
                // Frame Warp on and a PC whose streaming app is older than this Nightjar's: the stream runs
                // without it and says why, as a renderer that cannot draw it does
                HostCapabilities.Availability frameWarp = conn.hostDetails.caps.availability(HostCapabilities.Feature.FRAME_WARP);
                boolean frameWarpHostTooOld = frameWarp.reason == HostCapabilities.Reason.UPDATE_HOST;
                if (hintPrefs.frameWarp && frameWarpHostTooOld) {
                    context.connListener.displayTransientMessage(appContext.getString(R.string.frame_warp_update_host));
                }
                boolean clientWireless = WiredLink.tellsHostWireless(
                        true, conn.hostDetails.caps.supportsClientWirelessHint(), wirelessRoute);
                int sentLinkMbps = pyroWaveLinkMbps;
                int pyroWavePaceMbps = pyroWave
                        ? PyroWavePaceStore.paceMbpsFor(appContext, conn.hostDetails.uuid, pyroWaveLinkMbps) : 0;
                ByteBuffer ib = ByteBuffer.allocate(16).order(ByteOrder.BIG_ENDIAN);
                ib.putInt(context.riKeyId);

                synchronized (MoonBridge.class) {
                    synchronized (conn) {
                        if (conn.stopRequested) return;
                        conn.nativeStarted = true;
                    }
                    MoonBridge.setupBridge(videoDecoderRenderer, audioRenderer, connectionListener, () -> conn.stopRequested);
                    conn.readMicrophoneSettings(hintPrefs);
                    if (conn.micEnabled && !conn.micPermitted) {
                        LimeLog.warning("Microphone: on in settings but the permission is not granted; not sending");
                    } else if (!conn.micEnabled && NvConnectionAudio.hasMicrophonePermission(appContext)) {
                        LimeLog.info("Microphone: off; Android's permission is granted");
                    }
                    MoonBridge.setNetworkGracePeriodMs(NetworkGrace.nativeMilliseconds(hintPrefs.networkGraceSeconds));
                    MoonBridge.requestPacked444(context.streamConfig.isPacked444());
                    MoonBridge.requestHdrFormat(videoDecoderRenderer.hdrFormatRequest(context.hdrFormat));
                    MoonBridge.requestVideoFec((context.fecChoice != null ? context.fecChoice : FecChoice.HOST).summaryPercentage());
                    MoonBridge.requestPyroWaveEarly(PyroWaveDecoderRenderer.wantsEarlyRecords(
                            pyroWave, conn.hostDetails.caps.has(HostCapabilities.Feature.PYROWAVE_RECORDS),
                            PyroWaveDecoderRenderer.earlyRecordsAllowed()));
                    MoonBridge.requestCodecDirect(true);
                    MoonBridge.requestReceiveDecodePriority(true);
                    MoonBridge.requestReceiveCoalescing(true);
                    MoonBridge.setDecodeQueueBound(15);
                    MoonBridge.requestRoaming(hintPrefs.clientRoaming, hintPrefs.roamingMetered);
                    NvConnectionAudio.Passthrough passthrough = NvConnectionAudio.passthrough(
                            hintPrefs, context.streamConfig.getApp(), audioRenderer,
                            context.streamConfig.getAudioConfiguration().channelCount, hintPrefs.audioPassthroughSpdif
                                    ? channels -> AudioPassthrough.takesSpdif() ? AudioPassthrough.CODEC_AC3 : 0
                                    : AudioPassthrough::playableCodecs);
                    MoonBridge.requestAudioPassthrough(passthrough.codecs());
                    MoonBridge.requestFrameWarp(hintPrefs.frameWarp, frameWarp.isSupported(), frameWarpHostTooOld);
                    MoonBridge.requestMotionCover(context.streamConfig.getMotionCover() &&
                            conn.hostDetails.caps.has(HostCapabilities.Feature.MOTION_COVER));
                    boolean wifiRoute = linkHints != null && linkHints.wifi;
                    MoonBridge.requestGyroButton(hintPrefs.gyroButton);
                    MoonBridge.tellScreenRate(context.streamConfig.getScreenRateX100());
                    MoonBridge.requestWifiKeepAwake(hintPrefs.wifiKeepAwake && wifiRoute
                            && context.streamConfig.getApp().getRole() != NvApp.Role.INPUT_ONLY);
                    MoonBridge.requestControllerSpeaker(hintPrefs.usbDualSenseHaptics && hintPrefs.sendControllers
                            && context.streamConfig.getApp().getRole() != NvApp.Role.REMOTE_MONITOR);
                    // Before the handshake, whose DESCRIBE says whether the host keeps the curtain.
                    CurtainBridge.begin(NvHTTP.asksLaunchCurtain(context));
                    Network streamNetwork = RoamingNetworkWatch.defaultNetwork(appContext);
                    int ret = MoonBridge.startConnection(
                            context.streamAddress != null ? context.streamAddress : context.serverAddress.address,
                            context.serverAppVersion, context.rtspSessionUrl,
                            context.serverCodecModeSupport, context.negotiatedWidth, context.negotiatedHeight,
                            context.streamConfig.getRefreshRate(), context.startBitrateKbps,
                            context.negotiatedPacketSize, context.negotiatedRemoteStreaming,
                            context.streamConfig.getAudioConfiguration().toInt(), context.negotiatedVideoFormats,
                            context.streamConfig.getClientRefreshRateX100(), context.riKey.getEncoded(), ib.array(),
                            context.videoCapabilities, context.streamConfig.getColorSpace(), context.streamConfig.getColorRange(),
                            true, true, conn.hostDetails.caps.nativeFeatures(),
                            context.streamConfig.getApp().getRole() == NvApp.Role.INPUT_ONLY
                                    && !context.streamConfig.getApp().isSmallStreamInputOnly(),
                            context.streamConfig.getApp().getRole() == NvApp.Role.REMOTE_MONITOR,
                            context.streamConfig.getApp().isSpeakersOnly(), conn.micPermitted,
                            hintPrefs.usbDualSenseHaptics
                                    || hintPrefs.waveformRumbleFallback
                                    || com.limelight.binding.input.haptics.UsbWaveformCompanion.hasEligibleKishiAttached(appContext),
                            sentLinkMbps, pyroWavePaceMbps, clientWireless);
                    if (context.streamConfig.isPacked444()) {
                        NvConnection.rememberPackedModes(appContext, conn.hostDetails.uuid, ret,
                                ret == 0 ? MoonBridge.getHostPacked444Modes() : 0);
                    }
                    if (ret != 0) {
                        if (!conn.stopRequested && !MoonBridge.startFailureReported()) {
                            LimeLog.warning("The stream start failed (" + ret + ") without a failed stage");
                            context.connListener.stageFailed(appName, 0, ret);
                        }
                        return;
                    }
                    if (context.streamConfig.isPacked444()) {
                        HostNotices.reset(appContext, conn.hostDetails.uuid, HostNotices.Notice.PACKED_UNAVAILABLE);
                        NvConnection.noticePackedAfterStart(appContext, conn.hostDetails.uuid, context.connListener,
                                context.negotiatedHdr, conn.packedHdrDropAtLaunch, videoDecoderRenderer.packedHdrDropReason());
                    }
                    conn.nativeConnected = true;
                    started = true;
                    if (!conn.stopRequested) {
                        passthrough.afterStart(appContext, context.connListener, audioRenderer,
                                context.streamConfig.getAudioConfiguration().channelCount);
                    }
                    if (context.jumboFallback) {
                        context.connListener.displayTransientMessage(appContext.getString(R.string.jumbo_frames_fallback));
                    }
                    conn.roamingWatch = RoamingNetworkWatch.start(appContext, streamNetwork, context.connListener,
                            () -> conn.networkMoved = true);
                    NvConnectionAudio.startMicrophone(conn, false);
                }
            }
        } catch (InterruptedException e) {
            Thread.currentThread().interrupt();
        } catch (NvConnection.SessionEndedException e) {
            if (!conn.stopRequested) context.connListener.connectionTerminated(MoonBridge.ML_ERROR_GRACEFUL_TERMINATION);
        } catch (NvHTTP.LaunchTimeoutException e) {
            if (!conn.stopRequested) {
                LimeLog.warning("The PC did not answer the start within " + e.seconds + " s");
                context.connListener.displayMessage(appContext.getResources().getQuantityString(R.plurals.startup_launch_timeout, e.seconds, e.seconds));
                context.connListener.stageFailed(appName, 0, 0);
            }
        } catch (NvHTTP.NotPairedException e) {
            if (!conn.stopRequested) {
                LimeLog.warning(e.getMessage());
                conn.reportStartupFailure(R.string.startup_not_paired);
                context.connListener.stageFailed(appName, 0, 0);
            }
        } catch (HostHttpResponseException e) {
            if (!conn.stopRequested) {
                e.printStackTrace();
                NvConnectionLaunch.LaunchFailure failure = NvConnectionLaunch.launchFailure(appContext, e);
                conn.reportStartupFailure(failure.messageId, failure.text);
                conn.refusedWhileClosing = NightjarPolicyJni.recoveryHostStillClosing(e.getErrorCode(), e.getErrorMessage());
                context.connListener.stageFailed(appName, 0, e.getErrorCode());
            }
        } catch (XmlPullParserException | IOException | RuntimeException e) {
            if (!conn.stopRequested) {
                e.printStackTrace();
                // It answered, but it may not be this PC: never lead to pairing with it. A reconnect still goes on,
                // as for a PC that did not answer.
                conn.reportStartupFailure(e instanceof NvHTTP.AnotherPcException
                        ? R.string.pc_another_answers : R.string.startup_connection_failed);
                int retryPorts = e instanceof IOException && !(e instanceof SSLException)
                        ? MoonBridge.ML_PORT_FLAG_TCP_47984 | MoonBridge.ML_PORT_FLAG_TCP_47989 : 0;
                context.connListener.stageFailed(appName, retryPorts, 0);
            }
        } finally {
            if (!started) {
                try {
                    synchronized (MoonBridge.class) {
                        synchronized (conn) {
                            if (conn.nativeStarted) {
                                conn.nativeStarted = false;
                                MoonBridge.cleanupBridge();
                            }
                        }
                        videoDecoderRenderer.cleanup();
                    }
                } finally {
                    if (acquired) NvConnection.releaseConnection();
                }
            }
        }
    }
}
