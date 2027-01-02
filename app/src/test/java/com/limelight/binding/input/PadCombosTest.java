package com.limelight.binding.input;

import android.app.Application;
import android.os.Looper;
import android.os.SystemClock;
import android.view.InputDevice;
import android.view.KeyEvent;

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
import java.util.List;

import static org.junit.Assert.*;
import static org.robolectric.Shadows.shadowOf;

/**
 * Unit tests for user-defined controller button combinations ({@link PadCombos},
 * {@link ControllerPadCombos}, and {@link ControllerButtonCombosActivity}).
 */
@RunWith(RobolectricTestRunner.class)
@Config(sdk = 29, application = Application.class,
        shadows = com.limelight.PcViewLifecycleTest.NoNativeMoonBridge.class,
        instrumentedPackages = "com.limelight.nvstream.jni")
public class PadCombosTest {
    private static final int P1 = ControllerPacket.PADDLE1_FLAG;
    private static final int P2 = ControllerPacket.PADDLE2_FLAG;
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
        android.preference.PreferenceManager.getDefaultSharedPreferences(app).edit().clear().commit();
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
        connection.buttons.clear();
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

    @Test
    public void emptyListLeavesStreamUntouchedWithZeroGate() {
        begin(new PreferenceConfiguration());
        assertFalse(handler.padCombos.watches(pad));
        assertTrue(handler.handleButtonDown(padKey(KeyEvent.ACTION_DOWN, KeyEvent.KEYCODE_BUTTON_A)));
        assertTrue(handler.handleButtonUp(padKey(KeyEvent.ACTION_UP, KeyEvent.KEYCODE_BUTTON_A)));
        assertNull(pad.comboGate);
        assertEquals(0, pad.comboInjected);
        assertEquals(ControllerPacket.A_FLAG, (int) connection.buttons.get(0));
    }

    @Test
    public void editApiValidatesReservedCombosAddsAndRemoves() {
        // Default Android menu combo is Start+Select+LB+RB; adding it must be refused.
        int menuMask = ControllerPacket.PLAY_FLAG | ControllerPacket.BACK_FLAG
                | ControllerPacket.LB_FLAG | ControllerPacket.RB_FLAG;
        PadCombos.EditResult refused = PadCombos.add(app, menuMask, 0, 0);
        assertFalse(refused.ok);
        assertEquals("Already used to open the Control Center.", refused.error);

        // Add Paddle 1 + Paddle 2 -> Quick Access (index 1).
        PadCombos.EditResult added = PadCombos.add(app, P1 | P2, 1, 0);
        assertTrue(added.ok);
        assertEquals(1, added.entries.size());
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
    public void twoPaddlesHoldGuideAndReleaseOnMenuOrDisconnect() {
        assertTrue(PadCombos.add(app, P1 | P2, 0, 0).ok);
        begin(new PreferenceConfiguration());

        // Paddle 1 (scan 0x2c4) waits inside 80 ms window.
        handler.handleButtonDown(paddleKey(KeyEvent.ACTION_DOWN, 0x2c4));
        assertTrue(connection.buttons.isEmpty());

        // Paddle 2 (scan 0x2c5) completes combo -> Guide injected immediately.
        shadowOf(Looper.getMainLooper()).idleFor(Duration.ofMillis(20));
        handler.handleButtonDown(paddleKey(KeyEvent.ACTION_DOWN, 0x2c5));
        assertEquals(GUIDE, (int) connection.buttons.get(connection.buttons.size() - 1));

        // Lifting Paddle 1 lifts Guide while Paddle 2 stays hidden.
        handler.handleButtonUp(paddleKey(KeyEvent.ACTION_UP, 0x2c4));
        assertEquals(0, (int) connection.buttons.get(connection.buttons.size() - 1));
        handler.handleButtonUp(paddleKey(KeyEvent.ACTION_UP, 0x2c5));

        // Focus lost / menu opened while held always releases Guide.
        handler.handleButtonDown(paddleKey(KeyEvent.ACTION_DOWN, 0x2c4));
        handler.handleButtonDown(paddleKey(KeyEvent.ACTION_DOWN, 0x2c5));
        assertEquals(GUIDE, (int) connection.buttons.get(connection.buttons.size() - 1));
        handler.setInputEnabled(false);
        assertEquals(0, pad.comboInjected);
        assertEquals(0, (int) connection.buttons.get(connection.buttons.size() - 1));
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

    private static final class Recorder extends NvConnection {
        final List<Integer> buttons = new ArrayList<>();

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
    }
}
