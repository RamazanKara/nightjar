package com.limelight.utils;

import android.app.Activity;
import android.app.ActivityOptions;
import android.app.PendingIntent;
import android.content.Context;
import android.content.Intent;
import android.content.res.Configuration;
import android.view.View;
import android.widget.Toast;

import com.limelight.AppView;
import com.limelight.Game;
import com.limelight.LimeLog;
import com.limelight.R;
import com.limelight.ShortcutTrampoline;
import com.limelight.binding.PlatformBinding;
import com.limelight.computers.ComputerManagerService;
import com.limelight.computers.GameAction;
import com.limelight.console.GameLaunchArt;
import com.limelight.grid.assets.ChosenPictures;
import com.limelight.nativeapi.ConsoleRepository;
import com.limelight.nativeapi.HostEndpoint;
import com.limelight.nativeapi.JniNativeApiTransport;
import com.limelight.nativeapi.NativeApiClient;
import com.limelight.nativeapi.NativeApiException;
import com.limelight.nvstream.http.ComputerDetails;
import com.limelight.pin.PinGate;
import com.limelight.pin.PinLockActivity;
import com.limelight.nvstream.http.HostCapabilities;
import com.limelight.nvstream.http.HostHttpResponseException;
import com.limelight.nvstream.http.NvApp;
import com.limelight.nvstream.http.NvHTTP;
import com.limelight.ui.Motion;

import org.xmlpull.v1.XmlPullParserException;

import java.io.FileNotFoundException;
import java.io.IOException;
import java.io.StringReader;
import java.net.URI;
import java.net.URISyntaxException;
import java.net.UnknownHostException;
import java.security.cert.CertificateEncodingException;
import java.util.List;

/**
 * Static helpers for resolving host addresses and web UI URLs, building game launch or shortcut
 * intents, and quitting running host applications.
 */
public class ServerHelper {
    public static final String CONNECTION_TEST_SERVER = "android.conntest.moonlight-stream.org";
    public static final String OPENXR_BIG_SCREEN_CLASS = "com.limelight.xr.OpenXrBigScreenActivity";

    /**
     * Returns the manifest label of the opt-in OpenXR Big Screen activity (e.g. {@code "Big screen"})
     * when compiled into this APK ({@code -Popenxr=true}), or {@code null} in ordinary builds.
     */
    public static CharSequence headsetBigScreenLabel(Context context) {
        if (context == null) return null;
        android.content.pm.PackageManager pm = context.getPackageManager();
        if (pm == null) return null;
        Intent probe = new Intent().setClassName(context.getPackageName(), OPENXR_BIG_SCREEN_CLASS);
        android.content.pm.ResolveInfo info = pm.resolveActivity(probe, 0);
        if (info == null) return null;
        CharSequence label = info.loadLabel(pm);
        return (label == null || label.length() == 0) ? "Big screen" : label;
    }

    /** Returns {@code true} only in builds that include {@code OpenXrBigScreenActivity}. */
    public static boolean isHeadsetBigScreenAvailable(Context context) {
        return headsetBigScreenLabel(context) != null;
    }

    public static ComputerDetails.AddressTuple getCurrentAddressFromComputer(ComputerDetails computer) throws IOException {
        if (computer.activeAddress == null) {
            throw new IOException("No active address for "+computer.name);
        }
        return computer.activeAddress;
    }

    public static String getHostSettingsUrl(ComputerDetails computer) {
        if (computer.state != ComputerDetails.State.ONLINE || !computer.caps.mayHave(HostCapabilities.Feature.WEB_UI) ||
                computer.activeAddress == null || computer.httpsPort < 0 || computer.httpsPort > 65529) {
            return null;
        }
        // Sunshine, Apollo, Vibepollo and Rubylight serve their web UI six ports above the
        // HTTPS port (the HTTP base port + 1) unless the user moved it.
        int port = computer.httpsPort == 0 ? computer.activeAddress.port + 1 : computer.httpsPort + 6;
        if (port <= 0 || port > 65535) {
            return null;
        }
        String rawHost = computer.activeAddress.address;
        if (rawHost == null || rawHost.isEmpty()) {
            return null;
        }
        for (int i = 0; i < rawHost.length(); i++) {
            char c = rawHost.charAt(i);
            if (c <= 0x20 || c >= 0x7f || c == '/' || c == '\\' || c == '?' || c == '#' || c == '@') {
                return null;
            }
        }
        String host = rawHost;
        if (host.indexOf(':') >= 0 && !(host.startsWith("[") && host.endsWith("]"))) {
            host = "[" + host + "]";
        }
        try {
            URI uri = new URI("https", null, host, port, "/", null, null);
            if (uri.getHost() == null || uri.getPort() != port) {
                return null;
            }
            return uri.toASCIIString();
        } catch (URISyntaxException e) {
            return null;
        }
    }

    public static Intent createPcShortcutIntent(Context parent, ComputerDetails computer) {
        Intent i = new Intent(parent, ShortcutTrampoline.class);
        i.putExtra(AppView.NAME_EXTRA, computer.displayName());
        i.putExtra(AppView.UUID_EXTRA, computer.uuid);
        i.setAction(Intent.ACTION_DEFAULT);
        return i;
    }

    public static Intent createAppShortcutIntent(Context parent, ComputerDetails computer, NvApp app) {
        return createAppShortcutIntent(parent, computer, app, null);
    }

    public static Intent createAppShortcutIntent(Context parent, ComputerDetails computer, NvApp app, String artKey) {
        Intent i = new Intent(parent, ShortcutTrampoline.class);
        i.putExtra(AppView.NAME_EXTRA, computer.displayName());
        i.putExtra(AppView.UUID_EXTRA, computer.uuid);
        i.putExtra(Game.EXTRA_APP_NAME, app.getAppName());
        i.putExtra(Game.EXTRA_APP_ID, ""+app.getAppId());
        i.putExtra(Game.EXTRA_APP_HDR, app.isHdrSupported());
        i.putExtra(Game.EXTRA_APP_UUID, app.getAppUuid());
        i.putExtra(Game.EXTRA_MONITOR_RESUME, app.getRole() == NvApp.Role.REMOTE_MONITOR);
        String shown = ChosenPictures.artKey(parent, computer.uuid, app);
        String resolvedArtKey = com.limelight.grid.assets.DiskAssetLoader.isValidCacheKey(artKey) ? artKey
                : (ChosenPictures.isChosen(shown) || !app.getArtVersion().isEmpty() ? shown : null);
        if (resolvedArtKey != null) {
            i.putExtra(Game.EXTRA_APP_ART_KEY, resolvedArtKey);
        }
        i.setAction(Intent.ACTION_DEFAULT);
        return i;
    }

    /**
     * The name of the game running on {@code computer} that starting {@code app} replaces, or null when nothing runs,
     * {@code app} is the running game, or {@code apps} does not name it. The host's confirmation prompt shows it.
     */
    static String replacedAppName(ComputerDetails computer, NvApp app, List<NvApp> apps) {
        if (apps == null || !computer.hasRunningGame()
                || app.matchesRunningApp(computer.runningGameId, computer.runningGameUuid)) {
            return null;
        }
        for (NvApp candidate : apps) {
            if (candidate.getControl() == NvApp.Control.NONE
                    && candidate.matchesRunningApp(computer.runningGameId, computer.runningGameUuid)) {
                return candidate.getAppName();
            }
        }
        return null;
    }

    /** The PC's app list as last polled or cached, or null when there is none yet. */
    private static List<NvApp> appList(Activity parent, ComputerDetails computer) {
        if (!computer.hasRunningGame()) {
            return null;
        }
        return cachedAppList(parent, computer);
    }

    /** The PC's games as last polled or cached, or null when there is no list yet. */
    public static List<NvApp> cachedAppList(Context parent, ComputerDetails computer) {
        try {
            String list = computer.rawAppList != null ? computer.rawAppList : CacheHelper.readInputStreamToString(
                    CacheHelper.openCacheFileForInput(parent.getCacheDir(), "applist", computer.uuid));
            return NvHTTP.getAppListByReader(new StringReader(list), computer.caps);
        } catch (IOException | XmlPullParserException e) {
            // No list yet: the prompt says "the running app" without naming it.
            return null;
        }
    }

    /** {@code source} says what asked for the start (see {@link LaunchSource}); the stream logs it. */
    public static Intent createStartIntent(Activity parent, NvApp app, ComputerDetails computer,
                                           ComputerManagerService.ComputerManagerBinder managerBinder, String source) {
        return createStartIntent(parent, app, computer, managerBinder, true, source);
    }

    /** {@code record} false leaves the "Continue playing" entry to whoever really starts the stream (the PIN screen). */
    private static Intent createStartIntent(Activity parent, NvApp app, ComputerDetails computer,
                                            ComputerManagerService.ComputerManagerBinder managerBinder, boolean record,
                                            String source) {
        return createStartIntent(parent, app, computer, managerBinder.getUniqueId(), record, source);
    }

    /**
     * Split screen's start (see {@code com.limelight.SplitScreen}): the stream intents of its two sides, {@code apps[i]}
     * from {@code pcs[i]}, which {@code setUp} makes the sides' and links (the first side starts the second), then the
     * first side's start, behind the PIN screen when either PC needs the PIN; it is asked once for both.
     */
    public static void startSplitScreen(Activity parent, NvApp[] apps, ComputerDetails[] pcs, String uniqueId,
                                        java.util.function.Function<Intent[], Intent> setUp) {
        boolean pin = PinGate.needsPinForStream(parent, pcs[0].uuid) || PinGate.needsPinForStream(parent, pcs[1].uuid);
        Intent[] sides = new Intent[2];
        for (int i = 0; i < 2; i++) {
            sides[i] = createStartIntent(parent, apps[i], pcs[i], uniqueId, !pin, LaunchSource.SPLIT_SCREEN);
        }
        Intent first = setUp.apply(sides);
        parent.startActivity(pin ? PinLockActivity.forStream(parent, first, pcs[0], apps[0]) : first);
    }

    /**
     * The stream of the side left of a split screen, as a stream of its own ({@code own}, see
     * {@code SplitScreen.ownStream}). It is the stream the person is in, coming back: as one that reconnects by itself
     * ({@code GameRecovery}), it asks for no PIN, which split screen's start asked for.
     */
    public static void startOwnStream(Activity parent, Intent own) {
        parent.startActivity(own.setClass(parent, Game.class));
    }

    /** Only foreground the existing task. A cold return closes without starting or recovering a stream. */
    public static PendingIntent returnToStream(Context context) {
        Intent back = new Intent(context, Game.class).setAction(Game.ACTION_RETURN_TO_STREAM)
                .addFlags(Intent.FLAG_ACTIVITY_NEW_TASK);
        return PendingIntent.getActivity(context, 0, back, PendingIntent.FLAG_IMMUTABLE);
    }

    /** The same with this device's unique ID as the PCs know it. */
    private static Intent createStartIntent(Activity parent, NvApp app, ComputerDetails computer, String uniqueId,
                                            boolean record, String source) {
        if (record && app.getRole() == NvApp.Role.STREAM) {
            // Every start goes through here, so this is the list "Continue playing" reads.
            ConsoleRepository.recordLaunch(parent, computer, app);
        }
        Intent intent = new Intent(parent, Game.class);
        intent.putExtra(Game.EXTRA_HOST, computer.activeAddress.address);
        intent.putExtra(Game.EXTRA_PORT, computer.activeAddress.port);
        intent.putExtra(Game.EXTRA_HTTPS_PORT, computer.httpsPort);
        intent.putExtra(Game.EXTRA_APP_NAME, app.getAppName());
        intent.putExtra(Game.EXTRA_APP_ART_KEY, ChosenPictures.artKey(parent, computer.uuid, app));
        intent.putExtra(Game.EXTRA_APP_ID, app.getAppId());
        intent.putExtra(Game.EXTRA_APP_HDR, app.isHdrSupported());
        intent.putExtra(Game.EXTRA_APP_UUID, app.getAppUuid());
        String stableId = app.getStableId();
        if (stableId != null && !stableId.isEmpty()) {
            intent.putExtra(Game.EXTRA_APP_STABLE_ID, stableId);
        }
        intent.putExtra(Game.EXTRA_MONITOR_RESUME, app.getRole() == NvApp.Role.REMOTE_MONITOR);
        intent.putExtra(Game.EXTRA_UNIQUEID, uniqueId);
        intent.putExtra(Game.EXTRA_PC_UUID, computer.uuid);
        intent.putExtra(Game.EXTRA_SERVER_ID, computer.serverId());
        intent.putExtra(Game.EXTRA_PC_NAME, computer.displayName());
        String replaced = replacedAppName(computer, app, appList(parent, computer));
        if (replaced != null) {
            intent.putExtra(Game.EXTRA_REPLACED_APP_NAME, replaced);
        }
        LaunchSource.put(intent, source);
        try {
            if (computer.serverCert != null) {
                intent.putExtra(Game.EXTRA_SERVER_CERT, computer.serverCert.getEncoded());
            }
        } catch (CertificateEncodingException e) {
            e.printStackTrace();
        }
        return intent;
    }

    /** Starts the game; {@code source} says what asked for it (see {@link LaunchSource}). */
    public static void doStart(Activity parent, NvApp app, ComputerDetails computer,
                               ComputerManagerService.ComputerManagerBinder managerBinder, String source) {
        doStart(parent, app, computer, managerBinder, false, source);
    }

    /** Starts the game; on a TV the stream's window grows out of {@code origin}, the poster that was chosen. */
    public static void doStart(Activity parent, NvApp app, ComputerDetails computer,
                               ComputerManagerService.ComputerManagerBinder managerBinder, View origin, String source) {
        doStart(parent, app, computer, managerBinder, false, launchOptions(parent, origin), source);
    }

    /**
     * The window animation for opening a game from its poster on a TV: the system scales the new window up from the
     * poster in the compositor, in parallel with the stream starting, and nothing waits for it. None on other devices,
     * under Reduce motion, or without a poster to start from.
     */
    public static android.os.Bundle launchOptions(Activity parent, View origin) {
        boolean television = (parent.getResources().getConfiguration().uiMode & Configuration.UI_MODE_TYPE_MASK)
                == Configuration.UI_MODE_TYPE_TELEVISION;
        if (!television || origin == null || Motion.reduced(parent)) return null;
        // A library cell holds its poster inside the room for its glow: the window grows out of the poster itself.
        View poster = origin.findViewById(R.id.grid_card);
        if (poster != null) origin = poster;
        if (origin.getWidth() <= 0 || origin.getHeight() <= 0) return null;
        return ActivityOptions.makeScaleUpAnimation(origin, 0, 0, origin.getWidth(), origin.getHeight()).toBundle();
    }

    /** Starts the game; with {@code smallStreamInputOnly}, as Input-only over a small stream this device does not show. */
    public static void doStart(Activity parent, NvApp app, ComputerDetails computer,
                               ComputerManagerService.ComputerManagerBinder managerBinder, boolean smallStreamInputOnly,
                               String source) {
        doStart(parent, app, computer, managerBinder, smallStreamInputOnly, null, source);
    }

    /** Shared menu helper: adds the opt-in "Big screen" action once for Home/All Games menus. */
    public static void addHeadsetBigScreenMenuItem(
            Activity parent, ComputerDetails computer, NvApp app,
            ComputerManagerService.ComputerManagerBinder binder, String source,
            java.util.List<CharSequence> labels, java.util.List<Runnable> actions) {
        CharSequence label = headsetBigScreenLabel(parent);
        if (label != null && computer != null && computer.state == ComputerDetails.State.ONLINE
                && binder != null && app != null && app.getControl() == NvApp.Control.NONE) {
            labels.add(label);
            actions.add(() -> doStartBigScreen(parent, app, computer, binder, source));
        }
    }

    /** Starts the game inside the opt-in OpenXR Big Screen activity when available in this build. */
    public static void doStartBigScreen(Activity parent, NvApp app, ComputerDetails computer,
                                        ComputerManagerService.ComputerManagerBinder managerBinder, String source) {
        if (!isHeadsetBigScreenAvailable(parent)) {
            doStart(parent, app, computer, managerBinder, source);
            return;
        }
        if (computer.state == ComputerDetails.State.OFFLINE || computer.activeAddress == null) {
            Toast.makeText(parent, parent.getResources().getString(R.string.pair_pc_offline), Toast.LENGTH_SHORT).show();
            return;
        }
        java.util.function.BiConsumer<android.content.Context, Boolean> start =
                (from, joinRunning) -> startStreamToClass(from, parent, app, computer, managerBinder,
                        false, joinRunning, null, source, OPENXR_BIG_SCREEN_CLASS);
        if (!ContinueHereGate.handles(parent, app, computer, managerBinder,
                ContinueHereGate.plainStart(app, false, source), start)) {
            start.accept(parent, false);
        }
    }

    private static void doStart(Activity parent, NvApp app, ComputerDetails computer,
                                ComputerManagerService.ComputerManagerBinder managerBinder, boolean smallStreamInputOnly,
                                android.os.Bundle options, String source) {
        if (computer.state == ComputerDetails.State.OFFLINE || computer.activeAddress == null) {
            Toast.makeText(parent, parent.getResources().getString(R.string.pair_pc_offline), Toast.LENGTH_SHORT).show();
            return;
        }
        java.util.function.BiConsumer<android.content.Context, Boolean> start =
                (from, joinRunning) -> startStream(from, parent, app, computer, managerBinder,
                        smallStreamInputOnly, joinRunning, options, source);
        if (!ContinueHereGate.handles(parent, app, computer, managerBinder,
                ContinueHereGate.plainStart(app, smallStreamInputOnly, source), start)) {
            start.accept(parent, false);
        }
    }

    /** The offer is for this app alone. Keep the PIN gate, but never ask to join or quit the running game. */
    public static void pauseAndPlay(Activity parent, NvApp app, ComputerDetails computer,
                                    ComputerManagerService.ComputerManagerBinder binder, String generation) {
        if (generation == null || generation.isEmpty()) return;
        boolean pin = PinGate.needsPinForStream(parent, computer.uuid);
        Intent intent = createStartIntent(parent, app, computer, binder, !pin, LaunchSource.CONSOLE_PLAY)
                .putExtra(Game.EXTRA_PAUSE_AND_PLAY, generation);
        startFrom(parent, pin ? PinLockActivity.forStream(parent, intent, computer, app) : intent,
                pin ? null : GameLaunchArt.open(parent, intent, LaunchSource.CONSOLE_PLAY));
    }

    /** {@code from} starts it: {@code parent}, or the application's context once {@code parent} is gone. */
    @androidx.annotation.VisibleForTesting
    static void startStream(android.content.Context from, Activity parent, NvApp app, ComputerDetails computer,
                            ComputerManagerService.ComputerManagerBinder managerBinder, boolean smallStreamInputOnly,
                            boolean joinRunning, android.os.Bundle options, String source) {
        startStreamToClass(from, parent, app, computer, managerBinder, smallStreamInputOnly, joinRunning, options,
                source, null);
    }

    private static void startStreamToClass(android.content.Context from, Activity parent, NvApp app,
                                           ComputerDetails computer,
                                           ComputerManagerService.ComputerManagerBinder managerBinder,
                                           boolean smallStreamInputOnly, boolean joinRunning,
                                           android.os.Bundle options, String source, String activityClassName) {
        boolean pin = PinGate.needsPinForStream(parent, computer.uuid);
        Intent intent = createStartIntent(parent, app, computer, managerBinder, !pin, source);
        if (activityClassName != null) {
            intent.setClassName(parent.getPackageName(), activityClassName);
        }
        if (smallStreamInputOnly) {
            intent.putExtra(Game.EXTRA_SMALL_STREAM_INPUT_ONLY, true);
        }
        if (joinRunning) {
            intent.putExtra(Game.EXTRA_JOIN_RUNNING, true);
        }
        if (options == null && from == parent && !pin && !smallStreamInputOnly && activityClassName == null) {
            options = GameLaunchArt.open(parent, intent, source);
        }
        startFrom(from, pin ? PinLockActivity.forStream(parent, intent, computer, app) : intent, options);
    }

    @androidx.annotation.VisibleForTesting
    static void startFrom(android.content.Context from, Intent intent, android.os.Bundle options) {
        // Only an activity starts into its own task.
        if (!(from instanceof Activity)) intent.addFlags(Intent.FLAG_ACTIVITY_NEW_TASK);
        from.startActivity(intent, options);
    }

    public static void doQuit(final Activity parent,
                              final ComputerDetails computer,
                              final NvApp app,
                              final ComputerManagerService.ComputerManagerBinder managerBinder,
                              final Runnable onComplete) {
        doQuitReporting(parent, computer, app, managerBinder, ok -> {
            if (onComplete != null) {
                onComplete.run();
            }
        });
    }

    /**
     * What a failed quit tells the player: what happened and what to try, in their language. {@code error} is null when
     * the PC answered but did not quit the game.
     */
    static String quitFailure(Context context, String appName, Exception error) {
        if (error instanceof HostHttpResponseException && ((HostHttpResponseException) error).getErrorCode() == 409
                || error instanceof NativeApiException && (((NativeApiException) error).getHttpStatus() == 409
                || "not_session_owner".equals(((NativeApiException) error).getCode()))) {
            return context.getString(R.string.library_replace_changed);
        }
        if (error instanceof HostHttpResponseException && ((HostHttpResponseException) error).getErrorCode() == 599) {
            // The host lets only the device that started the session end it.
            return context.getString(R.string.applist_quit_other_device);
        }
        if (error instanceof UnknownHostException) {
            return context.getString(R.string.error_unknown_host);
        }
        if (error instanceof FileNotFoundException) {
            return context.getString(R.string.error_404);
        }
        return context.getString(R.string.applist_quit_fail_check, appName);
    }

    /** Says that {@code app} is being quit, as {@link #doQuitReporting} does when it begins. */
    public static Toast showQuitting(Activity parent, NvApp app) {
        Toast toast = Toast.makeText(parent, parent.getResources().getString(R.string.applist_quit_app) + " " + app.getAppName() + "...", Toast.LENGTH_SHORT);
        toast.show();
        return toast;
    }

    /** Like the plain quit, but {@code onDone} learns whether the host closed the game; it runs on any thread. */
    public static void doQuitReporting(final Activity parent,
                              final ComputerDetails shown,
                              final NvApp app,
                              final ComputerManagerService.ComputerManagerBinder managerBinder,
                              final java.util.function.Consumer<Boolean> onDone) {
        // The polling service can update the original object while this request waits for the PC.
        final ComputerDetails computer = new ComputerDetails(shown);
        final NvApp.Role role = app.getRole();
        if (!computer.hasPermission(ComputerDetails.PERMISSION_LAUNCH)) {
            GameAction.say(parent, R.string.host_launch_permission_denied);
            onDone.accept(false);
            return;
        }
        if (!computer.caps.gameQuitTarget().matches(app)) {
            GameAction.say(parent, R.string.library_replace_changed);
            onDone.accept(false);
            return;
        }
        showQuitting(parent, app);
        new Thread(new Runnable() {
            @Override
            public void run() {
                NvHTTP httpConn;
                String message;
                boolean quit = false;
                try {
                    String target = role == NvApp.Role.STREAM ? computer.caps.gameQuitTarget().checked() : null;
                    boolean closed = false;
                    if (role == NvApp.Role.STREAM && computer.caps.has(HostCapabilities.Feature.NATIVE_API)) {
                        // Close game needs host control; without it the classic Quit app below still works.
                        HostEndpoint endpoint = HostEndpoint.of(computer, managerBinder.getUniqueId(),
                                PlatformBinding.getCryptoProvider(parent));
                        closed = endpoint != null && new NativeApiClient(new JniNativeApiTransport(), endpoint)
                                .closeGameIfAllowed(app, target);
                    }
                    if (closed) {
                        quit = true;
                        message = parent.getResources().getString(R.string.applist_quit_success) + " " + app.getAppName();
                    } else {
                        httpConn = new NvHTTP(ServerHelper.getCurrentAddressFromComputer(computer), computer.httpsPort,
                                managerBinder.getUniqueId(), computer.serverCert, PlatformBinding.getCryptoProvider(parent));
                        if (role != NvApp.Role.STREAM ? httpConn.disconnectRole(role) : httpConn.quitApp(target)) {
                            quit = true;
                            message = parent.getResources().getString(R.string.applist_quit_success) + " " + app.getAppName();
                        } else {
                            message = quitFailure(parent, app.getAppName(), null);
                        }
                    }
                } catch (NativeApiException | IOException | XmlPullParserException e) {
                    // The error's own wording is for the log; the player is told what happened and what to try.
                    LimeLog.warning("Quit failed: " + e);
                    message = quitFailure(parent, app.getAppName(), e);
                } finally {
                    onDone.accept(quit);
                }

                final String toastMessage = message;
                parent.runOnUiThread(new Runnable() {
                    @Override
                    public void run() {
                        Toast.makeText(parent, toastMessage, Toast.LENGTH_LONG).show();
                    }
                });
            }
        }).start();
    }
}
