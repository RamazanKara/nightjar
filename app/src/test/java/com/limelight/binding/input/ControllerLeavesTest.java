package com.limelight.binding.input;

import android.app.Activity;
import android.app.Application;
import android.os.Looper;
import android.view.InputDevice;
import android.view.KeyEvent;

import com.limelight.binding.input.ControllerPreparationTestSupport.Connection;
import com.limelight.binding.input.ControllerPreparationTestSupport.Pad;
import com.limelight.nvstream.input.ControllerPacket;
import com.limelight.preferences.PreferenceConfiguration;

import org.junit.Test;
import org.junit.runner.RunWith;
import org.robolectric.Robolectric;
import org.robolectric.RobolectricTestRunner;
import org.robolectric.android.controller.ActivityController;
import org.robolectric.annotation.Config;

import java.lang.reflect.Proxy;
import java.time.Duration;
import java.util.ArrayList;
import java.util.List;
import java.util.function.BiConsumer;

import static com.limelight.binding.input.ControllerPreparationTestSupport.JOYPAD;
import static com.limelight.binding.input.ControllerPreparationTestSupport.addInputDevice;
import static com.limelight.binding.input.ControllerPreparationTestSupport.contexts;
import static com.limelight.binding.input.ControllerPreparationTestSupport.send;
import static org.junit.Assert.*;
import static org.robolectric.Shadows.shadowOf;

/** What a controller that leaves, or that Android reports as changed, does to the input that goes on. */
@RunWith(RobolectricTestRunner.class)
@Config(sdk = 29, application = Application.class,
        shadows = ControllerPreparationTestSupport.ControllerBridge.class,
        instrumentedPackages = "com.limelight.nvstream.jni")
public class ControllerLeavesTest {
    private static final int A = ControllerPacket.A_FLAG, B = ControllerPacket.B_FLAG, START = ControllerPacket.PLAY_FLAG;

    /** Keeps each packet with its left stick. */
    private static final class Wire extends Connection {
        final List<String> sent = new ArrayList<>();
        Wire() { super(73); }
        @Override public boolean canSendControllerInput() { return true; }
        @Override public int sendControllerArrivalEvent(byte slot, short mask, byte type, int buttons, short caps) {
            sent.add("arrival " + slot);
            return super.sendControllerArrivalEvent(slot, mask, type, buttons, caps);
        }
        @Override public void sendControllerInput(short slot, short mask, int buttons, byte leftTrigger,
                                                  byte rightTrigger, short leftX, short leftY, short rightX, short rightY) {
            sent.add(slot + ": " + buttons + " " + leftX);
            super.sendControllerInput(slot, mask, buttons, leftTrigger, rightTrigger, leftX, leftY, rightX, rightY);
        }
        String last() { return sent.get(sent.size() - 1); }
    }

    private static void withHandler(boolean multiController, BiConsumer<Activity, ControllerHandler> test, Wire wire) {
        try (ActivityController<Activity> activity = Robolectric.buildActivity(Activity.class).create()) {
            shadowOf(activity.get().getApplication()).declareComponentUnbindable(
                    new android.content.ComponentName("com.nvidia.blakepairing", "com.nvidia.blakepairing.AccessoryService"));
            PreferenceConfiguration prefs = new PreferenceConfiguration();
            prefs.multiController = multiController;
            ControllerHandler handler = new ControllerHandler(activity.get(), wire, null, prefs);
            try {
                test.accept(activity.get(), handler);
            } finally {
                handler.destroy();
            }
        }
    }

    /** What the first button press of an attached pad does. */
    private static ControllerHandler.InputDeviceContext join(Activity activity, ControllerHandler handler, int id,
                                                             boolean external) {
        addInputDevice(activity, id, external, JOYPAD);
        ControllerHandler.InputDeviceContext pad =
                handler.slots.getOrCreateInputDeviceContext(id, InputDevice.getDevice(id));
        send(handler, pad);
        assertSame(pad, contexts(handler).get(id));
        assertEquals("they share a player", 0, pad.controllerNumber);
        return pad;
    }

    @Test
    public void whatAnotherPadOnThePlayerHoldsStaysHeld() {
        Wire wire = new Wire();
        withHandler(false, (activity, handler) -> {
            ControllerHandler.InputDeviceContext stays = join(activity, handler, 2, true);
            ControllerHandler.InputDeviceContext leaves = join(activity, handler, 4, true);
            stays.inputMap = A;
            stays.leftStickX = 12000;
            leaves.inputMap = B;
            send(handler, leaves);
            assertEquals("0: " + (A | B) + " 12000", wire.last());

            int before = wire.sent.size();
            handler.onInputDeviceRemoved(4);
            assertEquals("0: " + A + " 12000", wire.last());
            assertFalse("not even for a moment", wire.sent.subList(before, wire.sent.size()).contains("0: 0 0"));
            assertEquals(1, wire.activeMask & 1);

            // The last one leaves nothing held.
            handler.onInputDeviceRemoved(2);
            assertEquals("0: 0 0", wire.last());
        }, wire);
    }

    /** One pad plays the game while the other one is the mouse. */
    @Test
    public void aPadThatWasTheMouseLeavesTheOthersInputAlone() {
        Wire wire = new Wire();
        withHandler(false, (activity, handler) -> {
            ControllerHandler.InputDeviceContext stays = join(activity, handler, 2, true);
            ControllerHandler.InputDeviceContext leaves = join(activity, handler, 4, true);
            stays.inputMap = A;
            send(handler, stays);
            leaves.mouseEmulationActive = true;
            handler.onInputDeviceRemoved(4);
            assertEquals("0: " + A + " 0", wire.last());
        }, wire);
    }

    @Test
    public void theBuiltInControlsKeepWhatTheyHoldAsTheirPlayersPadLeaves() {
        Wire wire = new Wire();
        withHandler(true, (activity, handler) -> {
            handler.connectionStarted = true;
            ControllerHandler.InputDeviceContext builtIn = join(activity, handler, 1, false);
            join(activity, handler, 2, true);
            builtIn.inputMap = A;
            send(handler, builtIn);
            int before = wire.sent.size();
            handler.onInputDeviceRemoved(2);
            List<String> after = wire.sent.subList(before, wire.sent.size());
            assertTrue(after.toString(), after.contains("arrival 0"));
            assertEquals("the pad that arrives begins with nothing held", "0: " + A + " 0", wire.last());
            assertFalse(after.toString(), after.contains("0: 0 0"));
        }, wire);
    }

    @Test
    public void aUsbPadThatLeavesLeavesTheOtherOnesInputAlone() {
        Wire wire = new Wire();
        withHandler(false, (activity, handler) -> {
            Pad stays = new Pad(42, (short) 0), leaves = new Pad(43, (short) 0);
            handler.deviceAdded(stays);
            handler.deviceAdded(leaves);
            handler.reportControllerState(43, B, 0, 0, 0, 0, 0, 0);
            handler.reportControllerState(42, A, 0, 0, 0, 0, 0, 0);
            assertEquals("0: " + (A | B) + " 0", wire.last());
            handler.deviceRemoved(leaves);
            assertEquals("0: " + A + " 0", wire.last());
        }, wire);
    }

    private static ControllerHandler.RadialWheelHost wheel(List<Object> gone) {
        return (ControllerHandler.RadialWheelHost) Proxy.newProxyInstance(ControllerLeavesTest.class.getClassLoader(),
                new Class<?>[] {ControllerHandler.RadialWheelHost.class}, (proxy, method, args) -> {
                    switch (method.getName()) {
                        case "onStartDown": return StartRadialWheelState.StartDownAction.HOLD_START;
                        case "onStartUp": return StartRadialWheelState.StartUpAction.TAP;
                        case "onOwnerGone": gone.add(args[0]); return null;
                        default: return method.getReturnType() == boolean.class ? false : null;
                    }
                });
    }

    @Test
    public void theWheelHearsOfEveryControllerThatLeaves() {
        List<Object> gone = new ArrayList<>();
        Wire wire = new Wire();
        withHandler(true, (activity, handler) -> {
            handler.setRadialWheelHost(wheel(gone));
            ControllerHandler.InputDeviceContext pad = join(activity, handler, 2, true);
            handler.onInputDeviceRemoved(2);
            assertTrue(gone.contains(pad));

            gone.clear();
            Pad usb = new Pad(42, (short) 0);
            handler.deviceAdded(usb);
            handler.reportControllerState(42, A, 0, 0, 0, 0, 0, 0);
            Object context = handler.usbDeviceContexts.get(42);
            assertNotNull(context);
            handler.deviceRemoved(usb);
            assertTrue(gone.contains(context));
        }, wire);
    }

    /** Capturing the pointer has Android report some pads as changed, in the middle of whatever they do. */
    @Test
    public void aStartTapEndsWhenItsControllerChangesDuringIt() {
        Wire wire = new Wire();
        withHandler(true, (activity, handler) -> {
            handler.setRadialWheelHost(wheel(new ArrayList<>()));
            handler.defaultContext.assignedControllerNumber = true;
            for (int action : new int[] {KeyEvent.ACTION_DOWN, KeyEvent.ACTION_UP}) {
                KeyEvent start = new KeyEvent(1000, 1000, action, KeyEvent.KEYCODE_BUTTON_START, 0, 0, 0, 0);
                if (action == KeyEvent.ACTION_DOWN) handler.handleButtonDown(start);
                else handler.handleButtonUp(start);
            }
            assertEquals("the tap is on its way", "0: " + START + " 0", wire.last());

            ControllerHandler.InputDeviceContext changed = handler.new InputDeviceContext();
            handler.lifecycle.migrateInputDeviceContext(changed, handler.defaultContext);
            assertEquals("0: 0 0", wire.last());
            assertEquals("nothing would let it go later", 0, changed.inputMap & START);
            int sent = wire.sent.size();
            shadowOf(Looper.getMainLooper()).idleFor(Duration.ofMillis(200));
            assertEquals(sent, wire.sent.size());
        }, wire);
    }
}
