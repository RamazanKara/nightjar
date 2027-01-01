package com.limelight.ui;

import android.content.Context;
import android.content.SharedPreferences;
import android.content.pm.PackageManager;
import android.content.res.Configuration;
import android.provider.Settings;
import android.view.InputDevice;

import com.limelight.R;

import java.util.ArrayList;
import java.util.List;

/**
 * The line that tells how to get to the stream menu and out of the game, on the connecting screen and once over the first
 * game: with what is in the hand, a controller's menu combination, a keyboard's shortcut, or this device's Back.
 */
public final class StreamMenuHint {
    static final String PREFERENCES = "FirstRun";
    private static final String GAME_MODE_SEEN = "tv_game_picture_mode_seen";
    static final String SEEN = "stream_menu_hint_seen";
    static final String SHOWN = "stream_menu_hint_shown";
    /** How long the hint stays, and how long in sight is enough for no other game to say it. */
    public static final long SHOW_MS = 10000, READ_MS = 2000;

    /** How this device reaches Back while a stream hides the system bars. */
    public enum Back { GESTURE, BUTTONS, REMOTE }

    private StreamMenuHint() {
    }

    /** The menu was opened once, or the line tapped away: the connecting screen stops saying it too. */
    public static boolean seen(Context context) {
        return preferences(context).getBoolean(SEEN, false);
    }

    /** Whether a game is still to say it: the first one does, no other. */
    public static boolean due(Context context) {
        return !seen(context) && !preferences(context).getBoolean(SHOWN, false);
    }

    public static void markShown(Context context) {
        preferences(context).edit().putBoolean(SHOWN, true).apply();
    }

    /** On Android 9 the TV may need Game mode selected by hand (nightjar#487). */
    public static boolean manualGameMode(Context context) {
        return !context.getResources().getBoolean(R.bool.legacy_game_flag)
                && (context.getResources().getConfiguration().uiMode & Configuration.UI_MODE_TYPE_MASK)
                == Configuration.UI_MODE_TYPE_TELEVISION;
    }

    public static void suggestGameMode(Context context, StreamMessages messages) {
        if (manualGameMode(context) && !preferences(context).getBoolean(GAME_MODE_SEEN, false)) {
            messages.follow(context.getString(R.string.tv_game_picture_mode),
                    () -> preferences(context).edit().putBoolean(GAME_MODE_SEEN, true).apply());
        }
    }

    public static void markSeen(Context context) {
        preferences(context).edit().putBoolean(SEEN, true).apply();
    }

    private static SharedPreferences preferences(Context context) {
        return context.getSharedPreferences(PREFERENCES, Context.MODE_PRIVATE);
    }

    /** The ways to open the menu, as string resources, the device's Back first. */
    static List<Integer> methods(Back back, boolean controller, boolean keyboard) {
        List<Integer> methods = new ArrayList<>();
        methods.add(back == Back.GESTURE ? R.string.stream_menu_hint_swipe :
                back == Back.BUTTONS ? R.string.stream_menu_hint_buttons : R.string.stream_menu_hint_back);
        if (controller) methods.add(R.string.stream_menu_hint_controller);
        if (keyboard) methods.add(R.string.stream_menu_hint_keyboard);
        return methods;
    }

    /**
     * The chosen "Buttons to show/hide the Control Center" ({@code menuCombo}, beside the quit combo {@code quitCombo}) as
     * its list names it, spaced for the hint: "Start + Select + LB + RB". Null when it opens nothing: Unset, or the
     * quit combo's.
     */
    public static String comboLabel(Context context, String menuCombo, String quitCombo) {
        if (com.limelight.nvstream.jni.NightjarInputJni.menuComboMask(menuCombo, quitCombo) == 0) return null;
        String[] names = context.getResources().getStringArray(R.array.gamepad_menu_combo_names);
        String[] values = context.getResources().getStringArray(R.array.gamepad_menu_combo_values);
        int at = java.util.Arrays.asList(values).indexOf(menuCombo);
        // A missing or unknown value works as the default does (nightjar-policy menu_combo_mask).
        if (at < 0) at = java.util.Arrays.asList(values).indexOf(com.limelight.preferences.PreferenceConfiguration.DEFAULT_GAMEPAD_MENU_COMBO);
        return names[at].replace("+", " + ");
    }

    /** {@link #text(Context, Back, String, String)} with the default menu combo when {@code controller}. */
    public static String text(Context context, Back back, boolean controller, String keyboardChord) {
        return text(context, back, controller ? comboLabel(context,
                com.limelight.preferences.PreferenceConfiguration.DEFAULT_GAMEPAD_MENU_COMBO, "off") : null, keyboardChord);
    }

    /**
     * "To open the Control Center, swipe back from the screen edge or press Start + Select + LB + RB on the controller."
     * {@code controllerCombo} is the controller's ({@link #comboLabel}), null for none (no controller, or Unset);
     * {@code keyboardChord} is the Control Center's hotkey as the user bound it, null for none (no keyboard, or turned off).
     */
    public static String text(Context context, Back back, String controllerCombo, String keyboardChord) {
        List<Integer> methods = methods(back, controllerCombo != null, keyboardChord != null);
        String joined = context.getString(methods.get(0));
        for (int i = 1; i < methods.size(); i++) {
            int method = methods.get(i);
            String next = method == R.string.stream_menu_hint_keyboard ? context.getString(method, keyboardChord)
                    : method == R.string.stream_menu_hint_controller ? context.getString(method, controllerCombo)
                    : context.getString(method);
            joined = i == methods.size() - 1 ? context.getString(R.string.stream_menu_hint_or, joined, next) :
                    context.getString(R.string.stream_menu_hint_list, joined, next);
        }
        return context.getString(R.string.stream_menu_hint, joined);
    }

    /**
     * "For the menu or to leave, press Back.": one way only, the one in the {@code hand}, null while nothing was pressed yet. A
     * controller whose combination opens nothing, and a keyboard whose hotkey is off, leave the device's Back.
     */
    public static String inHand(Context context, InputSource hand, boolean controller, String menuCombo, String quitCombo) {
        String way = null;
        if (controller && (hand == InputSource.PAD || hand == null)) {
            String combo = comboLabel(context, menuCombo, quitCombo);
            if (combo != null) way = context.getString(R.string.stream_menu_hint_controller, combo);
        } else if (hand == InputSource.KEYBOARD) {
            String chord = com.limelight.binding.input.StreamHotkeys.streamMenuLabel(context,
                    android.preference.PreferenceManager.getDefaultSharedPreferences(context));
            if (chord != null) way = context.getString(R.string.stream_menu_hint_keyboard, chord);
        }
        if (way == null) way = backMethod(context);
        return context.getString(R.string.stream_menu_hint_first, way);
    }

    /** The hint for the inputs this device has right now, with the chosen menu combo (and the quit combo beside it). */
    public static String text(Context context, boolean controller, String menuCombo, String quitCombo) {
        String chord = hasKeyboard() ? com.limelight.binding.input.StreamHotkeys.streamMenuLabel(context,
                android.preference.PreferenceManager.getDefaultSharedPreferences(context)) : null;
        return text(context, back(context), controller ? comboLabel(context, menuCombo, quitCombo) : null, chord);
    }

    /** The way to go back on this screen while the system bars are hidden. */
    public static String backMethod(Context context) {
        return context.getString(methods(back(context), false, false).get(0));
    }

    static Back back(Context context) {
        int uiMode = context.getResources().getConfiguration().uiMode & Configuration.UI_MODE_TYPE_MASK;
        PackageManager pm = context.getPackageManager();
        if (uiMode == Configuration.UI_MODE_TYPE_TELEVISION
                || pm.hasSystemFeature(PackageManager.FEATURE_LEANBACK)
                || !pm.hasSystemFeature(PackageManager.FEATURE_TOUCHSCREEN)) {
            return Back.REMOTE;
        }
        int mode = -1;
        try {
            // Android 10 added gesture navigation and this setting with it.
            mode = Settings.Secure.getInt(context.getContentResolver(), "navigation_mode", -1);
        } catch (SecurityException ignored) {
        }
        // 2 is gesture navigation; 0 and 1 show Back as a button once the bar is swiped in.
        return mode == 2 ? Back.GESTURE : Back.BUTTONS;
    }

    /**
     * Top centre of the stream, below a camera cutout the parent's padding leaves uncovered, below
     * the performance overlay when that sits at the top too and shares the hint's columns, and clear
     * of any visible on-screen touch controls.
     */
    public static void place(android.view.View hint, android.view.View overlay) {
        place(hint, overlay, null);
    }

    public static void place(android.view.View hint, android.view.View overlay, OverlayPlacement.Obstacles obstacles) {
        android.view.View parent = (android.view.View) hint.getParent();
        androidx.core.view.WindowInsetsCompat insets = androidx.core.view.ViewCompat.getRootWindowInsets(parent);
        int cutout = insets == null ? 0 :
                insets.getInsets(androidx.core.view.WindowInsetsCompat.Type.displayCutout()).top;
        int padTop = parent.getPaddingTop();
        int margin = Math.round(16 * hint.getResources().getDisplayMetrics().density);
        int gap = margin / 2;
        int top = Math.max(0, cutout - padTop) + margin;
        android.widget.FrameLayout.LayoutParams overlayParams =
                (android.widget.FrameLayout.LayoutParams) overlay.getLayoutParams();
        boolean overlayTop = overlay.getVisibility() == android.view.View.VISIBLE &&
                (overlayParams.gravity & android.view.Gravity.VERTICAL_GRAVITY_MASK) == android.view.Gravity.TOP;
        // Before the first layout the hint's columns are unknown; a wide screen still centres it over a
        // top-start overlay, so only columns known to be apart keep it at the top.
        boolean sharesColumns = hint.getWidth() == 0 || overlay.getWidth() == 0 ||
                (hint.getLeft() < overlay.getRight() && overlay.getLeft() < hint.getRight());
        if (overlayTop && sharesColumns) {
            top = Math.max(top, overlayParams.topMargin + overlay.getHeight() + gap);
        }
        if (obstacles != null && hint.getWidth() > 0 && hint.getHeight() > 0 && parent.getHeight() > 0) {
            List<android.graphics.Rect> rects = new ArrayList<>();
            obstacles.collect(rects);
            if (overlayTop && overlay.getWidth() > 0 && overlay.getHeight() > 0) {
                int overlayTopY = padTop + overlayParams.topMargin;
                rects.add(new android.graphics.Rect(overlay.getLeft(), overlayTopY,
                        overlay.getRight(), overlayTopY + overlay.getHeight()));
            }
            int left = hint.getLeft();
            int right = hint.getRight();
            int height = hint.getHeight();
            int maxTop = Math.max(top, parent.getHeight() - parent.getPaddingBottom() - padTop - height - margin);
            boolean moved;
            int guard = 0;
            do {
                moved = false;
                for (android.graphics.Rect r : rects) {
                    int hintTop = padTop + top;
                    if (left < r.right && r.left < right && hintTop < r.bottom && r.top < hintTop + height) {
                        int next = Math.min(maxTop, r.bottom - padTop + gap);
                        if (next > top) {
                            top = next;
                            moved = true;
                        }
                    }
                }
            } while (moved && ++guard <= rects.size());
        }
        android.widget.FrameLayout.LayoutParams params = (android.widget.FrameLayout.LayoutParams) hint.getLayoutParams();
        if (params.topMargin != top) {
            params.topMargin = top;
            hint.setLayoutParams(params);
        }
    }

    /** A gamepad that Android reports; pads the USB driver owns are counted by the stream. */
    public static boolean hasGamepad() {
        for (int id : InputDevice.getDeviceIds()) {
            InputDevice device = InputDevice.getDevice(id);
            if (device != null && isPad(device)) return true;
        }
        return false;
    }

    static boolean isPad(InputDevice device) {
        if (device.isVirtual()) return false;
        int api = android.os.Build.VERSION.SDK_INT, sources = device.getSources();
        // A TV's Bluetooth remote can claim to be a joystick and has no stick.
        if (!com.limelight.binding.input.ControllerHandler.isController(device)) sources &= ~InputDevice.SOURCE_JOYSTICK;
        // A TV remote outside the TV can claim the gamepad bit too, some even with a face button.
        return isPad(sources, api, api >= android.os.Build.VERSION_CODES.Q && device.isExternal()
                && !com.limelight.binding.input.ControllerHandler.looksLikeRemote(device));
    }

    /**
     * A pad has axes, or the gamepad bit on a device plugged in or paired from outside: some report no axes. A TV's built-in
     * {@code virtual-search} claims the gamepad bit next to its keyboard and D-pad, with no remote behind it but the one in the
     * hand. Before API 29 nothing tells the two apart, so only axes count there.
     */
    static boolean isPad(int sources, int api, boolean external) {
        if ((sources & InputDevice.SOURCE_JOYSTICK) == InputDevice.SOURCE_JOYSTICK) return true;
        return api >= android.os.Build.VERSION_CODES.Q && external
                && (sources & InputDevice.SOURCE_GAMEPAD) == InputDevice.SOURCE_GAMEPAD;
    }

    static boolean hasKeyboard() {
        for (int id : InputDevice.getDeviceIds()) {
            InputDevice device = InputDevice.getDevice(id);
            if (device != null && !device.isVirtual() && device.getKeyboardType() == InputDevice.KEYBOARD_TYPE_ALPHABETIC &&
                    (android.os.Build.VERSION.SDK_INT < android.os.Build.VERSION_CODES.Q || device.isExternal())) {
                return true;
            }
        }
        return false;
    }
}
