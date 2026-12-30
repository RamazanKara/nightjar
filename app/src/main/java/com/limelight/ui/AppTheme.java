package com.limelight.ui;

import android.app.Activity;
import android.content.Context;
import android.content.SharedPreferences;
import android.content.res.Configuration;
import android.preference.PreferenceManager;
import android.view.ContextThemeWrapper;

import androidx.appcompat.app.AppCompatDelegate;

import com.limelight.R;

/** App appearance is independent of stream profiles and the system's day/night setting. */
public final class AppTheme {
    /** The app theme, one of the THEME_ values (ThemeChoice); two switches before, which migrateTheme moves here. */
    public static final String THEME = "theme";
    public static final String THEME_SYSTEM = "system";
    public static final String THEME_LIGHT = "light";
    public static final String THEME_DARK = "dark";
    public static final String THEME_OLED_BLACK = "oled_black";
    // The two switches the theme was stored in; never a setting again (SettingsKeysTest.RETIRED).
    public static final String RETIRED_OLED_BLACK = "checkbox_oled_black";
    public static final String RETIRED_ALWAYS_DARK = "checkbox_always_dark";
    public static final String HIGH_CONTRAST = "checkbox_high_contrast";
    /** Whether Home shows the featured game's hero wallpaper and ambient backdrop (default on). */
    public static final String HOME_ARTWORK = "checkbox_home_artwork";
    /** The app's interface size in percent, stored as a string like the other list settings. */
    public static final String UI_SCALE = "list_ui_scale";
    public static final int DEFAULT_UI_SCALE = 100;
    /** The steps of the Interface size setting; strings_shell.xml lists the same values. */
    static final int[] UI_SCALES = {85, 100, 115, 130, 150};
    /** Independent in-stream Control Center scale ("auto" follows {@link #UI_SCALE}). */
    public static final String CONTROL_CENTER_SCALE = "list_control_center_scale";
    public static final String CONTROL_CENTER_SCALE_AUTO = "auto";
    /** The steps of the Control Center size setting; strings_shell.xml lists the same values. */
    static final int[] CONTROL_CENTER_SCALES = {75, 85, 100, 115, 130, 150};
    /**
     * Settings' screens on a TV, in percent of the interface size: at the size of Home's and the library's tiles they
     * looked oversized (nightjar#7, a Shield TV). The shell bar stays at the full size; see NightjarActivity.
     */
    public static final int TV_COMPACT_PERCENT = 85;
    /**
     * Which interface the app lays out: the device's own, or the TV or handheld one whatever the device is. A handheld
     * docked to a TV wants the TV layouts; every TV check in the app reads the Configuration's uiMode type.
     */
    public static final String UI_MODE = "list_ui_mode";
    public static final String UI_MODE_AUTO = "auto";
    public static final String UI_MODE_TV = "tv";
    public static final String UI_MODE_HANDHELD = "handheld";

    private AppTheme() { }

    /** Black surfaces are in effect: the OLED black setting, or high contrast, which is always black. */
    public static boolean isOledBlack(Context context) {
        SharedPreferences prefs = PreferenceManager.getDefaultSharedPreferences(context);
        return THEME_OLED_BLACK.equals(theme(prefs)) || prefs.getBoolean(HIGH_CONTRAST, false);
    }

    /**
     * The stored theme. The two switches it replaced win while they are stored (an older version may have written
     * them after the move); migrateTheme then moves them here.
     */
    public static String theme(SharedPreferences prefs) {
        if (prefs.contains(RETIRED_OLED_BLACK) || prefs.contains(RETIRED_ALWAYS_DARK)) {
            if (prefs.getBoolean(RETIRED_OLED_BLACK, false)) return THEME_OLED_BLACK;
            return prefs.getBoolean(RETIRED_ALWAYS_DARK, false) ? THEME_DARK : THEME_SYSTEM;
        }
        // A backup restored up to 8.1.4 could leave another type here, and every screen reads this.
        String theme;
        try {
            theme = prefs.getString(THEME, THEME_SYSTEM);
        } catch (ClassCastException wrongType) {
            return THEME_SYSTEM;
        }
        return THEME_LIGHT.equals(theme) || THEME_DARK.equals(theme) || THEME_OLED_BLACK.equals(theme) ? theme : THEME_SYSTEM;
    }

    /** Moves the theme from its two older switches to {@link #THEME}; changes nothing a second time. */
    public static void migrateTheme(SharedPreferences prefs) {
        if (!prefs.contains(RETIRED_OLED_BLACK) && !prefs.contains(RETIRED_ALWAYS_DARK)) return;
        prefs.edit().putString(THEME, theme(prefs)).remove(RETIRED_OLED_BLACK).remove(RETIRED_ALWAYS_DARK).apply();
    }

    /** The TV screens' canvas under their backdrops: tv_canvas, or black under OLED black. */
    public static int tvCanvas(Context context) {
        return isOledBlack(context) ? android.graphics.Color.BLACK
                : androidx.core.content.ContextCompat.getColor(context, R.color.tv_canvas);
    }

    public static boolean isHighContrast(Context context) {
        return PreferenceManager.getDefaultSharedPreferences(context).getBoolean(HIGH_CONTRAST, false);
    }

    /** Whether Home shows featured game hero/wallpaper artwork; tile covers and game pages are unaffected. */
    public static boolean isHomeArtworkEnabled(Context context) {
        return PreferenceManager.getDefaultSharedPreferences(context).getBoolean(HOME_ARTWORK, true);
    }

    /** The chosen interface size in percent; a value that is not one of the steps counts as the default. */
    public static int uiScalePercent(Context context) {
        return parseScale(PreferenceManager.getDefaultSharedPreferences(context).getString(UI_SCALE, null));
    }

    /**
     * The effective in-stream Control Center size in percent: the Control Center's own scale if chosen,
     * otherwise {@link #uiScalePercent(Context)}.
     */
    public static int controlCenterScalePercent(Context context) {
        int explicit = parseControlCenterScale(
                PreferenceManager.getDefaultSharedPreferences(context).getString(CONTROL_CENTER_SCALE, null));
        return explicit != 0 ? explicit : uiScalePercent(context);
    }

    /** The chosen interface: automatic, tv or handheld; anything else counts as automatic. */
    public static String uiMode(Context context) {
        return parseUiMode(PreferenceManager.getDefaultSharedPreferences(context).getString(UI_MODE, null));
    }

    /**
     * The TV layout is forced on a device that is not a TV. A TV has no system bars, so the screens go immersive to
     * fill the viewport as on one. The device's own type comes from the UiModeManager, not from a Configuration,
     * which this setting overrides.
     */
    public static boolean forcedTelevision(Context context) {
        if (!UI_MODE_TV.equals(uiMode(context))) return false;
        android.app.UiModeManager manager = (android.app.UiModeManager) context.getApplicationContext()
                .getSystemService(Context.UI_MODE_SERVICE);
        return manager == null || manager.getCurrentModeType() != Configuration.UI_MODE_TYPE_TELEVISION;
    }

    /** Hides the status and navigation bars; a swipe from the edge shows them for a moment. */
    public static void hideSystemBars(Activity activity) {
        androidx.core.view.WindowInsetsControllerCompat controller = androidx.core.view.WindowCompat
                .getInsetsController(activity.getWindow(), activity.getWindow().getDecorView());
        controller.setSystemBarsBehavior(
                androidx.core.view.WindowInsetsControllerCompat.BEHAVIOR_SHOW_TRANSIENT_BARS_BY_SWIPE);
        controller.hide(androidx.core.view.WindowInsetsCompat.Type.systemBars());
        HIDDEN_BARS.add(activity.getWindow().getDecorView());
    }

    /**
     * The windows {@link #hideSystemBars} hid the bars of, by their decor view: a screen that recreates itself gets a new
     * Window around the decor view it had, bars still hidden.
     */
    private static final java.util.Set<android.view.View> HIDDEN_BARS =
            java.util.Collections.newSetFromMap(new java.util.WeakHashMap<>());

    /**
     * Shows the bars again on a window whose bars {@link #hideSystemBars} hid: the layout is no longer the forced TV
     * one. Bars something else hid are not this method's to show.
     */
    public static void showSystemBars(Activity activity) {
        if (!HIDDEN_BARS.remove(activity.getWindow().getDecorView())) return;
        androidx.core.view.WindowCompat.getInsetsController(activity.getWindow(), activity.getWindow().getDecorView())
                .show(androidx.core.view.WindowInsetsCompat.Type.systemBars());
    }

    static String parseUiMode(String value) {
        return UI_MODE_TV.equals(value) || UI_MODE_HANDHELD.equals(value) ? value : UI_MODE_AUTO;
    }

    static int parseScale(String value) {
        if (value == null) return DEFAULT_UI_SCALE;
        try {
            int percent = Integer.parseInt(value.trim());
            for (int step : UI_SCALES) if (step == percent) return percent;
        } catch (NumberFormatException ignored) {
            // Falls through to the default.
        }
        return DEFAULT_UI_SCALE;
    }

    /** Returns an explicit Control Center scale step, or 0 for Auto / unknown. */
    static int parseControlCenterScale(String value) {
        if (value == null) return 0;
        String trimmed = value.trim();
        if (trimmed.isEmpty() || CONTROL_CENTER_SCALE_AUTO.equals(trimmed)) return 0;
        try {
            int percent = Integer.parseInt(trimmed);
            for (int step : CONTROL_CENTER_SCALES) if (step == percent) return percent;
        } catch (NumberFormatException ignored) {
            // Falls through to Auto.
        }
        return 0;
    }

    /**
     * The context with the interface type and size applied. The density is multiplied by the interface size, so a
     * screen's layout scales as a whole and not only its text; the system font size still applies on top. The width
     * and height in dp shrink to match, which is what picks the layout qualifiers (a phone at 150 % lays out like a
     * narrower phone). The interface type replaces the uiMode type bits (and so picks the -television resources and
     * the TV checks) and keeps the night bits; {@link #applyNightMode} gives the Light choice day resources.
     */
    public static Context scaled(Context context) {
        return scaled(context, false);
    }

    /**
     * {@link #scaled(Context)}, and with {@code compactOnTelevision} a screen that lays out as a TV is
     * {@link #TV_COMPACT_PERCENT} of the interface size on top (Settings' screens). A TV that reports another canvas than
     * 960x540 dp is normalised to it first ({@link ViewportScaler#factor}).
     */
    public static Context scaled(Context context, boolean compactOnTelevision) {
        Configuration override = scaledConfig(context, uiScalePercent(context), compactOnTelevision);
        return override == null ? context : context.createConfigurationContext(override);
    }

    /**
     * Wraps a streaming Activity for {@link ControlCenterDock} with the Control Center's scale and interface layout,
     * preserving the Activity's token-bound {@link android.view.WindowManager} so the dialog attaches cleanly without
     * scaling the stream activity itself.
     */
    public static Context wrapControlCenter(Activity owner, int themeResId) {
        Configuration override = scaledConfig(owner, controlCenterScalePercent(owner), false);
        if (override == null) return owner;
        ContextThemeWrapper wrapped = new ContextThemeWrapper(owner, themeResId);
        wrapped.applyOverrideConfiguration(override);
        return wrapped;
    }

    private static Configuration scaledConfig(Context context, int percent, boolean compactOnTelevision) {
        String mode = uiMode(context);
        int own = context.getResources().getConfiguration().uiMode & Configuration.UI_MODE_TYPE_MASK;
        int type = UI_MODE_TV.equals(mode) ? Configuration.UI_MODE_TYPE_TELEVISION :
                UI_MODE_HANDHELD.equals(mode) ? Configuration.UI_MODE_TYPE_NORMAL : own;
        boolean retype = type != own;
        // viewport_scale (ViewportScaler): a TV is normalised to the 960x540 dp canvas, then the user's size and the
        // compaction; a phone or handheld takes the user's size alone.
        float factor = ViewportScaler.factor(context.getResources().getConfiguration(),
                own == Configuration.UI_MODE_TYPE_TELEVISION, type == Configuration.UI_MODE_TYPE_TELEVISION,
                percent, compactOnTelevision);
        if (Math.abs(factor - 1f) < 0.001f && !retype) return null;
        Configuration config = new Configuration(context.getResources().getConfiguration());
        if (retype) config.uiMode = (config.uiMode & ~Configuration.UI_MODE_TYPE_MASK) | type;
        if (Math.abs(factor - 1f) >= 0.001f) {
            if (config.densityDpi == Configuration.DENSITY_DPI_UNDEFINED) {
                config.densityDpi = context.getResources().getDisplayMetrics().densityDpi;
            }
            config.densityDpi = Math.round(config.densityDpi * factor);
            if (config.screenWidthDp != Configuration.SCREEN_WIDTH_DP_UNDEFINED) config.screenWidthDp = Math.round(config.screenWidthDp / factor);
            if (config.screenHeightDp != Configuration.SCREEN_HEIGHT_DP_UNDEFINED) config.screenHeightDp = Math.round(config.screenHeightDp / factor);
            if (config.smallestScreenWidthDp != Configuration.SMALLEST_SCREEN_WIDTH_DP_UNDEFINED) {
                config.smallestScreenWidthDp = Math.round(config.smallestScreenWidthDp / factor);
            }
        }
        return config;
    }

    /** Everything that changes a screen's look and needs it recreated; compared before and after a settings change. */
    static String appearance(Context context) {
        return theme(PreferenceManager.getDefaultSharedPreferences(context)) + "/" + isOledBlack(context) + "/" +
                isDark(context) + "/" + isHighContrast(context) + "/" +
                isHomeArtworkEnabled(context) + "/" +
                uiScalePercent(context) + "/" + uiMode(context) + "/" + Motion.reduced(context);
    }

    static boolean affectsAppearance(String key) {
        return key == null || THEME.equals(key) || RETIRED_OLED_BLACK.equals(key) || RETIRED_ALWAYS_DARK.equals(key) ||
                HIGH_CONTRAST.equals(key) || HOME_ARTWORK.equals(key) ||
                UI_SCALE.equals(key) || UI_MODE.equals(key) || Motion.REDUCE_MOTION.equals(key);
    }

    /**
     * The night palette whatever the system says; OLED black is a darker variant of it. A TV always has it: its screens
     * draw on the dark TV canvas (tv_canvas), where the day palette's dark text could not be read,
     * and a TV whose system theme is light (a Shield) would otherwise get exactly that. The Light choice says the same
     * on a TV, where the day palette is not safe to draw, as System does there.
     */
    public static boolean isDark(Context context) {
        PluginContext look = PluginContext.of(context);
        if (look != null) return !look.day;
        if (isOledBlack(context)) return true;
        String theme = theme(PreferenceManager.getDefaultSharedPreferences(context));
        if (THEME_LIGHT.equals(theme)) return isTelevision(context);
        return isTelevision(context) || THEME_DARK.equals(theme);
    }

    /** Whether the context lays out as a TV: a TV, or the TV interface chosen in Settings (see {@link #scaled}). */
    static boolean isTelevision(Context context) {
        return (context.getResources().getConfiguration().uiMode & Configuration.UI_MODE_TYPE_MASK)
                == Configuration.UI_MODE_TYPE_TELEVISION;
    }

    /** Theme for the app's own screens. The stream activity is always dark and only takes black surfaces. */
    public static void apply(Activity activity) {
        if (isOledBlack(activity)) activity.setTheme(R.style.OledBlackTheme);
        else if (isDark(activity) && !(activity instanceof StreamWindow)) activity.setTheme(R.style.DarkTheme);
        // The stream and its menu keep their own look: only the app's face goes on it.
        if (activity instanceof StreamWindow) applyFace(activity);
        else applyOverlays(activity, activity.getTheme());
    }

    /**
     * Whether the bundled Figtree (Latin-1) has the language's letters. Elsewhere the whole interface keeps the system
     * face, so a word never mixes two fonts. Same list as the desktop client's.
     */
    public static boolean figtreeCovers(java.util.Locale locale) {
        if (locale == null) return true;
        switch (locale.getLanguage()) {
            case "pl": case "tr": case "vi": case "ru": case "uk": case "ja": case "ko": case "zh":
                return false;
            default:
                return true;
        }
    }

    /** The interface's regular weight, for text that is drawn or styled in code. */
    public static android.graphics.Typeface face(Context context) {
        return face(context, R.font.nj_face, android.graphics.Typeface.DEFAULT);
    }

    /** Its semibold: names, buttons, labels. */
    public static android.graphics.Typeface strongFace(Context context) {
        return face(context, R.font.nj_face_strong, android.graphics.Typeface.create("sans-serif-medium", android.graphics.Typeface.NORMAL));
    }

    /** Its bold: titles and headings. */
    public static android.graphics.Typeface boldFace(Context context) {
        return face(context, R.font.nj_face_bold, android.graphics.Typeface.DEFAULT_BOLD);
    }

    /** The regular weight, or the semibold for a {@code line}, with figures of one width: the stats over a stream. */
    static android.graphics.Typeface hudFace(Context context, boolean line) {
        return line ? face(context, R.font.figtree_hud_600, android.graphics.Typeface.create("sans-serif-medium", android.graphics.Typeface.NORMAL))
                : face(context, R.font.figtree_hud, android.graphics.Typeface.DEFAULT);
    }

    private static android.graphics.Typeface face(Context context, int font, android.graphics.Typeface system) {
        if (!hasFigtree(context)) return system;
        try {
            android.graphics.Typeface face = androidx.core.content.res.ResourcesCompat.getFont(context, font);
            return face != null ? face : system;
        } catch (android.content.res.Resources.NotFoundException e) {
            return system;
        }
    }

    /** Robolectric's native graphics cannot build a font family from a resource, so unit tests keep the system face. */
    private static boolean hasFigtree(Context context) {
        return context != null && !"robolectric".equals(android.os.Build.FINGERPRINT)
                && figtreeCovers(androidx.core.os.ConfigurationCompat.getLocales(context.getResources().getConfiguration()).get(0));
    }

    /** The interface's face for a window with a theme of its own, whose styles name the system one. Before its views are made. */
    public static void applyFace(Context context) {
        if (hasFigtree(context)) context.getTheme().applyStyle(R.style.ThemeOverlay_Nightjar_Figtree, true);
    }

    /** {@code context} in the app's own look, for a window that can open over any screen, a stream's too. */
    public static Context wrapped(Context context) {
        ContextThemeWrapper wrapped = new ContextThemeWrapper(context, isOledBlack(context) ? R.style.OledBlackTheme
                : isDark(context) ? R.style.DarkTheme : R.style.AppTheme);
        applyOverlays(context, wrapped.getTheme());
        return wrapped;
    }

    /** The look of an app screen; the design's tokens come in these sets. High contrast wins over everything. */
    public enum Look { NIGHT, DAY, OLED, HIGH_CONTRAST }

    public static Look look(Context context) {
        if (isHighContrast(context)) return Look.HIGH_CONTRAST;
        if (isOledBlack(context)) return Look.OLED;
        return !isDark(context) && context.getResources().getBoolean(R.bool.light_system_bars) ? Look.DAY : Look.NIGHT;
    }

    /** Whether {@link #applyNightMode} set AppCompat's night mode for the Light choice. */
    private static boolean lightNightMode;

    /**
     * The night mode the theme asks AppCompat for: Light is the day resources even on a device whose system is dark.
     * Every other choice follows the system; Dark and OLED draw their own look over it. A mode set by someone else,
     * such as the demo screenshots' forced day, is left alone.
     */
    static void applyNightMode(Context context) {
        boolean light = THEME_LIGHT.equals(theme(PreferenceManager.getDefaultSharedPreferences(context)));
        if (light) {
            lightNightMode = true;
            if (AppCompatDelegate.getDefaultNightMode() != AppCompatDelegate.MODE_NIGHT_NO) {
                AppCompatDelegate.setDefaultNightMode(AppCompatDelegate.MODE_NIGHT_NO);
            }
        } else if (lightNightMode) {
            lightNightMode = false;
            AppCompatDelegate.setDefaultNightMode(AppCompatDelegate.MODE_NIGHT_FOLLOW_SYSTEM);
        }
    }

    /** The overlays {@link #apply} puts on an app screen's theme. */
    static void applyOverlays(Context context, android.content.res.Resources.Theme theme) {
        // OledBlackTheme is the stream's too, so it names no window animation: the app's screens get theirs here.
        if (isOledBlack(context)) theme.applyStyle(R.style.ThemeOverlay_Nightjar_WindowAnimation, true);
        if (hasFigtree(context)) theme.applyStyle(R.style.ThemeOverlay_Nightjar_Figtree, true);
        boolean highContrast = isHighContrast(context);
        boolean reduced = Motion.reduced(context);
        if (highContrast) theme.applyStyle(R.style.ThemeOverlay_Nightjar_HighContrast, true);
        if (reduced) {
            theme.applyStyle(highContrast ? R.style.ThemeOverlay_Nightjar_HighContrast_ReducedMotion :
                    R.style.ThemeOverlay_Nightjar_ReducedMotion, true);
        }
    }

    /**
     * The theme {@link #apply} gives a TV's app screen, for views of a screen that keep their own context
     * (NightjarActivity.fullSizeContext): a TV is always dark ({@link #isDark}).
     */
    static int televisionTheme(Context context) {
        return isOledBlack(context) ? R.style.OledBlackTheme : R.style.DarkTheme;
    }
}
