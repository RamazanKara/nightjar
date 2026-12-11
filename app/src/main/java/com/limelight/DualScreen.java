package com.limelight;

import android.app.ActivityOptions;
import android.content.BroadcastReceiver;
import android.content.Context;
import android.content.Intent;
import android.content.IntentFilter;
import android.content.SharedPreferences;
import android.hardware.display.DisplayManager;
import android.os.Build;
import android.os.Process;
import android.preference.PreferenceManager;
import android.view.Display;
import android.widget.Toast;

import androidx.annotation.RequiresApi;
import androidx.core.content.ContextCompat;

import com.limelight.computers.HostCapabilityCache;
import com.limelight.nvstream.http.HostCapabilities;
import com.limelight.nvstream.http.NvApp;
import com.limelight.preferences.PreferenceConfiguration;
import com.limelight.utils.LaunchSource;

import java.util.UUID;



/**
 * Dual-screen mode. On a device with a second screen, the stream on the first screen is joined by a
 * second stream of the same game, shown full screen on the second screen at a resolution of its own
 * (the Second screen resolution setting). The second one is {@link GameSecondary}: the same device and
 * pairing as the first, told apart to a Rubylight host by the rlSecondScreen launch parameter. It plays
 * no sound and takes no controller or microphone.
 * Which PC screen it shows is up to the host: a host that gives each stream a display of its own
 * shows two screens; one that captures a single display shows it on both.
 */
final class DualScreen {
    /** On the second stream's intent. */
    static final String EXTRA_SECOND_SCREEN = "nightjar.secondScreen";
    /** On the second stream's intent and the first's ACTION_END: which first stream the second follows. */
    static final String EXTRA_FIRST_STREAM = "nightjar.dualScreenFirst";
    /** The first stream's end, for the second to follow. Sent to this app only. */
    static final String ACTION_END = "com.limelight.DUAL_SCREEN_END";
    /** The touch mode changed in one stream, for the other to follow. Sent to this app only. */
    static final String ACTION_TOUCH_MODE = "com.limelight.DUAL_SCREEN_TOUCH_MODE";
    private static final String EXTRA_TOUCH_MODE = "touchMode";
    private static final String EXTRA_FROM_PID = "fromPid";

    private DualScreen() { }

    static boolean isSecond(Intent intent) {
        return intent != null && intent.getBooleanExtra(EXTRA_SECOND_SCREEN, false);
    }

    /** A settings change made from a stream (its menu, its touch mode, its overlay). */
    interface SettingsChange {
        void write(SharedPreferences.Editor editor);
    }

    /**
     * Saves a change a stream made to its settings, unless the stream is the second screen's: its process
     * holds the settings as they were when it started, so a write from it would undo whatever the first
     * screen changed since. The second screen keeps its change in memory for its own stream. Every
     * settings write from a stream goes through here. Returns whether the change was saved.
     */
    static boolean saveSettings(SharedPreferences prefs, Intent intent, SettingsChange change) {
        if (isSecond(intent)) {
            return false;
        }
        SharedPreferences.Editor editor = prefs.edit();
        change.write(editor);
        editor.apply();
        return true;
    }

    /** {@link #saveSettings(SharedPreferences, Intent, SettingsChange)} on the app's settings. */
    static boolean saveSettings(Game game, SettingsChange change) {
        return saveSettings(PreferenceManager.getDefaultSharedPreferences(game), game.getIntent(), change);
    }

    /**
     * The first screen that is not {@code mainId} and can show a window, or -1. Which screens
     * count is {@link #usableSecondDisplay}'s call: a dual-screen device's second panel is an
     * internal display that Android does not list as a presentation display, and external
     * (presentation) displays never count.
     */
    static int pickSecondDisplayId(int[] ids, boolean[] usable, int mainId) {
        for (int i = 0; i < ids.length; i++) {
            if (ids[i] != mainId && usable[i]) {
                return ids[i];
            }
        }
        return -1;
    }

    /**
     * Whether a display may take the second stream: valid, not private, and not a presentation
     * display (an attached TV/monitor must never be hijacked as a side effect of a setting).
     * <p>
     * A display qualifies as built-in when the platform's built-in display category contains
     * it (Android 16 QPR2's DISPLAY_CATEGORY_BUILT_IN_DISPLAYS, the GameVideoOutput pattern)
     * <em>or</em> when the platform positively identifies it as an internal panel
     * ({@code Display.getType() == TYPE_INTERNAL}): on Android 16 devices the built-in
     * category can list only the main panel, so a foldable's second panel would otherwise be
     * excluded even though it is internal, never an attached external display. TYPE_INTERNAL
     * is a positive identification, so trusting it cannot hijack an external display. With
     * neither piece of built-in data, the flag rules alone (the presentation exclusion) decide.
     */
    static boolean usableSecondDisplay(int flags, boolean valid, boolean builtInKnown, boolean builtIn,
            boolean internalType) {
        return valid && (flags & Display.FLAG_PRIVATE) == 0 && (flags & Display.FLAG_PRESENTATION) == 0
                && (builtIn || internalType || !builtInKnown);
    }

    /** {@link #usableSecondDisplay(int, boolean, boolean, boolean, boolean)} with no internal-type data. */
    static boolean usableSecondDisplay(int flags, boolean valid, boolean builtInKnown, boolean builtIn) {
        return usableSecondDisplay(flags, valid, builtInKnown, builtIn, false);
    }

    static Display secondDisplay(Context context, int mainId) {
        DisplayManager manager = (DisplayManager) context.getSystemService(Context.DISPLAY_SERVICE);
        if (manager == null) {
            return null;
        }
        // Built-in panels, where Android 16 QPR2+ reports them; empty before that. The
        // category can list only the main panel on some devices, so a display it omits
        // still qualifies when Display.getType() positively identifies it as internal
        // (API 30+); with neither datum usableSecondDisplay falls back to the flags alone.
        java.util.Set<Integer> builtInIds = new java.util.HashSet<>();
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.BAKLAVA &&
                Build.VERSION.SDK_INT_FULL >= Build.VERSION_CODES_FULL.BAKLAVA_1) {
            for (Display display : manager.getDisplays(DisplayManager.DISPLAY_CATEGORY_BUILT_IN_DISPLAYS)) {
                builtInIds.add(display.getDisplayId());
            }
        }
        boolean builtInKnown = !builtInIds.isEmpty();
        Display[] displays = manager.getDisplays();
        int[] ids = new int[displays.length];
        boolean[] usable = new boolean[displays.length];
        for (int i = 0; i < displays.length; i++) {
            ids[i] = displays[i].getDisplayId();
            boolean internalType = Build.VERSION.SDK_INT >= Build.VERSION_CODES.R
                    && displays[i].getType() == Display.TYPE_INTERNAL;
            usable[i] = usableSecondDisplay(displays[i].getFlags(), displays[i].isValid(),
                    builtInKnown, builtInIds.contains(ids[i]), internalType);
        }
        int id = pickSecondDisplayId(ids, usable, mainId);
        if (id < 0) {
            LimeLog.info("Dual screen: no built-in second display qualifies; not using an external display");
        }
        return id < 0 ? null : manager.getDisplay(id);
    }

    /**
     * Starts the second stream once, as soon as the host has accepted the first stream's launch (see
     * Game.stageComplete): the game is then running, so the second stream resumes it where the PC offers
     * that. It need not wait for the first stream's handshake and first frame, but it must not start
     * before the launch, or both would launch the game at once. The second stream keeps the first's
     * identity, so there is no second pairing; it resumes the running game, or names it when it cannot.
     */
    static void start(Game game) {
        if (game.dualScreenStarted || isSecond(game.getIntent()) || !game.prefConfig.dualScreen) {
            return;
        }
        if (Build.VERSION.SDK_INT < Build.VERSION_CODES.O) {
            return;
        }
        // The second stream is the same device to the PC: only a host that says it keeps both (the
        // SecondScreenVersion of serverinfo, which Rubylight sends from the release that reads
        // rlSecondScreen) does. Any other host takes it for the first stream starting again and
        // drops that.
        if (!HostCapabilityCache.load(game, game.getIntent().getStringExtra(Game.EXTRA_PC_UUID))
                .has(HostCapabilities.Feature.SECOND_SCREEN)) {
            LimeLog.info("Dual screen: this host does not stream two screens to one device");
            return;
        }
        if (game.app.getRole() != NvApp.Role.STREAM || game.externalPresentation != null) {
            return;
        }
        Display second = secondDisplay(game, game.getWindowManager().getDefaultDisplay().getDisplayId());
        if (second == null) {
            LimeLog.info("Dual screen: this device has no second screen");
            return;
        }
        // The game that is running, whichever tile started the first stream. A tile that resumes or
        // switches ("Resume") names it only once the host has said which; too early, the later call finds it.
        boolean named = game.app.getControl() == NvApp.Control.NONE;
        int appId = named ? game.app.getAppId() : game.conn.getHostDetails().runningGameId;
        String appUuid = named ? game.app.getAppUuid() : game.conn.getHostDetails().runningGameUuid;
        if (appId == 0 && (appUuid == null || appUuid.isEmpty())) {
            return;
        }
        game.dualScreenStarted = true;
        game.dualScreenFirst = UUID.randomUUID().toString();
        link(game);
        Intent intent = new Intent(game.getIntent()).setClass(game, GameSecondary.class)
                .addFlags(Intent.FLAG_ACTIVITY_NEW_TASK)
                .putExtra(EXTRA_SECOND_SCREEN, true)
                .putExtra(EXTRA_FIRST_STREAM, game.dualScreenFirst)
                .putExtra(Game.EXTRA_APP_ID, appId)
                .putExtra(Game.EXTRA_APP_UUID, appUuid);
        intent.removeExtra(Game.EXTRA_REPLACED_APP_NAME);
        intent.removeExtra(GameVideoOutput.EXTRA_OUTPUT_DISPLAY);
        LaunchSource.put(intent, LaunchSource.DUAL_SCREEN);
        launch(game, intent, second.getDisplayId());
    }

    /** Only from {@link #start}, which returns below Android 8: launch displays are its API. */
    @RequiresApi(Build.VERSION_CODES.O)
    private static void launch(Game game, Intent intent, int displayId) {
        if (game.isFinishing() || game.isDestroyed()) {
            return;
        }
        ActivityOptions options = ActivityOptions.makeBasic();
        options.setLaunchDisplayId(displayId);
        try {
            game.startActivity(intent, options.toBundle());
            LimeLog.info("Dual screen: second stream on display " + displayId);
        } catch (RuntimeException e) {
            LimeLog.warning("Dual screen: the second screen would not open: " + e);
            game.messages.alert(R.string.dual_screen_unavailable, Toast.LENGTH_LONG);
        }
    }

    /**
     * The first stream is over: the second goes with it. That is any end of the first's activity, not
     * only a finish: a first destroyed and made again starts a stream, and a second, of its own.
     */
    static void end(Game game) {
        if (game.dualScreenLink != null) {
            try {
                game.unregisterReceiver(game.dualScreenLink);
            } catch (IllegalArgumentException ignored) {
                // Not registered any more.
            }
            game.dualScreenLink = null;
        }
        if (game.dualScreenStarted && !isSecond(game.getIntent())) {
            game.sendBroadcast(new Intent(ACTION_END).setPackage(game.getPackageName())
                    .putExtra(EXTRA_FIRST_STREAM, game.dualScreenFirst));
        }
    }

    /**
     * Whether the second stream of {@code second} follows the first stream's {@code end}. Only the end
     * of its own first does: a first that reconnects or switches games ends while its successor may
     * already have started the second again, and that one must stay.
     */
    static boolean followsEnd(Intent second, Intent end) {
        String first = second.getStringExtra(EXTRA_FIRST_STREAM);
        return isSecond(second) && first != null && first.equals(end.getStringExtra(EXTRA_FIRST_STREAM));
    }

    /**
     * Joins this stream to the other one: the second stream follows the first one's end, and each follows
     * the other's touch mode. Both streams are Game activities in processes of their own, so they talk by
     * broadcasts to this app.
     */
    static void link(Game game) {
        if (game.dualScreenLink != null) {
            return;
        }
        BroadcastReceiver receiver = new BroadcastReceiver() {
            @Override
            public void onReceive(Context context, Intent intent) {
                if (ACTION_END.equals(intent.getAction())) {
                    if (followsEnd(game.getIntent(), intent)) {
                        game.finish();
                    }
                    return;
                }
                int mode = intent.getIntExtra(EXTRA_TOUCH_MODE, -1);
                if (mode >= 0 && intent.getIntExtra(EXTRA_FROM_PID, -1) != Process.myPid()
                        && game.touchInput != null && game.externalPresentation == null) {
                    game.touchInput.applyTouchMode(mode, !isSecond(game.getIntent()));
                }
            }
        };
        IntentFilter filter = new IntentFilter();
        filter.addAction(ACTION_END);
        filter.addAction(ACTION_TOUCH_MODE);
        // Not exported on every Android version: below 13 ContextCompat guards it with a permission
        // only this app holds, so no other app can end a stream or change its touch mode.
        ContextCompat.registerReceiver(game, receiver, filter, ContextCompat.RECEIVER_NOT_EXPORTED);
        game.dualScreenLink = receiver;
    }

    /** This stream's touch mode changed: the other stream, if there is one, takes the same one. */
    static void mirrorTouchMode(Game game, int mode) {
        if (game.dualScreenLink != null) {
            game.sendBroadcast(new Intent(ACTION_TOUCH_MODE).setPackage(game.getPackageName())
                    .putExtra(EXTRA_TOUCH_MODE, mode).putExtra(EXTRA_FROM_PID, Process.myPid()));
        }
    }

    /**
     * What the second stream gives up to the first: sound, the controllers and the microphone stay
     * with the first stream. Its size is the second screen's own setting (that screen's full size, or
     * a fixed one), whatever the first screen's resolution is.
     */
    static void configureSecond(PreferenceConfiguration config, Display display) {
        if (!config.useResolution(config.secondScreenResolution)) {
            config.followScreen(display);
        }
        config.dualScreen = false;
        config.muteAudio = true;
        config.enableMic = false;
        config.onscreenController = false;
        config.usbDriver = false;
        config.usbDualSense = false;
        config.usbDualSenseHaptics = false;
        config.usbSwitchPro = false;
    }
}
