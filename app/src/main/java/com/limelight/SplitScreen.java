package com.limelight;

import android.app.Activity;
import android.content.Intent;
import android.content.pm.ActivityInfo;
import android.graphics.Point;
import android.graphics.Rect;

import com.limelight.nvstream.jni.NightjarPolicyJni;
import com.limelight.preferences.PreferenceConfiguration;

import org.json.JSONArray;
import org.json.JSONException;
import org.json.JSONObject;

/**
 * Split screen: two streams from two different PCs share one screen, side by side or one above
 * the other ({@code docs/split-screen.md}). Both are one task, cut in two by {@link GameSplitSide}; each
 * side's stream runs in a process of its own ({@link GameSplitFirst}, {@link GameSplitSecond}).
 * The sizes, bitrates, pairs and assignments are the shared rules ({@code nightjar_policy::split_screen}),
 * the same desktop Nightjar uses.
 */
final class SplitScreen {
    private SplitScreen() {}

    /** Which side a stream is: 0 left or top, 1 right or bottom. Set only on a split side's intent. */
    static final String EXTRA_SIDE = "nightjar.split.side";
    /** How the screen is cut: {@link Layout#key}. */
    static final String EXTRA_LAYOUT = "nightjar.split.layout";
    /** The first side's share of the bitrate, in percent. */
    static final String EXTRA_SHARE = "nightjar.split.share";
    /** The whole screen's stream size, {width, height}, in the shape the screen has: taller than wide where it is upright. */
    static final String EXTRA_FULL_SIZE = "nightjar.split.fullSize";
    /** That size is the screen's own, not one picked in the setup: a foldable's other panel brings another. */
    static final String EXTRA_OWN_SIZE = "nightjar.split.ownSize";
    /** The whole screen's bitrate in Kbps; 0 is Automatic, each side's at its own frame rate. */
    static final String EXTRA_BITRATE = "nightjar.split.bitrate";
    /** The side's sound output and microphone, as their settings store them. */
    static final String EXTRA_AUDIO_OUTPUT = "nightjar.split.audioOutput";
    static final String EXTRA_MICROPHONE = "nightjar.split.microphone";
    /** Who plays where at the start, as the shared rules write it: {@code [["keyboard_mouse",0],["pad:12",1]]}. */
    static final String EXTRA_PLACED = "nightjar.split.placed";
    /** The selector opens as the streams start, for the players to take their sides. */
    static final String EXTRA_SELECTOR = "nightjar.split.selector";
    /** The stream profile the side uses; absent for the usual rules (screen, network, the one in use). */
    static final String EXTRA_PROFILE = "nightjar.split.profile";
    /** When split screen was started, the same on both sides: {@link SplitScreenService} may still serve the one before. */
    static final String EXTRA_STARTED = "nightjar.split.started";
    /** The side streams alone, across the whole screen, after the other side ended. */
    static final String EXTRA_ALONE = "nightjar.split.alone";
    /** A plain stream that opens split screen's setup once it plays. */
    static final String EXTRA_OPEN_SETUP = "nightjar.openSplitSetup";

    /** Whether {@code key} belongs to the side's split screen or its reconnects: a stream of its own begins without it. */
    private static boolean ofTheStartBefore(String key) {
        return key.startsWith("nightjar.split.") || key.startsWith("Recovery") || key.startsWith("rubylight.recovery")
                // A trip away ages: a minute later the new stream would give up without ever connecting.
                || key.startsWith("rubylight.trip") || key.equals("rubylight.outputResumeOnly") || key.equals("Reconnect")
                || key.equals(Game.EXTRA_REPLACED_APP_NAME) || key.equals(Game.EXTRA_STREAM_NETWORK)
                || key.equals(Game.EXTRA_STREAM_PROFILE)
                || key.equals(Game.EXTRA_SHORTCUT_TITLE)
                // The system keys' choice holds until its stream ends; a new one follows the setting again.
                || key.equals(Game.EXTRA_SYSTEM_KEYS);
    }

    /**
     * {@code side}'s start without what split screen gave it: a stream of its own, which joins the game where it runs and
     * then opens the setup. {@code ServerHelper} starts it.
     */
    static android.content.Intent ownStream(android.content.Intent side) {
        android.content.Intent own = new android.content.Intent(side)
                .setFlags(android.content.Intent.FLAG_ACTIVITY_NEW_TASK);
        for (String key : side.getExtras().keySet()) {
            if (ofTheStartBefore(key)) own.removeExtra(key);
        }
        GameRecovery.consumePauseAndPlay(own);
        return own.putExtra(Game.EXTRA_JOIN_RUNNING, true).putExtra(EXTRA_OPEN_SETUP, true);
    }

    enum Layout {
        SIDE_BY_SIDE("side_by_side"), TOP_BOTTOM("top_bottom");

        final String key;

        Layout(String key) {
            this.key = key;
        }

        static Layout from(String key) {
            return TOP_BOTTOM.key.equals(key) ? TOP_BOTTOM : SIDE_BY_SIDE;
        }
    }

    static boolean isSide(Intent intent) {
        return intent != null && intent.hasExtra(EXTRA_SIDE);
    }

    static int side(Intent intent) {
        return intent.getIntExtra(EXTRA_SIDE, 0) == 1 ? 1 : 0;
    }

    static Layout layout(Intent intent) {
        return Layout.from(intent.getStringExtra(EXTRA_LAYOUT));
    }

    /** Whether {@code side} has half of the screen: a side, and not one left alone. */
    static boolean sharesScreen(Intent side) {
        return isSide(side) && !side.getBooleanExtra(EXTRA_ALONE, false);
    }

    /**
     * Whether split screen in {@code activity} fills a screen that is upright. While both halves show, Android turns the
     * screen as it is held, whatever a side asks for; a side alone gets the orientation it asked for, {@code asked} (an
     * {@code ActivityInfo} constant). A foldable's cover and inner screens count as any other.
     */
    static boolean upright(Activity activity, int asked) {
        switch (asked) {
            case ActivityInfo.SCREEN_ORIENTATION_LANDSCAPE:
            case ActivityInfo.SCREEN_ORIENTATION_REVERSE_LANDSCAPE:
            case ActivityInfo.SCREEN_ORIENTATION_SENSOR_LANDSCAPE:
            case ActivityInfo.SCREEN_ORIENTATION_USER_LANDSCAPE:
                return false;
            case ActivityInfo.SCREEN_ORIENTATION_USER_PORTRAIT:
                return true;
            default:
                Point size = new Point();
                activity.getWindowManager().getDefaultDisplay().getRealSize(size);
                return size.y > size.x;
        }
    }

    /**
     * Whether a side whose window has this size, with the other half where it is not {@code alone}, fills the screen:
     * Android calls each half of a full screen multi-window, as it does a real window. A tenth is left for the divider.
     */
    static boolean fillsScreen(int width, int height, Point screen, Layout layout, boolean alone) {
        if (!alone && layout == Layout.TOP_BOTTOM) height *= 2;
        else if (!alone) width *= 2;
        return Math.abs(width - screen.x) * 10 <= screen.x && Math.abs(height - screen.y) * 10 <= screen.y;
    }

    /** {@code size} with its long side down where the screen is {@code upright}, across elsewhere. */
    static int[] turned(int[] size, boolean upright) {
        int across = Math.max(size[0], size[1]), down = Math.min(size[0], size[1]);
        return upright ? new int[] {down, across} : new int[] {across, down};
    }

    private static JSONObject ask(JSONObject request) {
        try {
            JSONObject answer = new JSONObject(NightjarPolicyJni.splitScreen(request.toString()));
            if (answer.has("error")) throw new IllegalArgumentException(answer.optString("detail"));
            return answer;
        } catch (JSONException e) {
            throw new IllegalStateException(e);
        }
    }

    private static JSONArray pair(int a, int b) {
        return new JSONArray().put(a).put(b);
    }

    /** Where each side draws in a window of this size, first side first. */
    static Rect[] sideRects(Layout layout, int width, int height) {
        try {
            JSONArray rects = ask(new JSONObject().put("op", "rects")
                    .put("window", pair(width, height)).put("layout", layout.key)).getJSONArray("rects");
            Rect[] out = new Rect[2];
            for (int i = 0; i < 2; i++) {
                JSONArray r = rects.getJSONArray(i);
                out[i] = new Rect(r.getInt(0), r.getInt(1), r.getInt(0) + r.getInt(2), r.getInt(1) + r.getInt(3));
            }
            return out;
        } catch (JSONException e) {
            throw new IllegalStateException(e);
        }
    }

    /** One side's stream {width, height, bitrate Kbps} for a whole-screen size, at the side's own frame rate. */
    static int[] sideStream(Layout layout, int fullWidth, int fullHeight, int fps, int kbps, int share, int side) {
        try {
            JSONObject answer = ask(new JSONObject().put("op", "side").put("full", pair(fullWidth, fullHeight))
                    .put("layout", layout.key).put("fps", fps).put("kbps", kbps).put("share", share).put("side", side));
            return new int[] {answer.getInt("width"), answer.getInt("height"), answer.getInt("bitrate_kbps")};
        } catch (JSONException e) {
            throw new IllegalStateException(e);
        }
    }

    /** The {width, height, bitrate Kbps} of the side left alone across the whole screen. */
    static int[] survivorStream(int fullWidth, int fullHeight, int fps, int kbps) {
        try {
            JSONObject answer = ask(new JSONObject().put("op", "survivor").put("full", pair(fullWidth, fullHeight))
                    .put("fps", fps).put("kbps", kbps));
            return new int[] {answer.getInt("width"), answer.getInt("height"), answer.getInt("bitrate_kbps")};
        } catch (JSONException e) {
            throw new IllegalStateException(e);
        }
    }

    /** The places in {@code titles} of the games a search leaves in a PC's list; null where the list is too short to have a search. */
    static java.util.Set<Integer> findGames(java.util.List<String> titles, String query) {
        try {
            JSONObject answer = ask(new JSONObject().put("op", "find_games").put("titles", new JSONArray(titles)).put("query", query));
            if (!answer.getBoolean("offered")) return null;
            JSONArray found = answer.getJSONArray("found");
            java.util.Set<Integer> places = new java.util.HashSet<>();
            for (int i = 0; i < found.length(); i++) places.add(found.getInt(i));
            return places;
        } catch (JSONException e) {
            throw new IllegalStateException(e);
        }
    }

    /** The side whose inputs drive the one Control Center now that it shows {@code shown}, or closed (-1); -1 for none. */
    static int panelDriver(int driver, int shown) {
        try {
            JSONObject answer = ask(new JSONObject().put("op", "panel").put("driver", driver < 0 ? JSONObject.NULL : driver)
                    .put("shown", Math.max(shown, 0)).put("open", shown >= 0));
            return answer.isNull("driver") ? -1 : answer.getInt("driver");
        } catch (JSONException e) {
            throw new IllegalStateException(e);
        }
    }

    /**
     * Makes a split side's settings, read from its own PC's profile, its half's: its size and its
     * share of the bitrate, its own sound output and microphone. Everything a stream in another
     * process cannot share stays off: dual screen, the USB drivers (they belong to one process)
     * and the on-screen controller (touch goes to the side touched, as a mouse would).
     */
    static void configureSide(PreferenceConfiguration config, Intent intent) {
        int[] full = intent.getIntArrayExtra(EXTRA_FULL_SIZE);
        if (full != null && full.length == 2 && full[0] > 0 && full[1] > 0) {
            int kbps = intent.getIntExtra(EXTRA_BITRATE, 0);
            int[] stream = intent.getBooleanExtra(EXTRA_ALONE, false)
                    ? survivorStream(full[0], full[1], config.fps, kbps)
                    : sideStream(layout(intent), full[0], full[1], config.fps, kbps,
                            intent.getIntExtra(EXTRA_SHARE, 50), side(intent));
            config.width = stream[0];
            config.height = stream[1];
            config.bitrate = stream[2];
            // The size is the split screen's, never the side's display's.
            config.resolutionFollowsScreen = false;
            // Exactly half: the PC renders the side on a display of its own at the side's size, instead of
            // fitting its own screen into the half with bars in the picture.
            config.virtualDisplay = true;
            if (config.hostDisplay == com.limelight.preferences.HostDisplayChoice.PHYSICAL) {
                config.hostDisplay = com.limelight.preferences.HostDisplayChoice.HOST_DEFAULT;
            }
        }
        String output = intent.getStringExtra(EXTRA_AUDIO_OUTPUT);
        if (output != null) config.audioOutputDevice = output;
        String microphone = intent.getStringExtra(EXTRA_MICROPHONE);
        if (microphone != null) config.micInputDevice = microphone;
        config.splitScreen = true;
        config.dualScreen = false;
        config.darkenSecondScreen = false;
        config.onscreenController = false;
        config.usbDriver = false;
        config.usbDualSense = false;
        config.usbDualSenseHaptics = false;
        config.usbSwitchPro = false;
    }
}
