package com.limelight.preferences;

import android.app.Application;
import android.content.pm.PackageManager;
import android.os.Looper;
import android.preference.PreferenceManager;
import android.view.InputDevice;
import android.view.KeyEvent;
import android.view.MotionEvent;

import androidx.appcompat.app.AlertDialog;

import com.limelight.binding.input.PadCombos;
import com.limelight.nvstream.input.ControllerPacket;

import org.junit.After;
import org.junit.Before;
import org.junit.Test;
import org.junit.runner.RunWith;
import org.robolectric.Robolectric;
import org.robolectric.RobolectricTestRunner;
import org.robolectric.RuntimeEnvironment;
import org.robolectric.android.controller.ActivityController;
import org.robolectric.annotation.Config;

import java.time.Duration;

import static org.junit.Assert.*;
import static org.robolectric.Shadows.shadowOf;

/**
 * UI behavior tests for {@link ControllerButtonCombosActivity}: hat D-pad capture (I3),
 * 1-second hold-B exit for controller-only users (B5), and focus recovery after Remove.
 */
@RunWith(RobolectricTestRunner.class)
@Config(sdk = 34, application = Application.class,
        shadows = com.limelight.PcViewLifecycleTest.NoNativeMoonBridge.class,
        instrumentedPackages = "com.limelight.nvstream.jni")
public class ControllerButtonCombosActivityTest {
    private static final int P1 = ControllerPacket.PADDLE1_FLAG;
    private static final int P2 = ControllerPacket.PADDLE2_FLAG;
    private static final int P3 = ControllerPacket.PADDLE3_FLAG;
    private static final int P4 = ControllerPacket.PADDLE4_FLAG;

    private final Application app = RuntimeEnvironment.getApplication();

    @Before
    public void reset() {
        PreferenceManager.getDefaultSharedPreferences(app).edit().clear().commit();
    }

    @After
    public void cleanup() {
        PreferenceManager.getDefaultSharedPreferences(app).edit().clear().commit();
    }

    private static KeyEvent padKey(int action, int keyCode) {
        KeyEvent ev = new KeyEvent(0, 0, action, keyCode, 0, 0, 4, 0, 0, InputDevice.SOURCE_GAMEPAD);
        return ev;
    }

    private static MotionEvent hatMotion(float hatY) {
        MotionEvent.PointerProperties[] props = { new MotionEvent.PointerProperties() };
        props[0].id = 0;
        MotionEvent.PointerCoords[] coords = { new MotionEvent.PointerCoords() };
        coords[0].setAxisValue(MotionEvent.AXIS_HAT_Y, hatY);
        return MotionEvent.obtain(0, 10, MotionEvent.ACTION_MOVE, 1, props, coords,
                0, 0, 1f, 1f, 4, 0, InputDevice.SOURCE_JOYSTICK, 0);
    }

    private static void idle(long ms) {
        shadowOf(Looper.getMainLooper()).idleFor(Duration.ofMillis(ms));
    }

    /** I3: Add combination capture dialog accepts hat D-pad directions (D-pad Up + A). */
    @Test
    public void addDialogCapturesHatDpadCombination() {
        try (ActivityController<ControllerButtonCombosActivity> ctrl =
                     Robolectric.buildActivity(ControllerButtonCombosActivity.class).setup().visible()) {
            ControllerButtonCombosActivity activity = ctrl.get();
            activity.openAddDialog(0);
            AlertDialog captureDialog = activity.activeDialogForTest();
            assertNotNull(captureDialog);

            MotionEvent up = hatMotion(-1f);
            assertTrue("I3: capture dialog must consume hat D-pad motion", activity.handleCaptureMotion(up));
            up.recycle();
            assertTrue(captureDialog.getWindow().getCallback()
                    .dispatchKeyEvent(padKey(KeyEvent.ACTION_DOWN, KeyEvent.KEYCODE_BUTTON_A)));
            assertTrue(captureDialog.getWindow().getCallback()
                    .dispatchKeyEvent(padKey(KeyEvent.ACTION_UP, KeyEvent.KEYCODE_BUTTON_A)));
            MotionEvent release = hatMotion(0f);
            activity.handleCaptureMotion(release);
            release.recycle();

            AlertDialog targetDialog = activity.activeDialogForTest();
            assertNotNull("I3: releasing hat D-pad + A must open target chooser", targetDialog);
            assertNotSame("must advance from capture dialog to target chooser", captureDialog, targetDialog);
            targetDialog.dismiss();
        }
    }

    /** B5: Holding B for 1 s ends Add capture so controller-only players can navigate buttons. */
    @Test
    public void holdBForOneSecondStopsCaptureInAddDialog() {
        try (ActivityController<ControllerButtonCombosActivity> ctrl =
                     Robolectric.buildActivity(ControllerButtonCombosActivity.class).setup().visible()) {
            ControllerButtonCombosActivity activity = ctrl.get();
            activity.openAddDialog(0);
            AlertDialog dialog = activity.activeDialogForTest();
            assertNotNull(dialog);

            assertTrue(dialog.getWindow().getCallback()
                    .dispatchKeyEvent(padKey(KeyEvent.ACTION_DOWN, KeyEvent.KEYCODE_BUTTON_B)));
            idle(1100);
            assertTrue("dialog stays open after hold-B stops capture", dialog.isShowing());
            assertTrue("after hold-B stops capture, B is no longer swallowed as a capture chord",
                    dialog.getButton(AlertDialog.BUTTON_NEUTRAL).isFocused());
            dialog.dismiss();
        }

        // B5 in Test on controller mode: Hold B for 1 s ends testing, hides hint, restores focus.
        assertTrue(PadCombos.add(app, P1 | P2, 0, 0, 0).ok);
        try (ActivityController<ControllerButtonCombosActivity> ctrl =
                     Robolectric.buildActivity(ControllerButtonCombosActivity.class).setup().visible()) {
            ControllerButtonCombosActivity activity = ctrl.get();
            java.util.ArrayList<android.view.View> matches = new java.util.ArrayList<>();
            activity.getWindow().getDecorView().findViewsWithText(matches,
                    activity.getString(com.limelight.R.string.pad_combos_test_on_controller),
                    android.view.View.FIND_VIEWS_WITH_TEXT);
            assertEquals("Test on controller button present", 1, matches.size());
            matches.get(0).performClick();
            // Hint "Hold B to stop" is visible while testing.
            matches.clear();
            activity.getWindow().getDecorView().findViewsWithText(matches,
                    activity.getString(com.limelight.R.string.pad_combos_hold_b_stop),
                    android.view.View.FIND_VIEWS_WITH_TEXT);
            assertEquals(1, matches.size());
            assertEquals(android.view.View.VISIBLE, matches.get(0).getVisibility());

            // Hold B for 1 s -> exits testing and hides "Hold B to stop" (findViewsWithText omits GONE).
            assertTrue(activity.dispatchKeyEvent(padKey(KeyEvent.ACTION_DOWN, KeyEvent.KEYCODE_BUTTON_B)));
            idle(1100);
            matches.clear();
            activity.getWindow().getDecorView().findViewsWithText(matches,
                    activity.getString(com.limelight.R.string.pad_combos_hold_b_stop),
                    android.view.View.FIND_VIEWS_WITH_TEXT);
            assertTrue("Hold B to stop hint must hide after testing ends", matches.isEmpty());
        }
    }

    /** Focus after Remove moves to the next row, and removing the last row focuses Add with empty text. */
    @Test
    @Config(qualifiers = "en-w960dp-h540dp-land-television-night-mdpi")
    public void removeMovesFocusToNextRowAndLastRemoveFocusesAddWithEmptyText() {
        shadowOf(app.getPackageManager()).setSystemFeature(PackageManager.FEATURE_TOUCHSCREEN, false);
        assertTrue(PadCombos.add(app, P1 | P2, 0, 0, 0).ok);
        assertTrue(PadCombos.add(app, P3 | P4, 1, 0, 0).ok);

        try (ActivityController<ControllerButtonCombosActivity> ctrl =
                     Robolectric.buildActivity(ControllerButtonCombosActivity.class).setup().visible()) {
            ControllerButtonCombosActivity activity = ctrl.get();
            assertEquals(2, activity.removeButtonsForTest().size());
            assertNull(activity.emptyTextForTest());

            activity.removeAt(0);
            assertEquals(1, activity.removeButtonsForTest().size());
            assertTrue(activity.removeButtonsForTest().get(0).isFocused());

            activity.removeAt(0);
            assertTrue(activity.removeButtonsForTest().isEmpty());
            assertNotNull(activity.emptyTextForTest());
            assertTrue(activity.addButtonForTest().isFocused());
        }
    }
}
