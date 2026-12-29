/**
 * Optional pictures of the settings' Controller page, each part of it, on a phone, a tablet and a TV. Set NIGHTJAR_PREVIEW_OUTPUT to capture PNGs.
 */
package com.limelight.preferences;

import android.app.Application;
import android.content.Intent;
import android.preference.PreferenceManager;
import android.util.DisplayMetrics;
import android.view.MotionEvent;
import android.widget.ListView;

import com.limelight.ui.AppTheme;
import com.limelight.ui.ControllerPart;
import com.limelight.ui.ControllerPartView;
import com.limelight.ui.ScreenShots;

import org.junit.After;
import org.junit.Test;
import org.junit.runner.RunWith;
import org.robolectric.Robolectric;
import org.robolectric.RobolectricTestRunner;
import org.robolectric.RuntimeEnvironment;
import org.robolectric.android.controller.ActivityController;
import org.robolectric.annotation.Config;
import org.robolectric.annotation.GraphicsMode;

import java.io.File;
import java.io.IOException;

@RunWith(RobolectricTestRunner.class)
@Config(sdk = 34, application = Application.class,
        shadows = com.limelight.PcViewLifecycleTest.NoNativeMoonBridge.class,
        instrumentedPackages = {"com.limelight.nvstream.jni", "com.limelight.binding.video"})
@GraphicsMode(GraphicsMode.Mode.NATIVE)
public class ControllerStudioPreviewTest {
    private static final String PHONE = "w393dp-h851dp-port-night-xhdpi", TV = "w960dp-h540dp-land-television-night-xhdpi";

    @After public void forget() {
        PreferenceManager.getDefaultSharedPreferences(RuntimeEnvironment.getApplication()).edit().clear().commit();
        RuntimeEnvironment.setFontScale(1);
    }

    @Test @Config(qualifiers = PHONE)
    public void phone() throws IOException {
        for (ControllerPart part : ControllerPart.values()) page("phone-" + name(part), part, false);
        page("phone-rows", ControllerPart.STICKS, true);
    }

    @Test @Config(qualifiers = "w1280dp-h800dp-land-night-mdpi")
    public void tablet() throws IOException {
        page("tablet-sticks", ControllerPart.STICKS, false);
        page("tablet-buttons", ControllerPart.BUTTONS, false);
    }

    @Test @Config(qualifiers = TV)
    public void tv() throws IOException {
        for (ControllerPart part : ControllerPart.values()) page("tv-" + name(part), part, false);
        page("tv-rows", ControllerPart.TRIGGERS, true);
    }

    @Test @Config(qualifiers = "de-" + PHONE)
    public void germanLargeText() throws IOException {
        RuntimeEnvironment.setFontScale(1.5f);
        page("phone-de-large", ControllerPart.VIBRATION, false);
        page("phone-de-large-rows", ControllerPart.VIBRATION, true);
    }

    @Test @Config(qualifiers = "w393dp-h851dp-port-notnight-xhdpi")
    public void day() throws IOException {
        store().putString(AppTheme.THEME, AppTheme.THEME_LIGHT).commit();
        page("phone-day", ControllerPart.STICKS, false);
        page("phone-day-triggers", ControllerPart.TRIGGERS, false);
        page("phone-day-vibration", ControllerPart.VIBRATION, false);
    }

    @Test @Config(qualifiers = TV)
    public void highContrast() throws IOException {
        store().putBoolean(AppTheme.HIGH_CONTRAST, true).commit();
        page("tv-contrast", ControllerPart.STICKS, false);
        page("tv-contrast-vibration", ControllerPart.VIBRATION, false);
    }

    @Test @Config(qualifiers = PHONE)
    public void highContrastPhone() throws IOException {
        store().putBoolean(AppTheme.HIGH_CONTRAST, true).commit();
        page("phone-contrast-vibration", ControllerPart.VIBRATION, false);
    }

    /** The dead zone's dialog, which is where a remote sets it. */
    @Test @Config(qualifiers = TV)
    public void dialog() throws IOException {
        File directory = ScreenShots.directory("controller");
        try (ActivityController<StreamSettings> controller = open(ControllerPart.TRIGGERS)) {
            StreamSettings screen = controller.get();
            ((SeekBarPreference) ((StreamSettingsFragment) SettingsStructureTest.shown(screen)).findPreference("seekbar_trigger_deadzone"))
                    .showDialog(null);
            SettingsStructureTest.settle(screen);
            DisplayMetrics size = screen.getResources().getDisplayMetrics();
            ScreenShots.capture(screen, org.robolectric.shadows.ShadowDialog.getLatestDialog(), size.widthPixels, size.heightPixels,
                    new File(directory, "tv-dialog.png"));
        }
    }

    private static String name(ControllerPart part) {
        return part.name().toLowerCase(java.util.Locale.ROOT);
    }

    private static android.content.SharedPreferences.Editor store() {
        return PreferenceManager.getDefaultSharedPreferences(RuntimeEnvironment.getApplication()).edit();
    }

    private static ActivityController<StreamSettings> open(ControllerPart part) {
        store().putInt("seekbar_stick_outer_deadzone", 12).putInt("seekbar_trigger_deadzone", 18)
                .putString("list_rumble_feel", "strong").putBoolean("checkbox_flip_face_buttons", true).commit();
        Intent intent = StreamSettings.intent(RuntimeEnvironment.getApplication(), StreamSettings.CONTROLLER_SECTION, null);
        ActivityController<StreamSettings> controller = Robolectric.buildActivity(StreamSettings.class, intent);
        controller.get().controllerPart = part;
        return controller.setup().visible();
    }

    private static void page(String name, ControllerPart part, boolean rows) throws IOException {
        File directory = ScreenShots.directory("controller");
        try (ActivityController<StreamSettings> controller = open(part)) {
            StreamSettings screen = controller.get();
            boolean tv = name.startsWith("tv");
            if (tv) com.limelight.ui.TvScreensPreviewTest.leaveTouchMode(screen);
            SettingsStructureTest.settle(screen);
            DisplayMetrics size = screen.getResources().getDisplayMetrics();
            ScreenShots.fit(screen, size.widthPixels, size.heightPixels);
            ListView list = SettingsStructureTest.shown(screen).getView().findViewById(android.R.id.list);
            ControllerPartView view = ControllerPartsTest.find(list, ControllerPartView.class);
            // A finger on the part's view, to show what the player does next to what the game gets.
            if (!rows && view != null && (part == ControllerPart.STICKS || part == ControllerPart.TRIGGERS)) {
                float x = view.getWidth() * (part == ControllerPart.STICKS ? .74f : .55f), y = view.getHeight() * (part == ControllerPart.STICKS ? .66f : .2f);
                view.dispatchTouchEvent(MotionEvent.obtain(1, 1, MotionEvent.ACTION_DOWN, x, y, 0));
            }
            if (rows && !tv) list.scrollListBy(size.heightPixels / 2);
            if (tv) {
                screen.focusContentPane(list);
                SettingsStructureTest.settle(screen);
                if (!rows) com.limelight.ui.TvScreensPreviewTest.key(screen, android.view.KeyEvent.KEYCODE_DPAD_UP);
            }
            SettingsStructureTest.settle(screen);
            ScreenShots.capture(screen, size.widthPixels, size.heightPixels, new File(directory, name + ".png"));
        }
    }
}
