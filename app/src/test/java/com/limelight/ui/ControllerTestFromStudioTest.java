/**
 * "Test controller" in the settings' studio card: the page it opens keeps the controller to itself, says how to stop, and gives
 * nothing that started or ended the test to a menu.
 */
package com.limelight.ui;

import android.app.Activity;
import android.app.Application;
import android.content.Context;
import android.content.Intent;
import android.os.Looper;
import android.util.SparseArray;
import android.view.InputDevice;
import android.view.KeyEvent;
import android.view.MotionEvent;
import android.view.View;
import android.widget.TextView;

import com.google.android.material.progressindicator.LinearProgressIndicator;
import com.limelight.R;
import com.limelight.preferences.ControllerTestActivity;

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
import org.robolectric.shadows.ShadowChoreographer;
import org.robolectric.util.ReflectionHelpers;

import java.time.Duration;

import static org.junit.Assert.*;
import static org.robolectric.Shadows.shadowOf;

@RunWith(RobolectricTestRunner.class)
@Config(sdk = 29, application = Application.class, qualifiers = "w360dp-h800dp-port-night-xhdpi",
        shadows = com.limelight.PcViewLifecycleTest.NoNativeMoonBridge.class,
        instrumentedPackages = "com.limelight.nvstream.jni")
@GraphicsMode(GraphicsMode.Mode.NATIVE)
public class ControllerTestFromStudioTest {
    private static final int PAD = 7, OTHER = 8;
    private static final int XBOX = 0x045e, SONY = 0x054c, NINTENDO = 0x057e;

    private final Application app = RuntimeEnvironment.getApplication();
    private ActivityController<ControllerTestActivity> screen;

    /** Else every frame drawn moves the clock on, and the bar of a hold draws until the hold is over. */
    @Before public void realFrames() {
        ShadowChoreographer.setPaused(true);
        ShadowChoreographer.setFrameDelay(Duration.ofMillis(16));
    }

    @After public void close() {
        if (screen != null) screen.close();
    }

    /** As the card in the settings opens it. */
    private ControllerTestActivity open(int vendor) {
        return open(vendor, false);
    }

    private ControllerTestActivity open(int vendor, boolean digitalTriggers) {
        unplug(PAD);
        InputDevice device = ControllerLiveTest.register(app, PAD, vendor);
        // This pad reports its triggers as buttons. With Z and RZ alongside RX and RY,
        // Android reports analog triggers instead and the button events are duplicates.
        if (digitalTriggers) device.getMotionRanges().removeIf(range ->
                range.getAxis() == MotionEvent.AXIS_Z || range.getAxis() == MotionEvent.AXIS_RZ);
        screen = Robolectric.buildActivity(ControllerTestActivity.class, studioIntent(app)).setup();
        idle(50); // Let the first layout and focus traversal finish with the paused choreographer.
        return screen.get();
    }

    /** Robolectric adds controllers, takes none away and keeps the first one of a number. */
    private void unplug(int id) {
        if (InputDevice.getDevice(id) != null) {
            ReflectionHelpers.<SparseArray<InputDevice>>getField(
                    app.getSystemService(Context.INPUT_SERVICE), "mInputDevices").remove(id);
        }
        assertNull(InputDevice.getDevice(id));
    }

    private static Intent studioIntent(Context context) {
        return ReflectionHelpers.callStaticMethod(ControllerTestActivity.class, "testNow",
                ReflectionHelpers.ClassParameter.from(Context.class, context));
    }

    private static void idle(long ms) {
        shadowOf(Looper.getMainLooper()).idleFor(Duration.ofMillis(ms));
    }

    static KeyEvent key(int code, boolean down, int repeat) {
        KeyEvent event = new KeyEvent(1, 2, down ? KeyEvent.ACTION_DOWN : KeyEvent.ACTION_UP, code,
                repeat, 0, PAD, 0, 0, InputDevice.SOURCE_GAMEPAD);
        shadowOf(event).setDevice(InputDevice.getDevice(PAD));
        return event;
    }

    static void press(Activity page, int code, boolean down) {
        assertTrue("the page keeps " + KeyEvent.keyCodeToString(code), page.dispatchKeyEvent(key(code, down, 0)));
    }

    /** The left stick, and a D-pad that is an axis. */
    static void stick(Activity page, float x, float hatY) {
        MotionEvent.PointerProperties p = new MotionEvent.PointerProperties();
        MotionEvent.PointerCoords c = new MotionEvent.PointerCoords();
        c.setAxisValue(MotionEvent.AXIS_X, x);
        c.setAxisValue(MotionEvent.AXIS_HAT_Y, hatY);
        MotionEvent event = MotionEvent.obtain(1, 2, MotionEvent.ACTION_MOVE, 1, new MotionEvent.PointerProperties[] {p},
                new MotionEvent.PointerCoords[] {c}, 0, 0, 1, 1, PAD, 0, InputDevice.SOURCE_JOYSTICK, 0);
        shadowOf(event).setDevice(InputDevice.getDevice(PAD));
        assertTrue(page.dispatchGenericMotionEvent(event));
        event.recycle();
    }

    /** For pictures: a deflected stick, a trigger's button, and Back held for most of its second. */
    public static void tryButtons(Activity page) {
        idle(100);
        press(page, KeyEvent.KEYCODE_BUTTON_R1, true);
        stick(page, .7f, -1);
        press(page, KeyEvent.KEYCODE_BUTTON_B, true);
    }

    private static TextView toggle(Activity page) {
        return page.findViewById(R.id.controller_live_toggle);
    }

    private static boolean testing(Activity page) {
        return page.getString(R.string.pad_edit_done).contentEquals(toggle(page).getText());
    }

    private static String hint(Activity page) {
        return ((TextView) page.findViewById(R.id.controller_live_hint)).getText().toString();
    }

    private static String shown(Activity page) {
        return ((TextView) page.findViewById(R.id.controller_test_pressed)).getText().toString();
    }

    private static int holdShown(Activity page) {
        return ((LinearProgressIndicator) page.findViewById(R.id.controller_live_hold)).getProgress();
    }

    @Test public void onlyTheSettingsCardHasTheButtonAndItIsLargeAndFocusable() {
        app.setTheme(R.style.AppTheme);
        for (int dp : new int[] {320, 720}) {
            ControllerStudioCardView card = new ControllerStudioCardView(app);
            assertNull(card.findViewById(R.id.controller_studio_test));
            int[] opened = {0};
            card.setOnTest(() -> opened[0]++);
            float density = app.getResources().getDisplayMetrics().density;
            int width = Math.round(dp * density);
            card.measure(View.MeasureSpec.makeMeasureSpec(width, View.MeasureSpec.EXACTLY),
                    View.MeasureSpec.makeMeasureSpec(0, View.MeasureSpec.UNSPECIFIED));
            card.layout(0, 0, width, card.getMeasuredHeight());
            TextView button = card.findViewById(R.id.controller_studio_test);
            View rumble = card.rumbleButton();
            assertEquals(app.getString(R.string.controller_test_open), button.getText().toString());
            assertTrue(button.isFocusable() && button.isClickable());
            assertTrue(dp + ": " + button.getHeight(), button.getHeight() >= 48 * density);
            assertTrue("inside the card", button.getLeft() > 0 && button.getRight() < width && button.getTop() > 0
                    && rumble.getBottom() < card.getHeight() && rumble.getRight() < width);
            assertTrue("apart from the rumble test", button.getRight() < rumble.getLeft() || button.getBottom() < rumble.getTop());
            button.performClick();
            assertEquals(1, opened[0]);
        }
    }

    @Test public void nothingOnTheControllerMovesThePageAndAShortBackIsOnlyShown() {
        ControllerTestActivity page = open(XBOX, true);
        assertTrue("it runs at once", testing(page));
        assertEquals("Hold B for a second to finish", hint(page));
        assertTrue(toggle(page).requestFocusFromTouch());
        idle(50);
        View focus = page.getWindow().getDecorView().findFocus();
        assertSame(toggle(page), focus);
        int[] all = {KeyEvent.KEYCODE_BUTTON_A, KeyEvent.KEYCODE_BUTTON_B, KeyEvent.KEYCODE_BUTTON_X, KeyEvent.KEYCODE_BUTTON_Y,
                KeyEvent.KEYCODE_DPAD_UP, KeyEvent.KEYCODE_DPAD_DOWN, KeyEvent.KEYCODE_DPAD_LEFT, KeyEvent.KEYCODE_DPAD_RIGHT,
                KeyEvent.KEYCODE_BUTTON_L1, KeyEvent.KEYCODE_BUTTON_R1, KeyEvent.KEYCODE_BUTTON_L2, KeyEvent.KEYCODE_BUTTON_R2,
                KeyEvent.KEYCODE_BUTTON_THUMBL, KeyEvent.KEYCODE_BUTTON_THUMBR, KeyEvent.KEYCODE_BUTTON_START,
                KeyEvent.KEYCODE_BUTTON_SELECT, KeyEvent.KEYCODE_BUTTON_MODE, KeyEvent.KEYCODE_BACK};
        for (int code : all) {
            press(page, code, true);
            assertTrue("a repeat of " + code, page.dispatchKeyEvent(key(code, true, 3)));
            if (code != KeyEvent.KEYCODE_BACK) {
                assertNotEquals("shown: " + code, page.getString(R.string.controller_test_pressed_none), shown(page));
            }
            press(page, code, false);
            idle(20);
            assertTrue(testing(page) && !page.isFinishing());
            assertSame(focus, page.getWindow().getDecorView().findFocus());
        }
        stick(page, 1, 1);
        stick(page, 0, 0);
        assertSame(focus, page.getWindow().getDecorView().findFocus());
        assertNull(shadowOf(page).getNextStartedActivity());
    }

    @Test public void holdingBackShowsHowFarItIsAndLeadsBackOnlyOnceItIsLetGo() {
        ControllerTestActivity page = open(XBOX);
        press(page, KeyEvent.KEYCODE_BUTTON_B, true);
        idle(500);
        assertTrue("half way: " + holdShown(page), holdShown(page) > 400 && holdShown(page) < 600);
        press(page, KeyEvent.KEYCODE_BUTTON_B, false);
        assertEquals(0, holdShown(page));
        idle(800);
        assertTrue(testing(page));
        press(page, KeyEvent.KEYCODE_BUTTON_A, true);
        press(page, KeyEvent.KEYCODE_BUTTON_B, true);
        idle(1000);
        assertFalse(testing(page));
        press(page, KeyEvent.KEYCODE_BUTTON_B, false);
        assertFalse("A would press what has focus behind this page", page.isFinishing());
        press(page, KeyEvent.KEYCODE_BUTTON_A, false);
        assertTrue(page.isFinishing());
    }

    @Test public void backStaysHeldAsLongAsItLikesAndAStuckButtonDoesNotKeepThePage() {
        ControllerTestActivity page = open(XBOX);
        press(page, KeyEvent.KEYCODE_BUTTON_X, true);
        press(page, KeyEvent.KEYCODE_BUTTON_B, true);
        idle(1000);
        assertFalse(testing(page));
        idle(8000);
        assertFalse(testing(page));
        assertFalse("its release would go Back in the settings", page.isFinishing());
        press(page, KeyEvent.KEYCODE_BUTTON_B, false);
        assertTrue("X is stuck", page.isFinishing());
    }

    @Test public void whatIsHeldAtTheStartIsNoPartOfTheTestAndNothingHeldAtItsEndMovesThePage() {
        ControllerLiveTest.register(app, PAD, XBOX);
        screen = Robolectric.buildActivity(ControllerTestActivity.class).setup();
        ControllerTestActivity page = screen.get();
        idle(50); // Let the first layout and focus traversal finish with the paused choreographer.
        assertFalse("the settings row only opens the page", testing(page));
        String none = page.getString(R.string.controller_test_pressed_none);
        assertTrue(toggle(page).requestFocusFromTouch());
        press(page, KeyEvent.KEYCODE_BUTTON_X, true);
        press(page, KeyEvent.KEYCODE_BUTTON_A, true);
        press(page, KeyEvent.KEYCODE_BUTTON_A, false);
        assertTrue("A on the button starts it", testing(page));
        assertEquals(none, shown(page));
        page.dispatchKeyEvent(key(KeyEvent.KEYCODE_BUTTON_X, true, 4));
        assertEquals("X was down before", none, shown(page));
        press(page, KeyEvent.KEYCODE_BUTTON_X, false);
        press(page, KeyEvent.KEYCODE_BUTTON_X, true);
        assertNotEquals(none, shown(page));
        press(page, KeyEvent.KEYCODE_BUTTON_X, false);

        View focus = page.getWindow().getDecorView().findFocus();
        assertSame(toggle(page), focus);
        press(page, KeyEvent.KEYCODE_DPAD_DOWN, true);
        stick(page, 0, 1);
        toggle(page).performClick();
        assertFalse(testing(page));
        assertFalse(page.isFinishing());
        page.dispatchKeyEvent(key(KeyEvent.KEYCODE_DPAD_DOWN, true, 5));
        stick(page, .1f, 1);
        assertSame("held since the test", focus, page.getWindow().getDecorView().findFocus());
        press(page, KeyEvent.KEYCODE_DPAD_DOWN, false);
        stick(page, 0, 0);
        idle(50);
        View next = focus.focusSearch(View.FOCUS_DOWN);
        assertNotNull(next);
        stick(page, 0, 1);
        assertSame("a new press moves again", next, page.getWindow().getDecorView().findFocus());
    }

    @Test public void aRemoteAKeyboardAndTheButtonEndItAtOnce() {
        for (int code : new int[] {KeyEvent.KEYCODE_BACK, KeyEvent.KEYCODE_ESCAPE}) {
            ControllerTestActivity page = open(XBOX);
            page.dispatchKeyEvent(new KeyEvent(KeyEvent.ACTION_DOWN, code));
            assertTrue(testing(page));
            page.dispatchKeyEvent(new KeyEvent(KeyEvent.ACTION_UP, code));
            assertTrue(!testing(page) && page.isFinishing());
            screen.close();
        }
        ControllerTestActivity page = open(XBOX);
        toggle(page).performClick();
        assertTrue(!testing(page) && page.isFinishing());
        screen.close();
        page = open(XBOX);
        page.getOnBackPressedDispatcher().onBackPressed();
        assertTrue(!testing(page) && page.isFinishing());
    }

    @Test public void theWayOutHasTheConnectedControllersOwnLabel() {
        assertEquals("Hold ○ for a second to finish", hint(open(SONY)));
        screen.close();
        assertEquals("Hold A for a second to finish", hint(open(NINTENDO)));
        // Nightjar's own pages go Back with the same button whatever a game gets.
        android.preference.PreferenceManager.getDefaultSharedPreferences(app).edit()
                .putBoolean(ControllerStudioCardView.PREF_SWAP_FACE, true).commit();
        screen.close();
        assertEquals("Hold B for a second to finish", hint(open(XBOX)));
    }

    @Test public void itEndsWithoutAControllerOrTheScreenAndThePageStays() {
        ControllerTestActivity page = open(XBOX);
        unplug(PAD);
        page.onInputDeviceRemoved(PAD);
        idle(500);
        assertTrue("some come back at once", testing(page));
        ControllerLiveTest.register(app, OTHER, SONY);
        page.onInputDeviceAdded(OTHER);
        idle(3000);
        assertTrue(testing(page));
        unplug(OTHER);
        page.onInputDeviceRemoved(OTHER);
        idle(2000);
        assertTrue(!testing(page) && !page.isFinishing());

        screen.close();
        page = open(XBOX);
        page.onWindowFocusChanged(false);
        assertTrue(!testing(page) && !page.isFinishing());
        toggle(page).performClick();
        assertTrue(testing(page));
        screen.pause();
        assertTrue(!testing(page) && !page.isFinishing());
    }
}
