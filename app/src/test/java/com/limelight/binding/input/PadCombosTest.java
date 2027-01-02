package com.limelight.binding.input;

import android.app.Application;
import android.os.Looper;
import android.os.SystemClock;
import android.preference.PreferenceManager;
import android.view.InputDevice;
import android.view.KeyEvent;
import android.view.MotionEvent;

import com.limelight.binding.input.driver.AbstractController;
import com.limelight.nvstream.NvConnection;
import com.limelight.nvstream.StreamConfiguration;
import com.limelight.nvstream.http.ComputerDetails;
import com.limelight.nvstream.input.ControllerPacket;
import com.limelight.preferences.ControllerButtonCombosActivity;
import com.limelight.preferences.PreferenceConfiguration;

import org.junit.After;
import org.junit.Before;
import org.junit.Test;
import org.junit.runner.RunWith;
import org.robolectric.Robolectric;
import org.robolectric.RobolectricTestRunner;
import org.robolectric.RuntimeEnvironment;
import org.robolectric.android.controller.ActivityController;
import org.robolectric.annotation.Config;
import org.robolectric.util.ReflectionHelpers;

import java.time.Duration;
import java.util.ArrayList;
import java.util.Collections;
import java.util.List;
import java.util.Map;

import static org.junit.Assert.*;
import static org.robolectric.Shadows.shadowOf;

/**
 * Unit tests for user-defined controller button combinations ({@link PadCombos},
 * {@link ControllerPadCombos}, {@link ControllerButtonCombosActivity}, and USB/hat/mouse/backup integration).
 */
@RunWith(RobolectricTestRunner.class)
@Config(sdk = 29, application = Application.class,
        shadows = com.limelight.PcViewLifecycleTest.NoNativeMoonBridge.class,
        instrumentedPackages = "com.limelight.nvstream.jni")
public class PadCombosTest {
    private static final int P1 = ControllerPacket.PADDLE1_FLAG;
    private static final int P2 = ControllerPacket.PADDLE2_FLAG;
    private static final int UP = ControllerPacket.UP_FLAG;
    private static final int LEFT = ControllerPacket.LEFT_FLAG;
    private static final int A = ControllerPacket.A_FLAG;
    private static final int B = ControllerPacket.B_FLAG;
    private static final int X = ControllerPacket.X_FLAG;
    private static final int LB = ControllerPacket.LB_FLAG;
    private static final int RB = ControllerPacket.RB_FLAG;
    private static final int PLAY = ControllerPacket.PLAY_FLAG;
    private static final int BACK = ControllerPacket.BACK_FLAG;
    private static final int GUIDE = ControllerPacket.SPECIAL_BUTTON_FLAG;
    private static final int MISC = ControllerPacket.MISC_FLAG;

    private final Application app = RuntimeEnvironment.getApplication();
    private final Recorder connection = new Recorder();
    private ControllerHandler handler;
    private ControllerHandler.InputDeviceContext pad;

    @Before
    public void start() {
        shadowOf(app).declareComponentUnbindable(
                new android.content.ComponentName("com.nvidia.blakepairing", "com.nvidia.blakepairing.AccessoryService"));
        PreferenceManager.getDefaultSharedPreferences(app).edit().clear().commit();
    }

    @After
    public void stop() {
        if (handler != null) {
            handler.destroy();
            handler = null;
        }
    }

    private void begin(PreferenceConfiguration prefs) {
        if (handler != null) handler.destroy();
        handler = new ControllerHandler(
                Robolectric.buildActivity(ControllerInputReleaseTest.MenuGame.class).get(), connection, null, prefs);
        pad = ReflectionHelpers.getField(handler, "defaultContext");
        pad.assignedControllerNumber = true;
        pad.hasPaddles = true;
        pad.hatXAxis = MotionEvent.AXIS_HAT_X;
        pad.hatYAxis = MotionEvent.AXIS_HAT_Y;
        pad.hatXAxisUsed = true;
        pad.hatYAxisUsed = true;
        pad.leftTriggerAxis = MotionEvent.AXIS_LTRIGGER;
        pad.rightTriggerAxis = MotionEvent.AXIS_RTRIGGER;
        pad.rightTriggerAxisUsed = true;
        connection.buttons.clear();
        connection.mouseDowns.clear();
    }

    private ControllerHandler.UsbDeviceContext usbPad(int id) {
        Map<Integer, ControllerHandler.UsbDeviceContext> usb = ReflectionHelpers.getField(handler, "usbDeviceContexts");
        ControllerHandler.UsbDeviceContext context = handler.new UsbDeviceContext();
        context.assignedControllerNumber = true;
        context.buttonMap = new ControllerButtonMap();
        context.device = new UsbPad(id);
        usb.put(id, context);
        return context;
    }

    private static KeyEvent paddleKey(int action, int scanCode) {
        long now = SystemClock.uptimeMillis();
        return new KeyEvent(now, now, action, KeyEvent.KEYCODE_UNKNOWN, 0, 0, 0, scanCode, 0,
                InputDevice.SOURCE_GAMEPAD);
    }

    private static KeyEvent padKey(int action, int keyCode) {
        long now = SystemClock.uptimeMillis();
        return new KeyEvent(now, now, action, keyCode, 0, 0, 0, 0, 0, InputDevice.SOURCE_GAMEPAD);
    }

    private void hatMotion(float hatX, float hatY) {
        MotionEvent.PointerProperties[] props = {new MotionEvent.PointerProperties()};
        MotionEvent.PointerCoords[] coords = {new MotionEvent.PointerCoords()};
        coords[0].setAxisValue(MotionEvent.AXIS_HAT_X, hatX);
        coords[0].setAxisValue(MotionEvent.AXIS_HAT_Y, hatY);
        long now = SystemClock.uptimeMillis();
        handler.handleMotionEvent(MotionEvent.obtain(now, now, MotionEvent.ACTION_MOVE,
                1, props, coords, 0, 0, 1f, 1f, 0, 0, InputDevice.SOURCE_JOYSTICK, 0));
    }

    private void rightTrigger(float value) {
        MotionEvent.PointerProperties[] props = {new MotionEvent.PointerProperties()};
        MotionEvent.PointerCoords[] coords = {new MotionEvent.PointerCoords()};
        coords[0].setAxisValue(MotionEvent.AXIS_RTRIGGER, value);
        long now = SystemClock.uptimeMillis();
        handler.handleMotionEvent(MotionEvent.obtain(now, now, MotionEvent.ACTION_MOVE,
                1, props, coords, 0, 0, 1f, 1f, 0, 0, InputDevice.SOURCE_JOYSTICK, 0));
    }

    private static void idle(long ms) {
        shadowOf(Looper.getMainLooper()).idleFor(Duration.ofMillis(ms));
    }

    @Test
    public void emptyListLeavesStreamUntouchedWithZeroGate() {
        begin(new PreferenceConfiguration());
        assertFalse(handler.padCombos.watches(pad));
        assertTrue(handler.handleButtonDown(padKey(KeyEvent.ACTION_DOWN, KeyEvent.KEYCODE_BUTTON_A)));
        assertTrue(handler.handleButtonUp(padKey(KeyEvent.ACTION_UP, KeyEvent.KEYCODE_BUTTON_A)));
        assertNull(pad.comboGate);
        assertEquals(0, pad.comboButtons);
        assertEquals(ControllerPacket.A_FLAG, (int) connection.buttons.get(0));
    }

    @Test
    public void editApiValidatesReservedAndSubsetCombosAddsAndRemoves() {
        // Default Android menu combo is Start+Select+LB+RB; both exact AND subset must be refused.
        int menuMask = PLAY | BACK | LB | RB;
        PadCombos.EditResult refused = PadCombos.add(app, menuMask, 0, 0);
        assertFalse(refused.ok);
        assertEquals("Already used to open the Control Center.", refused.error);

        PadCombos.EditResult subsetRefused = PadCombos.add(app, PLAY | BACK | LB, 0, 0);
        assertFalse(subsetRefused.ok);
        assertEquals("Already used to open the Control Center.", subsetRefused.error);

        // Add Paddle 1 + Paddle 2 -> Quick Access (index 1).
        PadCombos.EditResult added = PadCombos.add(app, P1 | P2, 1, 0);
        assertTrue(added.ok);
        assertEquals(1, added.entries.size());
        assertEquals("Paddle 1 + Paddle 2", added.entries.get(0).buttonsLabel);
        assertEquals("Quick Access", added.entries.get(0).targetLabel);
        assertEquals(MISC, added.entries.get(0).targetFlag);
        assertTrue(added.entries.get(0).needsSteam);

        // Duplicate is refused.
        PadCombos.EditResult dup = PadCombos.add(app, P1 | P2, 0, 0);
        assertFalse(dup.ok);
        assertEquals("That combination is already in the list.", dup.error);

        // Remove leaves empty list.
        PadCombos.EditResult removed = PadCombos.remove(app, 0, 0);
        assertTrue(removed.ok);
        assertTrue(removed.entries.isEmpty());
    }

    @Test
    public void twoPaddlesHoldGuideSoloHoldTriggerFlushAndReleaseOnMenuOrDisconnect() {
        assertTrue(PadCombos.add(app, P1 | P2, 0, 0).ok);
        begin(new PreferenceConfiguration());

        // Paddle 1 (scan 0x2c4) waits inside 80 ms window.
        handler.handleButtonDown(paddleKey(KeyEvent.ACTION_DOWN, 0x2c4));
        assertTrue(connection.buttons.isEmpty());

        // Paddle 2 (scan 0x2c5) completes combo -> Guide injected immediately.
        idle(20);
        handler.handleButtonDown(paddleKey(KeyEvent.ACTION_DOWN, 0x2c5));
        assertEquals(GUIDE, (int) connection.buttons.get(connection.buttons.size() - 1));

        // Lifting Paddle 1 lifts Guide while Paddle 2 stays hidden.
        handler.handleButtonUp(paddleKey(KeyEvent.ACTION_UP, 0x2c4));
        assertEquals(0, (int) connection.buttons.get(connection.buttons.size() - 1));
        handler.handleButtonUp(paddleKey(KeyEvent.ACTION_UP, 0x2c5));

        // Solo 80 ms hold passes Paddle 1 through without needing another button.
        connection.buttons.clear();
        handler.handleButtonDown(paddleKey(KeyEvent.ACTION_DOWN, 0x2c4));
        assertTrue(connection.buttons.isEmpty());
        idle(90);
        assertEquals(P1, (int) connection.buttons.get(connection.buttons.size() - 1));
        handler.handleButtonUp(paddleKey(KeyEvent.ACTION_UP, 0x2c4));
        idle(60);
        assertEquals(0, (int) connection.buttons.get(connection.buttons.size() - 1));

        // Trigger pull flushes pending Paddle 1 immediately.
        connection.buttons.clear();
        handler.handleButtonDown(paddleKey(KeyEvent.ACTION_DOWN, 0x2c4));
        rightTrigger(0.9f);
        assertTrue("pending P1 flushed on trigger pull", connection.buttons.contains(P1));
        handler.handleButtonUp(paddleKey(KeyEvent.ACTION_UP, 0x2c4));
        rightTrigger(0f);

        // Focus lost / menu opened while held always releases Guide.
        handler.handleButtonDown(paddleKey(KeyEvent.ACTION_DOWN, 0x2c4));
        handler.handleButtonDown(paddleKey(KeyEvent.ACTION_DOWN, 0x2c5));
        assertEquals(GUIDE, (int) connection.buttons.get(connection.buttons.size() - 1));
        handler.setInputEnabled(false);
        assertEquals(0, pad.comboButtons);
        assertEquals(0, (int) connection.buttons.get(connection.buttons.size() - 1));
    }

    /** Review Finding #1: Hat D-pad directions in a combination work on solo hold, quick tap, combo, and flush. */
    @Test
    public void hatDpadInComboSupportsSoloHoldQuickTapComboAndFlush() {
        assertTrue(PadCombos.add(app, UP | A, 0, 0).ok);
        begin(new PreferenceConfiguration());

        // 1. Solo hold (>= 80 ms) delivers UP cleanly.
        hatMotion(0f, -1f);
        assertTrue("UP waits inside 80 ms window", connection.buttons.stream().allMatch(b -> b == 0));
        idle(90);
        assertEquals(UP, (int) connection.buttons.get(connection.buttons.size() - 1));
        hatMotion(0f, 0f);
        idle(60);
        assertEquals(0, (int) connection.buttons.get(connection.buttons.size() - 1));

        // 2. Solo quick tap (< 80 ms) delivers UP for 50 ms then releases.
        connection.buttons.clear();
        hatMotion(0f, -1f);
        idle(25);
        hatMotion(0f, 0f);
        assertEquals(UP, (int) connection.buttons.get(connection.buttons.size() - 1));
        idle(60);
        assertEquals(0, (int) connection.buttons.get(connection.buttons.size() - 1));

        // 3. Interrupted by unrelated button B flushes UP before B.
        connection.buttons.clear();
        hatMotion(0f, -1f);
        idle(20);
        handler.handleButtonDown(padKey(KeyEvent.ACTION_DOWN, KeyEvent.KEYCODE_BUTTON_B));
        assertTrue("UP flushed before B", connection.buttons.contains(UP));
        assertEquals(UP | B, (int) connection.buttons.get(connection.buttons.size() - 1));
        handler.handleButtonUp(padKey(KeyEvent.ACTION_UP, KeyEvent.KEYCODE_BUTTON_B));
        hatMotion(0f, 0f);
        idle(60);

        // 4. Hat UP + A activates Guide without leaking UP or A.
        connection.buttons.clear();
        hatMotion(0f, -1f);
        idle(20);
        handler.handleButtonDown(padKey(KeyEvent.ACTION_DOWN, KeyEvent.KEYCODE_BUTTON_A));
        assertEquals(GUIDE, (int) connection.buttons.get(connection.buttons.size() - 1));
        hatMotion(0f, 0f);
        assertEquals(0, (int) connection.buttons.get(connection.buttons.size() - 1));
    }

    /** Review Finding #2: Raw Control Center and Quit shortcuts always win over even a manually saved subset combo. */
    @Test
    public void subsetComboNeverLocksOutControlCenterOrQuitOnKeysAndUsb() {
        // Inject a subset of default Control Center (Start+Select+LB+RB) directly into prefs,
        // simulating a player who changed their Control Center shortcut later.
        PreferenceManager.getDefaultSharedPreferences(app).edit()
                .putString(PadCombos.PREF,
                        "{\"version\":1,\"data\":[{\"buttons\":[\"start\",\"back\",\"lb\"],\"target\":\"guide\"}]}")
                .commit();
        PreferenceConfiguration prefs = new PreferenceConfiguration();
        prefs.gamepadMenuCombo = "start_select_lb_rb";
        prefs.gamepadQuitCombo = "select_lb_rb_y";
        begin(prefs);
        ControllerInputReleaseTest.MenuGame game = (ControllerInputReleaseTest.MenuGame) handler.activityContext;

        // 1. KeyEvent path: Start + Select + LB + RB opens Control Center and releases Guide.
        handler.handleButtonDown(padKey(KeyEvent.ACTION_DOWN, KeyEvent.KEYCODE_BUTTON_START));
        handler.handleButtonDown(padKey(KeyEvent.ACTION_DOWN, KeyEvent.KEYCODE_BUTTON_SELECT));
        handler.handleButtonDown(padKey(KeyEvent.ACTION_DOWN, KeyEvent.KEYCODE_BUTTON_L1));
        handler.handleButtonDown(padKey(KeyEvent.ACTION_DOWN, KeyEvent.KEYCODE_BUTTON_R1));
        assertTrue("menu combo armed despite subset combo", pad.pendingExit);
        assertEquals(0, pad.comboButtons);
        handler.handleButtonUp(padKey(KeyEvent.ACTION_UP, KeyEvent.KEYCODE_BUTTON_R1));
        handler.handleButtonUp(padKey(KeyEvent.ACTION_UP, KeyEvent.KEYCODE_BUTTON_L1));
        handler.handleButtonUp(padKey(KeyEvent.ACTION_UP, KeyEvent.KEYCODE_BUTTON_SELECT));
        handler.handleButtonUp(padKey(KeyEvent.ACTION_UP, KeyEvent.KEYCODE_BUTTON_START));
        assertEquals("Control Center opened", 1, game.menuCount);

        // 2. USB path: raw Start+Select+LB+RB arms menu and releases combo target.
        ControllerHandler.UsbDeviceContext usb = usbPad(7);
        handler.usb.reportControllerState(7, PLAY | BACK | LB, 0, 0, 0, 0, 0, 0);
        handler.usb.reportControllerState(7, PLAY | BACK | LB | RB, 0, 0, 0, 0, 0, 0);
        assertTrue("USB menu combo armed", usb.menuComboPending);
        assertEquals(0, usb.comboButtons);
        handler.usb.reportControllerState(7, 0, 0, 0, 0, 0, 0, 0);
        idle(10);
        assertEquals("USB Control Center opened", 2, game.menuCount);
    }

    /** Review Finding #5: Diagonal D-pad KeyEvents work normally when combinations are saved. */
    @Test
    public void diagonalDpadKeyWorksWhenCombosAreSaved() {
        assertTrue(PadCombos.add(app, P1 | P2, 0, 0).ok);
        begin(new PreferenceConfiguration());
        pad.hatXAxisUsed = false;
        pad.hatYAxisUsed = false;

        handler.handleButtonDown(padKey(KeyEvent.ACTION_DOWN, KeyEvent.KEYCODE_DPAD_UP_LEFT));
        assertEquals(UP | LEFT, (int) connection.buttons.get(connection.buttons.size() - 1));
        handler.handleButtonUp(padKey(KeyEvent.ACTION_UP, KeyEvent.KEYCODE_DPAD_UP_LEFT));
        idle(40);
        assertEquals(0, (int) connection.buttons.get(connection.buttons.size() - 1));
    }

    /** Review Finding #6: Quick double-tap of a combo member followed by partner does not leak member alongside target. */
    @Test
    public void quickDoubleTapOfComboMemberDoesNotLeakIntoFollowingCombo() {
        assertTrue(PadCombos.add(app, P1 | P2, 0, 0).ok);
        begin(new PreferenceConfiguration());

        // Tap P1 quickly (< 80 ms) -> starts 50 ms tap on PC.
        handler.handleButtonDown(paddleKey(KeyEvent.ACTION_DOWN, 0x2c4));
        idle(15);
        handler.handleButtonUp(paddleKey(KeyEvent.ACTION_UP, 0x2c4));
        assertEquals(P1, (int) connection.buttons.get(connection.buttons.size() - 1));

        // Re-press P1 at +15 ms (inside 50 ms tap) and P2 at +25 ms: P1 lifts first, then clean GUIDE (never P1|GUIDE).
        idle(15);
        connection.buttons.clear();
        handler.handleButtonDown(paddleKey(KeyEvent.ACTION_DOWN, 0x2c4));
        assertEquals(0, (int) connection.buttons.get(connection.buttons.size() - 1));
        idle(10);
        handler.handleButtonDown(paddleKey(KeyEvent.ACTION_DOWN, 0x2c5));
        assertEquals(GUIDE, (int) connection.buttons.get(connection.buttons.size() - 1));
        for (int sent : connection.buttons) {
            assertEquals("P1 must never leak alongside GUIDE", 0, sent & P1);
        }
    }

    /** Review Finding #7: Enabling Controller Mouse mode while holding a combo releases target and never clicks mouse. */
    @Test
    public void mouseModeToggleReleasesActiveComboTargetBeforeSwitching() {
        // Target = A (index 2) so a leak into mouse mode would also fire a stuck left mouse button.
        assertTrue(PadCombos.add(app, P1 | P2, 2, 0).ok);
        PreferenceConfiguration prefs = new PreferenceConfiguration();
        prefs.mouseEmulation = true;
        begin(prefs);

        handler.handleButtonDown(paddleKey(KeyEvent.ACTION_DOWN, 0x2c4));
        handler.handleButtonDown(paddleKey(KeyEvent.ACTION_DOWN, 0x2c5));
        assertEquals(A, (int) connection.buttons.get(connection.buttons.size() - 1));

        handler.gamepad.toggleMouseEmulation(pad);
        assertTrue(pad.mouseEmulationActive);
        assertEquals(0, pad.comboButtons);
        assertEquals(0, (int) connection.buttons.get(connection.buttons.size() - 1));
        assertTrue("mouse left button must not be pressed by released combo target", connection.mouseDowns.isEmpty());
    }

    /** Review Finding #12: Deleting all combos mid-stream clears gates; USB timer tick respects padShortcuts. */
    @Test
    public void reloadClearingAllCombosDestroysGatesAndUsbTickRespectsPadShortcuts() {
        assertTrue(PadCombos.add(app, P1 | P2, 0, 0).ok);
        begin(new PreferenceConfiguration());

        handler.handleButtonDown(paddleKey(KeyEvent.ACTION_DOWN, 0x2c4));
        handler.handleButtonUp(paddleKey(KeyEvent.ACTION_UP, 0x2c4));
        assertNotNull(pad.comboGate);

        // Remove last combo mid-stream and reload -> gate destroyed and watches() returns false.
        assertTrue(PadCombos.remove(app, 0, 0).ok);
        handler.padCombos.reload();
        assertNull("comboGate destroyed when list emptied", pad.comboGate);
        assertFalse(handler.padCombos.watches(pad));

        // USB combo timer tick routes through padShortcuts so Select does not leak before 250 ms shortcut window.
        assertTrue(PadCombos.add(app, BACK | P1, 0, 0).ok);
        KeyboardShortcuts.save(app, Collections.singletonList(
                new KeyboardShortcuts.Shortcut("s1", "Win", KeyboardShortcuts.parseChord("WIN"))));
        assertTrue(PadShortcuts.assign(app, "s1", 0)); // Select + X
        begin(new PreferenceConfiguration());
        List<int[]> fired = new ArrayList<>();
        handler.setPadShortcutHost(new ControllerHandler.PadShortcutHost() {
            @Override public boolean takesPadShortcuts() { return true; }
            @Override public void sendPadShortcut(int[] keys) { fired.add(keys); }
        });
        usbPad(9);
        connection.buttons.clear();
        handler.usb.reportControllerState(9, BACK, 0, 0, 0, 0, 0, 0);
        // After 90 ms, comboGate ticks BACK through; padShortcuts MUST hold BACK (not leak to PC).
        idle(90);
        assertTrue("Select must stay hidden in padShortcuts after 80 ms combo tick",
                connection.buttons.stream().allMatch(b -> (b & BACK) == 0));
        handler.usb.reportControllerState(9, BACK | X, 0, 0, 0, 0, 0, 0);
        assertEquals(1, fired.size());
    }

    @Test
    public void activityShowsSavedEntriesAndUpdatesTestLine() {
        assertTrue(PadCombos.add(app, P1 | P2, 0, 0).ok);
        try (ActivityController<ControllerButtonCombosActivity> ctrl =
                     Robolectric.buildActivity(ControllerButtonCombosActivity.class).setup()) {
            ControllerButtonCombosActivity activity = ctrl.get();
            assertNotNull(activity);
            activity.dispatchKeyEvent(paddleKey(KeyEvent.ACTION_DOWN, 0x2c4));
            assertTrue(activity.dispatchKeyEvent(paddleKey(KeyEvent.ACTION_DOWN, 0x2c5)));
            String line = activity.getTestLineText().toString();
            assertTrue("expected recognised test line, got: " + line,
                    line.contains("Recognised") && line.contains("Guide"));
            activity.dispatchKeyEvent(paddleKey(KeyEvent.ACTION_UP, 0x2c4));
            activity.dispatchKeyEvent(paddleKey(KeyEvent.ACTION_UP, 0x2c5));
        }
    }

    private static final class UsbPad extends AbstractController {
        UsbPad(int id) { super(id, null, 0x045e, 0x02ea); }
        @Override public boolean start() { return true; }
        @Override public void stop() { }
        @Override public void rumble(short low, short high) { }
        @Override public void rumbleTriggers(short left, short right) { }
    }

    private static final class Recorder extends NvConnection {
        final List<Integer> buttons = new ArrayList<>();
        final List<Byte> mouseDowns = new ArrayList<>();

        Recorder() {
            super(null, new ComputerDetails.AddressTuple("127.0.0.1", 47989), 47984, "test",
                    new StreamConfiguration.Builder().build(), null, null);
        }

        @Override
        public void sendControllerInput(short controllerNumber, short activeGamepadMask, int buttonFlags,
                                        byte leftTrigger, byte rightTrigger,
                                        short leftStickX, short leftStickY,
                                        short rightStickX, short rightStickY) {
            buttons.add(buttonFlags);
        }

        @Override
        public void sendMouseButtonDown(byte mouseButton) {
            mouseDowns.add(mouseButton);
        }
    }
}
