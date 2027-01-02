package com.limelight.preferences;

import android.app.Application;
import android.content.pm.PackageManager;
import android.preference.PreferenceManager;
import android.util.DisplayMetrics;
import android.view.View;

import androidx.appcompat.app.AlertDialog;

import com.limelight.binding.input.PadCombos;
import com.limelight.nvstream.input.ControllerPacket;
import com.limelight.ui.InputSource;
import com.limelight.ui.ScreenShots;

import org.junit.After;
import org.junit.Before;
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

import static org.junit.Assert.*;
import static org.robolectric.Shadows.shadowOf;

/**
 * Optional native-graphics Robolectric screenshots of the real Android {@link ControllerButtonCombosActivity}
 * (phone portrait, unfolded Fold, and TV with remote focus visible, each with saved list and Add combination open).
 * Set {@code NIGHTJAR_PREVIEW_OUTPUT} to a directory to capture PNGs.
 */
@RunWith(RobolectricTestRunner.class)
@GraphicsMode(GraphicsMode.Mode.NATIVE)
@Config(sdk = 34, application = Application.class,
        shadows = com.limelight.PcViewLifecycleTest.NoNativeMoonBridge.class,
        instrumentedPackages = "com.limelight.nvstream.jni")
public class ControllerButtonCombosPreviewTest {
    private static final int P1 = ControllerPacket.PADDLE1_FLAG;
    private static final int P2 = ControllerPacket.PADDLE2_FLAG;
    private static final int P3 = ControllerPacket.PADDLE3_FLAG;
    private static final int P4 = ControllerPacket.PADDLE4_FLAG;

    private final Application app = RuntimeEnvironment.getApplication();

    @Before
    public void reset() {
        PreferenceManager.getDefaultSharedPreferences(app).edit().clear().commit();
        InputSource.remember(InputSource.NONE);
    }

    @After
    public void cleanup() {
        PreferenceManager.getDefaultSharedPreferences(app).edit().clear().commit();
        InputSource.remember(InputSource.NONE);
    }

    @Test @Config(qualifiers = "en-w393dp-h851dp-port-night-xhdpi")
    public void phonePortraitListAndAdd() throws IOException {
        captureForm("android-phone", true, 0, 0, "");
    }

    @Test @Config(qualifiers = "en-w673dp-h841dp-port-night-xhdpi")
    public void unfoldedFoldListAndAdd() throws IOException {
        captureForm("android-fold", true, 0x28DE, 0x1302, "Steam Controller");
    }

    @Test @Config(qualifiers = "en-w960dp-h540dp-land-television-night-mdpi")
    public void tvRemoteListAndAdd() throws IOException {
        captureForm("android-tv", false, 0x045E, 0x0B05, "Xbox Elite Wireless Controller Series 2");
    }

    private void captureForm(String prefix, boolean touch, int vendor, int product, String padName) throws IOException {
        File dir = ScreenShots.directory("pad-combos");
        shadowOf(app.getPackageManager()).setSystemFeature(PackageManager.FEATURE_TOUCHSCREEN, touch);
        InputSource.remember(touch ? InputSource.TOUCH : InputSource.REMOTE);

        int paddleStyle = PadCombos.paddleStyle(vendor, product, padName);
        assertTrue(PadCombos.add(app, P1 | P2, 0, vendor, paddleStyle).ok);
        assertTrue(PadCombos.add(app, P3 | P4, 1, vendor, paddleStyle).ok);

        try (ActivityController<ControllerButtonCombosActivity> ctrl =
                     Robolectric.buildActivity(ControllerButtonCombosActivity.class).setup().visible()) {
            ControllerButtonCombosActivity activity = ctrl.get();
            activity.setControllerIdentityForTest(vendor, product, padName);
            String firstLabel = PadCombos.formatButtons(P1 | P2, vendor, paddleStyle);
            activity.showRecognised(firstLabel, "Guide");

            DisplayMetrics dm = activity.getResources().getDisplayMetrics();
            int w = Math.round(activity.getResources().getConfiguration().screenWidthDp * dm.density);
            int h = Math.round(activity.getResources().getConfiguration().screenHeightDp * dm.density);

            if (!touch && !activity.removeButtonsForTest().isEmpty()) {
                // Ensure the TV remote focus ring is drawn on the first row's Remove button.
                View firstRemove = activity.removeButtonsForTest().get(0);
                firstRemove.setFocusableInTouchMode(true);
                firstRemove.requestFocus();
                assertTrue("TV focus must land on first Remove button", firstRemove.isFocused());
            }

            File listFile = new File(dir, prefix + "-list.png");
            ScreenShots.capture(activity, w, h, listFile);
            assertTrue("nonempty list screenshot", listFile.length() > 1000);

            activity.openAddDialog(P1 | P2);
            AlertDialog dialog = activity.activeDialogForTest();
            assertNotNull("Add dialog open", dialog);
            if (!touch) {
                View next = dialog.getButton(AlertDialog.BUTTON_POSITIVE);
                if (next != null) {
                    next.setFocusableInTouchMode(true);
                    next.requestFocus();
                }
            }
            File addFile = new File(dir, prefix + "-add.png");
            ScreenShots.capture(activity, dialog, w, h, addFile);
            assertTrue("nonempty add screenshot", addFile.length() > 1000);
        }
    }

    @Test @Config(qualifiers = "en-w960dp-h540dp-land-television-night-mdpi")
    public void removeMovesFocusToNextRowAndLastRemoveFocusesAddWithEmptyText() {
        shadowOf(app.getPackageManager()).setSystemFeature(PackageManager.FEATURE_TOUCHSCREEN, false);
        assertTrue(PadCombos.add(app, P1 | P2, 0, 0, 0).ok);
        assertTrue(PadCombos.add(app, P3 | P4, 1, 0, 0).ok);

        try (ActivityController<ControllerButtonCombosActivity> ctrl =
                     Robolectric.buildActivity(ControllerButtonCombosActivity.class).setup().visible()) {
            ControllerButtonCombosActivity activity = ctrl.get();
            assertEquals(2, activity.removeButtonsForTest().size());
            assertNull(activity.emptyTextForTest());

            // Removing first row moves focus to the next remaining row (index 0).
            activity.removeAt(0);
            assertEquals(1, activity.removeButtonsForTest().size());
            assertTrue("focus moves to next row after remove",
                    activity.removeButtonsForTest().get(0).isFocused());
            assertNull(activity.emptyTextForTest());

            // Removing the last row shows the friendly empty sentence and focuses Add combination.
            activity.removeAt(0);
            assertTrue(activity.removeButtonsForTest().isEmpty());
            assertNotNull("empty text shown after last remove", activity.emptyTextForTest());
            assertTrue(activity.emptyTextForTest().getText().length() > 10);
            assertTrue("focus lands on Add combination after last remove",
                    activity.addButtonForTest().isFocused());
        }
    }

    @Test
    public void controllerSpecificPaddleNamesFollowConnectedController() {
        assertEquals("Paddle 1 + Paddle 2", PadCombos.formatButtons(P1 | P2, 0, 0));
        int steam = PadCombos.paddleStyle(0x28DE, 0x1302, "Steam Controller");
        assertEquals("L4 + R4", PadCombos.formatButtons(P1 | P2, 0x28DE, steam));
        assertEquals("L5 + R5", PadCombos.formatButtons(P3 | P4, 0x28DE, steam));
        int elite = PadCombos.paddleStyle(0x045E, 0x0B05, "Xbox Elite Wireless Controller Series 2");
        assertEquals("P1 + P2", PadCombos.formatButtons(P1 | P2, 0x045E, elite));
        assertEquals("P3 + P4", PadCombos.formatButtons(P3 | P4, 0x045E, elite));
    }
}
