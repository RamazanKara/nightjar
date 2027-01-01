package com.limelight.preferences;

import static org.junit.Assert.assertEquals;
import static org.junit.Assert.assertTrue;

import android.app.Activity;
import android.app.Application;
import android.os.Looper;
import android.preference.PreferenceManager;
import android.util.DisplayMetrics;
import android.view.View;

import com.google.android.material.button.MaterialButton;
import com.limelight.R;
import com.limelight.binding.input.ConnectedPlayers;
import com.limelight.binding.input.ControllerPreparationTestSupport;
import com.limelight.binding.input.PlayerSource;
import com.limelight.nvstream.jni.NightjarInputJni;
import com.limelight.ui.ActionSheet;
import com.limelight.ui.ScreenShots;

import org.junit.After;
import org.junit.Before;
import org.junit.Test;
import org.junit.runner.RunWith;
import org.robolectric.Robolectric;
import org.robolectric.RobolectricTestRunner;
import org.robolectric.Shadows;
import org.robolectric.annotation.Config;
import org.robolectric.annotation.GraphicsMode;

import java.io.File;
import java.time.Duration;
import java.util.ArrayList;
import java.util.Arrays;
import java.util.List;

/** Who is Player 1 before a stream: Android's controllers in the sheet of the Controller settings. */
@RunWith(RobolectricTestRunner.class)
@GraphicsMode(GraphicsMode.Mode.NATIVE)
@Config(sdk = 34, application = Application.class, qualifiers = "w393dp-h852dp-port-xxhdpi")
public class PlayerOrderSheetTest {
    @Before @After public void nobodyChose() { NightjarInputJni.playersResetForTests(); }

    private static ActionSheet show(Activity activity, String... names) {
        activity.setTheme(R.style.AppTheme);
        // The made-up controllers have no motors to ask.
        PreferenceManager.getDefaultSharedPreferences(activity).edit().putString("list_rumble_feel", "off").commit();
        int id = 2;
        for (String name : names) ControllerPreparationTestSupport.addJoypad(activity, id++, name);
        return PlayerOrderSheet.show(activity, () -> { });
    }

    private static List<String> players(Activity activity) {
        List<String> out = new ArrayList<>();
        for (PlayerSource.Row row : new ConnectedPlayers(activity).rows()) out.add(row.player + " " + row.name);
        return out;
    }

    private static MaterialButton line(ActionSheet sheet, String title) {
        ArrayList<View> found = new ArrayList<>();
        sheet.getWindow().getDecorView().findViewsWithText(found, title, View.FIND_VIEWS_WITH_TEXT);
        return (MaterialButton) found.get(0);
    }

    @Test public void aPressDecidesTheNextStreamsPlayers() {
        try (var controller = Robolectric.buildActivity(Activity.class).setup().visible()) {
            Activity activity = controller.get();
            ActionSheet sheet = show(activity, "First", "Second", "Third");
            assertTrue(line(sheet, "Player 3: Third").getText().toString().contains("Make Player 1"));
            assertEquals("Player 1: First", line(sheet, "Player 1: First").getText().toString());
            assertEquals("android.widget.TextView",
                    line(sheet, "Player 1: First").createAccessibilityNodeInfo().getClassName().toString());
            line(sheet, "Player 3: Third").performClick();
            assertEquals(Arrays.asList("0 Third", "1 Second", "2 First"), players(activity));
            assertEquals("Player 1: Third\nPlayer 2: Second\nPlayer 3: First", PlayerOrderSheet.summary(activity).toString());
            sheet.dismiss();
        }
    }

    @Test public void theOpenSheetFollowsHotplug() {
        try (var controller = Robolectric.buildActivity(Activity.class).setup().visible()) {
            Activity activity = controller.get();
            ActionSheet sheet = show(activity, "First", "Second");
            ControllerPreparationTestSupport.addJoypad(activity, 4, "Third");
            // Robolectric adds the device to the table without sending a device callback.
            activity.sendBroadcast(new android.content.Intent(android.hardware.usb.UsbManager.ACTION_USB_DEVICE_ATTACHED));
            Shadows.shadowOf(Looper.getMainLooper()).idle();
            line(sheet, "Player 3: Third").performClick();
            assertEquals("Player 1: Third", line(sheet, "Player 1: Third").getText().toString());
            sheet.dismiss();
        }
    }

    @Test public void theHeadingAndHelpNameTheFirstPhysicalPlayer() {
        try (var controller = Robolectric.buildActivity(Activity.class).setup().visible()) {
            Activity activity = controller.get();
            PreferenceManager.getDefaultSharedPreferences(activity).edit()
                    .putBoolean("checkbox_multi_controller", true)
                    .putBoolean("checkbox_show_onscreen_controls", true)
                    .putBoolean("checkbox_onscreen_own_player", true).commit();
            ActionSheet sheet = show(activity, "First", "Second");
            assertEquals("Who is Player 2", PlayerOrderSheet.title(activity));
            assertTrue(sheet.subtitle().getText().toString().contains("Player 2"));
            assertEquals("Player 2: First", line(sheet, "Player 2: First").getText().toString());
            sheet.dismiss();
        }
    }

    @Test @Config(qualifiers = "ja") public void japaneseTitleUsesTheSamePunctuation() {
        try (var controller = Robolectric.buildActivity(Activity.class).setup()) {
            assertEquals("プレイヤー1は誰", PlayerOrderSheet.title(controller.get()));
        }
    }

    private void picture(String name) throws Exception {
        File directory = ScreenShots.directory("players");
        try (var controller = Robolectric.buildActivity(Activity.class).setup().visible()) {
            Activity activity = controller.get();
            ActionSheet sheet = show(activity, "DualSense Wireless Controller", "Xbox Wireless Controller", "Pro Controller");
            Shadows.shadowOf(Looper.getMainLooper()).idle();
            MaterialButton second = line(sheet, "Player 2:");
            // The window takes its focus once it is laid out.
            second.requestFocusFromTouch();
            Shadows.shadowOf(Looper.getMainLooper()).idleFor(Duration.ofMillis(600));
            assertTrue("the ring is on a line", second.isFocused());
            DisplayMetrics size = activity.getResources().getDisplayMetrics();
            ScreenShots.capture(activity, sheet, size.widthPixels, size.heightPixels,
                    new File(directory, "android-settings-" + name + ".png"));
            sheet.dismiss();
        }
    }

    @Test public void picturePhone() throws Exception { picture("phone"); }

    @Test @Config(qualifiers = "w852dp-h393dp-land-xxhdpi") public void picturePhoneOnItsSide() throws Exception { picture("phone-side"); }

    @Test @Config(qualifiers = "w786dp-h884dp-port-xhdpi") public void pictureOpenedFold() throws Exception { picture("fold-open"); }

    @Test @Config(qualifiers = "w960dp-h540dp-land-television-night-xhdpi") public void pictureTelevision() throws Exception { picture("tv"); }
}
