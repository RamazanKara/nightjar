/**
 * Verifies the USB/gamepad hot path avoids redundant JNI crossings for markSlotHasInput and
 * releaseQuitComboStep and reuses the stick deadzone output buffer without per-call allocation.
 */
package com.limelight.binding.input;

import android.app.Activity;
import android.app.Application;

import com.limelight.binding.input.driver.AbstractController;
import com.limelight.binding.input.driver.SteamController2026Driver;
import com.limelight.binding.input.driver.SteamControllerBleDriver;
import com.limelight.nvstream.NvConnection;
import com.limelight.nvstream.StreamConfiguration;
import com.limelight.nvstream.http.ComputerDetails;
import com.limelight.nvstream.input.ControllerPacket;
import com.limelight.nvstream.jni.MoonBridge;
import com.limelight.nvstream.jni.NightjarInputJni;
import com.limelight.preferences.PreferenceConfiguration;
import com.limelight.utils.Vector2d;

import org.junit.Test;
import org.junit.runner.RunWith;
import org.robolectric.Robolectric;
import org.robolectric.RobolectricTestRunner;
import org.robolectric.android.controller.ActivityController;
import org.robolectric.annotation.Config;
import org.robolectric.util.ReflectionHelpers;

import java.util.Map;
import java.util.concurrent.atomic.AtomicIntegerArray;

import static org.junit.Assert.*;

@RunWith(RobolectricTestRunner.class)
@Config(sdk = 29, application = Application.class,
        shadows = com.limelight.PcViewLifecycleTest.NoNativeMoonBridge.class,
        instrumentedPackages = "com.limelight.nvstream.jni")
public class ControllerUsbHotPathTest {

    @Test
    public void repeatedUsbReportsMarkSlotOnceAndSkipReleaseQuitComboUntilArmed() {
        try (ActivityController<Activity> activity = Robolectric.buildActivity(Activity.class).create()) {
            Connection connection = new Connection();
            PreferenceConfiguration prefs = new PreferenceConfiguration();
            prefs.multiController = true;
            ControllerHandler handler = new ControllerHandler(activity.get(), connection, null, prefs);
            Pad pad = new Pad();
            long freshSlotState = 0L;
            long originalSlotState = 0L;
            try {
                handler.deviceAdded(pad);
                AtomicIntegerArray slotsWithInput = ReflectionHelpers.getField(handler, "controllerSlotsWithInput");
                assertEquals("slot 0 initially unmarked", 0, slotsWithInput.get(0));
                assertFalse("Rust slot state initially unmarked",
                        NightjarInputJni.slotHasInput(handler.slotStateHandle, (short) 0));

                // First USB report marks slot 0 in both Java guard and Rust SlotState.
                handler.reportControllerState(42, ControllerPacket.A_FLAG, 0.25f, -0.25f, 0f, 0f, 0f, 0f);
                assertEquals(1, connection.inputs);
                assertEquals("slot 0 marked in Java guard", 1, slotsWithInput.get(0));
                assertTrue("slot 0 marked in Rust SlotState on first report",
                        NightjarInputJni.slotHasInput(handler.slotStateHandle, (short) 0));

                // Swap in a fresh Rust SlotState with slot 0 active (reserved) but has_input=false.
                // Because Java's controllerSlotsWithInput already marked slot 0, 100 more HID reports
                // must NOT cross JNI to call markSlotHasInput again.
                originalSlotState = handler.slotStateHandle;
                freshSlotState = NightjarInputJni.slotStateCreate((short) 0, false, false, false);
                assertEquals(0, NightjarInputJni.assignUsbDeviceSlot(freshSlotState, true) & 0xFF);
                assertFalse(NightjarInputJni.slotHasInput(freshSlotState, (short) 0));
                ReflectionHelpers.setField(handler, "slotStateHandle", freshSlotState);

                for (int i = 0; i < 100; i++) {
                    handler.reportControllerState(42, (i & 1) == 0 ? ControllerPacket.A_FLAG : 0,
                            0.25f, -0.25f, 0f, 0f, 0f, 0f);
                }
                assertEquals("all 100 subsequent USB HID reports were delivered", 101, connection.inputs);
                assertFalse("markSlotHasInput was NOT called again after slot 0 was already marked",
                        NightjarInputJni.slotHasInput(freshSlotState, (short) 0));

                // With quitComboPending == false, releasing all buttons skips releaseQuitComboStep.
                Map<Integer, ControllerHandler.UsbDeviceContext> usbContexts =
                        ReflectionHelpers.getField(handler, "usbDeviceContexts");
                ControllerHandler.UsbDeviceContext ctx = usbContexts.get(42);
                assertNotNull(ctx);
                assertFalse(ctx.quitComboPending);
                handler.buttons.releaseQuitCombo(ctx, 0);
                assertFalse(ctx.quitComboPending);

                // Arming quitComboPending keeps it pending while buttons are still held, then triggers
                // releaseQuitComboStep and clears quitComboPending once buttons are released.
                ctx.quitComboPending = true;
                handler.reportControllerState(42, ControllerPacket.A_FLAG, 0f, 0f, 0f, 0f, 0f, 0f);
                assertTrue("quit combo stays pending while buttons remain held", ctx.quitComboPending);

                handler.reportControllerState(42, 0, 0f, 0f, 0f, 0f, 0f, 0f);
                assertFalse("quitComboPending cleared after buttons released", ctx.quitComboPending);
            } finally {
                if (originalSlotState != 0L) {
                    ReflectionHelpers.setField(handler, "slotStateHandle", originalSlotState);
                }
                if (freshSlotState != 0L) {
                    NightjarInputJni.slotStateDestroy(freshSlotState);
                }
                handler.destroy();
            }
        }
    }

    /** The stream keeps the screen on for these (nightjar#526): Android sees nothing of a controller Nightjar reads. */
    @Test
    public void playingCountsAsInputAndNeitherAGyroNorAStickAtRestDoes() {
        try (ActivityController<Activity> activity = Robolectric.buildActivity(Activity.class).create()) {
            int[] inputs = {0};
            com.limelight.ui.GameGestures game = new com.limelight.ui.GameGestures() {
                @Override public void toggleKeyboard() { }
                @Override public void onControllerMouseMove(int dx, int dy) { }
                @Override public int controllerMouseLines() { return 0; }
                @Override public void onControllerInput() { inputs[0]++; }
            };
            ControllerHandler handler = new ControllerHandler(activity.get(), new Connection(), game, new PreferenceConfiguration());
            try {
                handler.deviceAdded(new Pad());
                handler.reportControllerState(42, 0, 0.1f, -0.1f, 0.05f, 0f, 0.02f, 0f);
                handler.reportControllerMotion(42, MoonBridge.LI_MOTION_TYPE_GYRO, 300f, 200f, 100f);
                assertEquals(0, inputs[0]);
                assertFalse(handler.holdsInput());
                handler.reportControllerState(42, ControllerPacket.A_FLAG, 0f, 0f, 0f, 0f, 0f, 0f);
                assertEquals("a button", 1, inputs[0]);
                handler.reportControllerState(42, 0, 0f, 0f, 0f, -0.8f, 0f, 0f);
                assertEquals("a stick", 2, inputs[0]);
                assertTrue("until it is let go, also without another report", handler.holdsInput());
                handler.reportControllerState(42, 0, 0f, 0f, 0f, 0f, 0f, 0.5f);
                assertEquals("a trigger", 3, inputs[0]);
                handler.reportControllerTouch(42, MoonBridge.LI_TOUCH_EVENT_DOWN, 0, 0.5f, 0.5f, 1f);
                assertEquals("the touchpad", 4, inputs[0]);
            } finally {
                handler.destroy();
            }
        }
    }

    @Test
    public void applyStickDeadzoneReusesThreadLocalBufferWithoutAllocation() {
        ThreadLocal<float[]> scratch = ReflectionHelpers.getStaticField(ControllerHandler.class, "STICK_DEADZONE_OUT");
        Vector2d v = new Vector2d();
        v.initialize(0.5f, 0.0f);
        ControllerHandler.applyStickDeadzone(v, 0.1f);
        float[] first = scratch.get();
        assertEquals(0.5f, v.getX(), 1e-5f);
        assertEquals(0.0f, v.getY(), 1e-5f);

        v.initialize(0.0f, 0.05f);
        ControllerHandler.applyStickDeadzone(v, 0.1f);
        assertSame("reuses per-thread float[2] buffer", first, scratch.get());
        assertEquals(0.0f, v.getX(), 1e-5f);
        assertEquals(0.0f, v.getY(), 1e-5f);

        v.initialize(0.8f, 0.0f);
        ControllerHandler.applyStickDeadzone(v, 0.1f, 0.0f);
        assertSame("range overload reuses per-thread float[2] buffer", first, scratch.get());
        assertTrue(v.getX() > 0.75f);
    }

    @Test
    public void sc26CapacitiveTouchDoesNotCancelGuideHoldOrBlockMenuComboWhileDigitalChordsStillCancel() {
        try (ActivityController<Activity> activity = Robolectric.buildActivity(Activity.class).create()) {
            Connection connection = new Connection();
            PreferenceConfiguration prefs = new PreferenceConfiguration();
            prefs.multiController = true;
            prefs.guideMenuHoldMs = 1000;
            ControllerHandler handler = new ControllerHandler(activity.get(), connection, null, prefs);
            SteamControllerBleDriver sc26 = new SteamControllerBleDriver(43, handler, null, null, false);
            Pad switch2 = new Pad();
            switch2.setType(MoonBridge.LI_CTYPE_NINTENDO);
            try {
                handler.deviceAdded(sc26);
                Map<Integer, ControllerHandler.UsbDeviceContext> usbContexts =
                        ReflectionHelpers.getField(handler, "usbDeviceContexts");
                ControllerHandler.UsbDeviceContext scCtx = usbContexts.get(43);
                assertNotNull(scCtx);

                // Hold Guide on SC26 -> Guide hold starts and SPECIAL is withheld from host.
                handler.reportControllerState(43, ControllerPacket.SPECIAL_BUTTON_FLAG, 0f, 0f, 0f, 0f, 0f, 0f);
                assertTrue("Guide hold must activate on SPECIAL press", scCtx.guideHold.active());
                assertEquals(0, connection.lastButtons & ControllerPacket.SPECIAL_BUTTON_FLAG);

                // Capacitive grip/stick touch arriving while Guide is held must NOT cancel Guide hold,
                // while still forwarding the touch flags to the PC.
                int allTouchFlags = SteamController2026Driver.CAPACITIVE_TOUCH_FLAGS;
                handler.reportControllerState(43, ControllerPacket.SPECIAL_BUTTON_FLAG | allTouchFlags,
                        0f, 0f, 0f, 0f, 0f, 0f);
                assertTrue("Capacitive touch must NOT cancel Guide hold", scCtx.guideHold.active());
                assertEquals(allTouchFlags, connection.lastButtons);

                // Pressing a digital paddle while Guide is held MUST cancel Guide hold as a chord.
                handler.reportControllerState(43,
                        ControllerPacket.SPECIAL_BUTTON_FLAG | allTouchFlags | ControllerPacket.PADDLE1_FLAG,
                        0f, 0f, 0f, 0f, 0f, 0f);
                assertFalse("Digital paddle chord must cancel Guide hold", scCtx.guideHold.active());
                assertTrue((connection.lastButtons & ControllerPacket.SPECIAL_BUTTON_FLAG) != 0);
                assertTrue((connection.lastButtons & ControllerPacket.PADDLE1_FLAG) != 0);

                // Release all, then test menu combo arm/release while capacitive touch remains held.
                handler.reportControllerState(43, 0, 0f, 0f, 0f, 0f, 0f, 0f);
                int menuCombo = ControllerPacket.BACK_FLAG | ControllerPacket.PLAY_FLAG
                        | ControllerPacket.LB_FLAG | ControllerPacket.RB_FLAG;
                handler.reportControllerState(43, menuCombo | SteamController2026Driver.LEFT_GRIP_TOUCH_FLAG,
                        0f, 0f, 0f, 0f, 0f, 0f);
                assertTrue("Menu combo must arm even when SC26 grip touch is active", scCtx.menuComboPending);
                handler.reportControllerState(43, SteamController2026Driver.LEFT_GRIP_TOUCH_FLAG,
                        0f, 0f, 0f, 0f, 0f, 0f);
                assertFalse("Menu combo must fire on release even while grip touch stays active", scCtx.menuComboPending);

                // On non-SC26 controller (Switch 2 Pro), 0x0040_0000 (C button) is a real button and cancels Guide hold.
                handler.deviceAdded(switch2);
                ControllerHandler.UsbDeviceContext swCtx = usbContexts.get(42);
                assertNotNull(swCtx);
                handler.reportControllerState(42, ControllerPacket.SPECIAL_BUTTON_FLAG, 0f, 0f, 0f, 0f, 0f, 0f);
                assertTrue(swCtx.guideHold.active());
                handler.reportControllerState(42,
                        ControllerPacket.SPECIAL_BUTTON_FLAG | SteamController2026Driver.SWITCH2_C_BUTTON_FLAG,
                        0f, 0f, 0f, 0f, 0f, 0f);
                assertFalse("Non-SC26 0x0040_0000 C-button must still cancel Guide hold", swCtx.guideHold.active());
            } finally {
                handler.destroy();
            }
        }
    }

    private static class Connection extends NvConnection {
        int inputs;
        int lastButtons;

        Connection() {
            super(null, new ComputerDetails.AddressTuple("127.0.0.1", 47989), 47984, "test",
                    new StreamConfiguration.Builder().build(), null, null);
        }

        @Override
        public boolean canSendInput() {
            return true;
        }

        @Override
        public boolean canSendControllerInput() {
            return true;
        }

        @Override
        public int sendControllerArrivalEvent(byte slot, short activeMask, byte type, int buttons, short capabilities) {
            return 0;
        }

        @Override
        public void sendControllerInput(short slot, short mask, int buttons, byte leftTrigger,
                                        byte rightTrigger, short leftX, short leftY, short rightX, short rightY) {
            inputs++;
            lastButtons = buttons;
        }
    }

    private static class Pad extends AbstractController {
        Pad() {
            super(42, null, 0x054c, 0x0ce6);
            type = MoonBridge.LI_CTYPE_PS;
            capabilities = (short) (MoonBridge.LI_CCAP_HAPTICS_PCM | MoonBridge.LI_CCAP_RUMBLE);
        }

        void setType(byte newType) {
            type = newType;
        }

        @Override public boolean start() { return true; }
        @Override public void stop() { }
        @Override public void rumble(short low, short high) { }
        @Override public void rumbleTriggers(short left, short right) { }
    }
}
