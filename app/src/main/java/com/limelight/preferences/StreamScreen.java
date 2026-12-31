package com.limelight.preferences;

import android.content.Context;
import android.content.Intent;
import android.content.pm.PackageManager;
import android.hardware.display.DeviceProductInfo;
import android.hardware.display.DisplayManager;
import android.os.Build;
import android.view.Display;

import com.limelight.R;

/**
 * The screen a stream starts on, as a profile kept for a screen sees it (nightjar#163, #241): the device's own screen
 * (or each distinct panel of a hinge-sensor foldable as {@code builtin:<w>x<h>}, with fallback to {@link #BUILT_IN}),
 * or a connected display by the name Android gives it. Which profile a screen calls up is decided by
 * {@code nightjar_policy::display_profile}, as on desktop (see {@link StreamLayers#screenProfile}).
 */
public final class StreamScreen {
    /** The device's own screen. */
    public static final String BUILT_IN = "builtin";
    static final String BUILT_IN_PANEL = "builtin:";
    static final String EXTERNAL = "external:";

    /** The identity profiles are kept by: {@link #BUILT_IN}, {@code builtin:<w>x<h>} on foldables, or {@code external:} and the display's name. */
    public final String id;
    /** The connected display's name or foldable panel size; empty for generic {@link #BUILT_IN}. */
    public final String name;

    StreamScreen(String id, String name) {
        this.id = id;
        this.name = name == null ? "" : name;
    }

    static StreamScreen builtIn() {
        return new StreamScreen(BUILT_IN, "");
    }

    /** A specific built-in foldable panel (e.g. cover vs inner screen), falling back to {@link #builtIn()} if unknown. */
    static StreamScreen builtInPanel(String resolution) {
        String trimmed = resolution == null ? "" : resolution.trim();
        return trimmed.isEmpty() ? builtIn() : new StreamScreen(BUILT_IN_PANEL + trimmed, trimmed);
    }

    static StreamScreen external(String name) {
        String trimmed = name == null ? "" : name.trim();
        return trimmed.isEmpty() ? null : new StreamScreen(EXTERNAL + trimmed, trimmed);
    }

    private static final String EXTRA_ID = "StreamScreen";
    private static final String EXTRA_NAME = "StreamScreenName";

    /** Keeps the screen in a stream's intent, so its restarts and its second stream pick as it did. */
    public void putInto(Intent intent) {
        intent.putExtra(EXTRA_ID, id).putExtra(EXTRA_NAME, name);
    }

    /** Clears any stored screen from a stream's intent. */
    public static void clearFrom(Intent intent) {
        intent.removeExtra(EXTRA_ID);
        intent.removeExtra(EXTRA_NAME);
    }

    /**
     * Updates a stream intent's screen when switching video output or undocking ({@code display == null} or the
     * default display targets the device's built-in screen; an external display targets its named screen).
     */
    public static void putForOutputDisplay(Context context, Display display, Intent intent) {
        StreamScreen screen = forDisplay(context, display);
        if (screen != null) {
            screen.putInto(intent);
        } else {
            clearFrom(intent);
        }
    }

    /**
     * Resolves the display identity for the actual {@link Display} currently presenting video
     * ({@code GameVideoOutput.getVideoDisplay()}): external name when non-default, else the
     * device's built-in screen (with panel dimensions on foldables). Returns {@code null} for an
     * unnamed external display so unknown external monitors never inherit built-in settings.
     */
    public static StreamScreen forDisplay(Context context, Display display) {
        if (display == null || display.getDisplayId() == Display.DEFAULT_DISPLAY) {
            return builtInOf(context);
        }
        return external(display.getName());
    }

    /** The device's built-in screen (panel-specific on hinge-sensor foldables, generic {@link #BUILT_IN} elsewhere). */
    public static StreamScreen builtInOf(Context context) {
        try {
            if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.R
                    && context != null
                    && context.getPackageManager() != null
                    && context.getPackageManager().hasSystemFeature(PackageManager.FEATURE_SENSOR_HINGE_ANGLE)) {
                return builtInPanel(PreferenceResolution.nativeResolution(context));
            }
            return builtIn();
        } catch (RuntimeException e) {
            return builtIn();
        }
    }

    /** The screen {@link #putInto} kept in the intent; null for none. */
    public static StreamScreen from(Intent intent) {
        String id = intent.getStringExtra(EXTRA_ID);
        return id == null || id.trim().isEmpty() ? null : new StreamScreen(id, intent.getStringExtra(EXTRA_NAME));
    }

    /** The screen's name as the Profiles page shows it. */
    public String label(Context context) {
        if (BUILT_IN.equals(id)) return context.getString(R.string.profiles_screen_built_in);
        if (id.startsWith(BUILT_IN_PANEL)) {
            String dim = name.isEmpty() ? id.substring(BUILT_IN_PANEL.length()) : name;
            return dim.isEmpty() ? context.getString(R.string.profiles_screen_built_in)
                    : context.getString(R.string.profiles_screen_built_in) + " (" + dim.replace("x", " × ") + ")";
        }
        return name.isEmpty() ? context.getString(R.string.profiles_screen_built_in) : name;
    }

    /**
     * Whether Android calls the display a panel of the device itself. A handheld's lower screen can carry
     * {@code FLAG_PRESENTATION} as a TV does (nightjar#539), so the flag alone doesn't tell them apart; HDMI, Miracast,
     * overlay and virtual displays each have another type. {@code Display.getType()} is not in the SDK, but on the list
     * of calls any app may make by reflection ("unsupported" in Google's hiddenapi-flags.csv, Android 11 to 16). False
     * where Android doesn't say.
     */
    public static boolean ownPanel(Display display) {
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.S) {
            DeviceProductInfo product = display.getDeviceProductInfo();
            int sink = product == null ? DeviceProductInfo.CONNECTION_TO_SINK_UNKNOWN : product.getConnectionToSinkType();
            // What HDMI's own address says is connected is no panel, whatever the type.
            if (sink == DeviceProductInfo.CONNECTION_TO_SINK_DIRECT || sink == DeviceProductInfo.CONNECTION_TO_SINK_TRANSITIVE) return false;
        }
        try {
            return Integer.valueOf(TYPE_INTERNAL).equals(display.getClass().getMethod("getType").invoke(display));
        } catch (ReflectiveOperationException | RuntimeException e) {
            return false;
        }
    }

    /** {@code Display.TYPE_INTERNAL}, {@code TYPE_BUILT_IN} up to Android 10. */
    private static final int TYPE_INTERNAL = 1;

    /**
     * The screen a stream started now shows on: the connected display the app is on, else a connected display
     * (one that mirrors this screen, as a handheld's or phone's HDMI or USB-C output does), else the device's own
     * (with panel resolution on hinge-sensor foldables so cover and inner displays can keep separate profiles).
     * Null when Android can't say; the network choice and the profile in use then decide.
     */
    public static StreamScreen of(Context context) {
        try {
            if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.R) {
                Display shown = null;
                try {
                    shown = context.getDisplay();
                } catch (UnsupportedOperationException e) {
                    // Not a visual context (the application's): look at the connected displays below.
                }
                if (shown != null && shown.getDisplayId() != Display.DEFAULT_DISPLAY) {
                    // An external display without a name must stay unknown rather than inheriting built-in.
                    return external(shown.getName());
                }
            }
            DisplayManager manager = (DisplayManager) context.getSystemService(Context.DISPLAY_SERVICE);
            if (manager != null) {
                boolean sawUnnamedExternal = false;
                for (Display display : manager.getDisplays(DisplayManager.DISPLAY_CATEGORY_PRESENTATION)) {
                    // As DualScreen.secondDisplay: a display the app can't show on is not where a stream goes.
                    // Neither is a second panel of the device: the stream stays on the first.
                    if (display.getDisplayId() == Display.DEFAULT_DISPLAY || !display.isValid()
                            || (display.getFlags() & Display.FLAG_PRIVATE) != 0 || ownPanel(display)) continue;
                    StreamScreen screen = external(display.getName());
                    if (screen != null) return screen;
                    sawUnnamedExternal = true;
                }
                if (sawUnnamedExternal) return null;
            }
            return builtInOf(context);
        } catch (RuntimeException e) {
            return null;
        }
    }
}
