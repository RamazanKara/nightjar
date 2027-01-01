/** A single cancellable check on an idle paired page. Only the engine keeps the answer. */
package com.limelight.nvstream;

import android.app.Activity;
import android.content.Context;
import android.net.ConnectivityManager;
import android.net.Network;
import android.net.NetworkCapabilities;
import android.os.PowerManager;
import android.view.Display;

import com.limelight.LimeLog;
import com.limelight.binding.PlatformBinding;
import com.limelight.computers.InternetPlay;
import com.limelight.nvstream.http.ComputerDetails;
import com.limelight.nvstream.http.HostCapabilities;
import com.limelight.nvstream.http.NvApp;
import com.limelight.nvstream.http.NvHTTP;
import com.limelight.nvstream.http.PairingManager;
import com.limelight.nvstream.jni.Json;
import com.limelight.preferences.AppStreamSettings;
import com.limelight.preferences.PreferenceConfiguration;
import com.limelight.preferences.StreamLayers;
import com.limelight.utils.NumericAddress;
import com.limelight.utils.WiredLink;

import java.io.IOException;
import java.util.concurrent.atomic.AtomicReference;
import java.lang.ref.WeakReference;
import java.util.function.Consumer;
import java.util.function.Supplier;

public final class AutoRateCheck {
    private static final AtomicReference<AutoRateCheck> ACTIVE = new AtomicReference<>();
    // A worker can belong to a page that is already gone. Start this clock at the
    // request, after service and route discovery, so the next page can wait it out.
    // Allow the first request up to 250 ms more transit time than the next one.
    public static final long COOLDOWN_MS = 5_250;
    private static volatile long nextPageCheckAt;

    public static long nextPageCheckAt() {
        return nextPageCheckAt;
    }

    private final WeakReference<Consumer<AutoRateCheck>> interrupted;

    public AutoRateCheck() {
        this(null);
    }

    public AutoRateCheck(Consumer<AutoRateCheck> interrupted) {
        this.interrupted = new WeakReference<>(interrupted);
    }

    private String hostUuid;
    private volatile boolean cancelled;
    private volatile NvHTTP checking;

    // Owned by the main thread. A stopped activity can still be playing in another window.
    private static int streams;

    public static void streamClosed() {
        streams--;
    }

    public static void streamOpened() {
        streams++;
        AutoRateCheck check = ACTIVE.get();
        if (check != null) check.cancel();
    }

    /** A new transfer always wins, including a late disk miss after the quiet timer fired. */
    public static void libraryRequest(String uuid) {
        AutoRateCheck check = ACTIVE.get();
        if (check != null && uuid != null && uuid.equals(check.hostUuid)) check.cancel();
    }

    public void cancel() {
        if (cancelled) return;
        cancelled = true;
        NvHTTP client = checking;
        if (client != null) client.cancelAutoRate();
    }

    private static boolean dataSaverOff(Context context) {
        try {
            ConnectivityManager cm = context.getSystemService(ConnectivityManager.class);
            return cm != null && cm.getRestrictBackgroundStatus() == ConnectivityManager.RESTRICT_BACKGROUND_STATUS_DISABLED;
        } catch (RuntimeException unavailable) {
            return false;
        }
    }

    // The network handle changes on disconnect, even between two networks with identical
    // addresses. No Wi-Fi name or location permission needed. Never sent to the PC.
    static Json.Obj plan(String key, ComputerDetails.AddressTuple peer, WiredLink.Hints link,
                         int kbps, boolean remote, boolean idle) {
        boolean tunnel = InternetPlay.isTunnelAddress(peer.address);
        boolean known = link.allowsIdleCheck() && !tunnel && key != null && !key.isEmpty();
        if (idle && !known) return null;
        String path = known ? key + "/" + peer + "/" + link.networkHandle : "";
        return Json.obj().put("wanted_kbps", kbps).put("path", path)
                .put("remote", remote || tunnel || link.remote).put("mobile", link.cellular)
                .put("link_mbps", link.mbps);
    }

    /** Called only after the actual /launch has resolved the port limit and saved advice. */
    static Json.Obj forLaunch(Context app, ConnectionContext context) {
        StreamConfiguration config = context.streamConfig;
        if (!context.hostCaps.has(HostCapabilities.Feature.AUTO_RATE_CHECK)
                || !NvConnectionLaunch.usesMeasuredStart(context) || config.isPyroWaveChosen()
                || config.getBitrateLimitKbps() != 0
                || config.getPauseAndPlay() != null || context.linkHints == null
                || !dataSaverOff(app)) return null;
        return plan(config.hostKey, context.serverAddress, context.linkHints, context.startBitrateKbps,
                context.negotiatedRemoteStreaming == StreamConfiguration.STREAM_CFG_REMOTE, false);
    }

    public boolean start(Activity page, ComputerDetails pc, Supplier<String> identity, NvApp game) {
        if (pc == null || pc.state != ComputerDetails.State.ONLINE || pc.pairState != PairingManager.PairState.PAIRED
                || pc.serverCert == null || pc.httpsPort <= 0 || pc.activeAddress == null || pc.uuid == null
                || !pc.caps.has(HostCapabilities.Feature.AUTO_RATE_CHECK) || pc.hasRunningGame()
                || !pc.hasPermission(ComputerDetails.PERMISSION_LAUNCH)
                || game != null && (game.getControl() != NvApp.Control.NONE || game.getRole() != NvApp.Role.STREAM)
                || streams != 0) return false;
        ComputerDetails copy = new ComputerDetails(pc);
        // Capture the screen without retaining the activity. Resolve the display mode on the worker.
        Display display = page.getWindow().getDecorView().getDisplay();
        if (display == null) return false;
        Context app = page.getApplicationContext();
        hostUuid = pc.uuid;
        if (!ACTIVE.compareAndSet(null, this)) return false;
        try {
            new Thread(() -> run(app, copy, identity, game, display), "Auto bitrate").start();
            return true;
        } catch (RuntimeException unavailable) {
            ACTIVE.compareAndSet(this, null);
            return false;
        }
    }

    static int wanted(Context app, ComputerDetails pc, NvApp game, WiredLink.Hints link) {
        PreferenceConfiguration prefs = PreferenceConfiguration.readPreferences(app, pc.uuid, pc.caps,
                game == null ? null : AppStreamSettings.profileUuid(game),
                game == null ? null : AppStreamSettings.profileStableId(game),
                game == null ? 0 : AppStreamSettings.profileId(game), game == null ? null : game.getAppName(), null, null, null);
        if (prefs.pyroWaveUnavailable
                || prefs.videoFormat == PreferenceConfiguration.FormatOption.FORCE_PYROWAVE
                || prefs.layers.network == StreamLayers.Network.MOBILE) return 0;
        ConnectionContext next = new ConnectionContext();
        next.hostCaps = pc.caps;
        next.serverAddress = pc.activeAddress;
        next.linkHints = link;
        next.negotiatedRemoteStreaming = link.remote
                ? StreamConfiguration.STREAM_CFG_REMOTE : StreamConfiguration.STREAM_CFG_LOCAL;
        next.startBitrateKbps = prefs.bitrate;
        next.streamConfig = new StreamConfiguration.Builder().setApp(game == null ? new NvApp() : game)
                .setHostIdentity(pc.uuid, pc.serverId()).setStartBitrate(prefs, false, true).build();
        return NvConnectionLaunch.usesMeasuredStart(next)
                ? NvConnectionLaunch.startKbps(app, next, () -> 0) : 0;
    }

    private void run(Context app, ComputerDetails pc, Supplier<String> identity, NvApp game, Display display) {
        boolean ready = false;
        ConnectivityManager cm = null;
        ConnectivityManager.NetworkCallback watch = null;
        try {
            cm = app.getSystemService(ConnectivityManager.class);
            String address = pc.activeAddress.address;
            if (cancelled || NumericAddress.parse(address) == null || !dataSaverOff(app)) return;
            WiredLink.Hints link = WiredLink.hintsToward(app, address);
            if (!link.allowsIdleCheck() || cancelled) return;
            int kbps = wanted(app.createDisplayContext(display), pc, game, link);
            if (kbps <= 0 || cancelled) return;
            Json.Obj plan = plan(pc.uuid, pc.activeAddress, link, kbps, false, true);
            if (plan == null) return;
            // The service may still be starting. Only the worker may wait for its identity.
            String uniqueId = identity.get();
            if (uniqueId == null || uniqueId.isEmpty() || cancelled) return;
            try (NvHTTP client = new NvHTTP(pc.activeAddress, pc.httpsPort, uniqueId, pc.serverCert,
                    PlatformBinding.getCryptoProvider(app))) {
                checking = client;
                watch = new ConnectivityManager.NetworkCallback() {
                    @Override public void onAvailable(Network network) {
                        if (network.getNetworkHandle() != link.networkHandle) cancel();
                    }
                    @Override public void onLost(Network network) { cancel(); }
                    @Override public void onCapabilitiesChanged(Network network, NetworkCapabilities caps) {
                        if (network.getNetworkHandle() != link.networkHandle
                                || caps.hasTransport(NetworkCapabilities.TRANSPORT_CELLULAR)
                                || !caps.hasCapability(NetworkCapabilities.NET_CAPABILITY_NOT_METERED)) cancel();
                    }
                };
                cm.registerDefaultNetworkCallback(watch);
                Network current = cm.getActiveNetwork();
                if (current == null || current.getNetworkHandle() != link.networkHandle || cm.isActiveNetworkMetered()
                        || !app.getSystemService(PowerManager.class).isInteractive()
                        || cancelled) return;
                long started = android.os.SystemClock.elapsedRealtime();
                nextPageCheckAt = android.os.SystemClock.uptimeMillis() + COOLDOWN_MS;
                ready = client.checkAutoRate(pc.caps, plan);
                LimeLog.info("Auto page check " + (ready ? "ready" : cancelled ? "cancelled" : "inconclusive")
                        + " after " + (android.os.SystemClock.elapsedRealtime() - started) + " ms at " + kbps + " kbps");
            }
        } catch (IOException | RuntimeException | UnsatisfiedLinkError unavailable) {
            // A disappearing network or pairing leaves the ordinary start alone.
        } finally {
            checking = null;
            if (cm != null && watch != null) {
                try { cm.unregisterNetworkCallback(watch); } catch (RuntimeException unavailable) { }
            }
            ACTIVE.compareAndSet(this, null);
            // A completed answer remains usable. A click never waits for this callback.
            Consumer<AutoRateCheck> retry = interrupted.get();
            if (cancelled && !ready && retry != null) retry.accept(this);
        }
    }
}
