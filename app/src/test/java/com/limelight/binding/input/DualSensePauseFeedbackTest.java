package com.limelight.binding.input;

import android.app.Activity;
import android.app.Application;
import android.hardware.usb.UsbDevice;
import android.hardware.usb.UsbDeviceConnection;
import android.hardware.usb.UsbInterface;
import android.hardware.usb.UsbManager;

import com.limelight.binding.input.driver.DualSenseController;
import com.limelight.binding.input.driver.UsbDriverListener;
import com.limelight.binding.input.driver.UsbPads;
import com.limelight.binding.input.haptics.WaveformHapticsSink;
import com.limelight.nvstream.NvConnection;
import com.limelight.nvstream.StreamConfiguration;
import com.limelight.nvstream.http.ComputerDetails;
import com.limelight.nvstream.jni.MoonBridge;
import com.limelight.preferences.PreferenceConfiguration;

import org.junit.Before;
import org.junit.Test;
import org.junit.runner.RunWith;
import org.robolectric.Robolectric;
import org.robolectric.RobolectricTestRunner;
import org.robolectric.android.controller.ActivityController;
import org.robolectric.annotation.Config;
import org.robolectric.annotation.Implementation;
import org.robolectric.annotation.Implements;
import org.robolectric.shadow.api.Shadow;
import org.robolectric.util.ReflectionHelpers;

import java.lang.reflect.Constructor;
import java.util.ArrayList;
import java.util.Arrays;
import java.util.List;
import java.util.concurrent.CountDownLatch;
import java.util.concurrent.TimeUnit;

import static org.junit.Assert.*;

/**
 * Verifies that USB DualSense adaptive triggers and USB/companion waveform haptics pause for menus
 * and Release input ({@code pauseRumble}) as well as app switches ({@code holdGameOutput}), keep
 * headphone audio playing across menu pause, replay remembered triggers on resume, and forget a
 * slot's trigger memory when its last USB controller detaches.
 */
@RunWith(RobolectricTestRunner.class)
@Config(
        sdk = 34,
        application = Application.class,
        shadows = {UsbPads.Connection.class, DualSensePauseFeedbackTest.MoonBridgeWithUsbAudio.class},
        instrumentedPackages = "com.limelight.nvstream.jni")
public class DualSensePauseFeedbackTest {
    private static final int RIGHT_TRIGGER = 0x04;
    private static final int LEFT_TRIGGER = 0x08;
    private static final byte TRIGGER_OFF = 0x05;

    @Implements(MoonBridge.class)
    public static class MoonBridgeWithUsbAudio extends com.limelight.PcViewLifecycleTest.NoNativeMoonBridge {
        // Hold the first USB transfer so the playback thread cannot consume either test queue.
        static CountDownLatch writing;
        static CountDownLatch release;

        @Implementation
        protected static boolean writeUsbHaptics(long handle, byte[] samples) {
            writing.countDown();
            try {
                release.await();
                return true;
            } catch (InterruptedException e) {
                Thread.currentThread().interrupt();
                return false;
            }
        }

        @Implementation
        protected static boolean hostSupportsControlMessage(int type) {
            return true;
        }
    }

    private static final class RecordingConnection extends NvConnection {
        RecordingConnection() {
            super(null, new ComputerDetails.AddressTuple("127.0.0.1", 47989), 47984, "test",
                    new StreamConfiguration.Builder().build(), null, null);
        }

        @Override public boolean canSendInput() { return true; }
        @Override public boolean canSendControllerInput() { return true; }
    }

    private static final class RecordingCompanionSink implements WaveformHapticsSink {
        int offers;
        int discards;

        @Override public boolean isOperational() { return true; }
        @Override public void offer(int sequence, byte[] pcm) { offers++; }
        @Override public void discardPlayback() { discards++; }
        @Override public boolean isPlaybackActive() { return offers > 0; }
        @Override public void setOnPlaybackChanged(java.util.function.Consumer<Boolean> listener) {}
        @Override public boolean canTest() { return false; }
        @Override public boolean isTesting() { return false; }
        @Override public void testChannels() {}
        @Override public void cancelTest() {}
        @Override public void stop() {}
    }

    private static final UsbDriverListener NOOP_LISTENER = new UsbDriverListener() {
        @Override public void reportControllerState(int id, int buttons, float lx, float ly,
                                                    float rx, float ry, float lt, float rt) {}
        @Override public void reportControllerTouch(int id, byte eventType, int pointerId,
                                                    float x, float y, float pressure) {}
        @Override public void reportControllerMotion(int id, byte motionType, float x, float y, float z) {}
        @Override public void reportControllerBattery(int id, byte state, byte percentage) {}
        @Override public void deviceRemoved(com.limelight.binding.input.driver.AbstractController dev) {}
        @Override public void deviceAdded(com.limelight.binding.input.driver.AbstractController dev) {}
    };

    @Before
    public void resetUsb() {
        UsbPads.Connection.reset();
    }

    private static AutoCloseable newReadyDualSenseHaptics() throws Exception {
        Class<?> usbAudioClass = Class.forName("com.limelight.binding.input.driver.DualSenseUsbAudio");
        Constructor<?> usbAudioCtor = usbAudioClass.getDeclaredConstructor(
                UsbManager.class, UsbDevice.class, UsbDeviceConnection.class);
        usbAudioCtor.setAccessible(true);
        Object usbAudio = usbAudioCtor.newInstance(
                null, null, Shadow.newInstanceOf(UsbDeviceConnection.class));

        Class<?> hapticsClass = Class.forName("com.limelight.binding.input.driver.DualSenseHaptics");
        Constructor<?> hapticsCtor = hapticsClass.getDeclaredConstructor(
                usbAudioClass, java.util.function.Consumer.class);
        hapticsCtor.setAccessible(true);
        return (AutoCloseable) hapticsCtor.newInstance(
                usbAudio, (java.util.function.Consumer<Boolean>) ignored -> {});
    }

    private static void attachDualSense(
            ControllerHandler handler, DualSenseController pad, UsbDevice device,
            int controllerId, short slot, AutoCloseable haptics) throws Exception {
        UsbInterface hid = device.getInterface(0);
        ReflectionHelpers.setField(pad, "hidInterface", hid);
        ReflectionHelpers.setField(pad, "inEndpoint", hid.getEndpoint(0));
        ReflectionHelpers.setField(pad, "outEndpoint", hid.getEndpoint(1));
        Class<?> outputClass = Class.forName("com.limelight.binding.input.driver.DualSenseReport$Output");
        Constructor<?> outputCtor = outputClass.getDeclaredConstructor(boolean.class);
        outputCtor.setAccessible(true);
        ReflectionHelpers.setField(pad, "output", outputCtor.newInstance(true));
        if (haptics != null) {
            ReflectionHelpers.setField(pad, "haptics", haptics);
            ReflectionHelpers.setField(pad, "capabilities",
                    (short) (MoonBridge.LI_CCAP_RUMBLE | MoonBridge.LI_CCAP_HAPTICS_PCM));
        }
        ControllerHandler.UsbDeviceContext context = handler.new UsbDeviceContext();
        context.id = controllerId;
        context.device = pad;
        context.controllerNumber = slot;
        context.assignedControllerNumber = true;
        handler.usbDeviceContexts.put(controllerId, context);
        if (haptics != null) {
            handler.waveformControllers.put(slot, pad);
            handler.refreshWaveformControllerSnapshot();
        }
    }

    private static DualSenseController newAttachedDualSense(
            ControllerHandler handler, int controllerId, short slot, AutoCloseable haptics) throws Exception {
        UsbDevice device = UsbPads.dualSense("/dev/bus/usb/001/0" + controllerId);
        DualSenseController pad = new DualSenseController(
                device, Shadow.newInstanceOf(UsbDeviceConnection.class), controllerId, NOOP_LISTENER, null);
        attachDualSense(handler, pad, device, controllerId, slot, haptics);
        return pad;
    }

    private static final class RouterMonitorDualSense extends DualSenseController {
        private final ControllerUsbRouter router;
        final List<Boolean> setHeld = new ArrayList<>();
        final List<Boolean> releaseHeld = new ArrayList<>();

        RouterMonitorDualSense(ControllerUsbRouter router, UsbDevice device, int controllerId) {
            super(device, Shadow.newInstanceOf(UsbDeviceConnection.class), controllerId, NOOP_LISTENER, null);
            this.router = router;
        }

        @Override
        public void setAdaptiveTriggers(byte eventFlags, byte typeLeft, byte typeRight,
                                        byte[] left, byte[] right) {
            setHeld.add(Thread.holdsLock(router));
            super.setAdaptiveTriggers(eventFlags, typeLeft, typeRight, left, right);
        }

        @Override
        public void releaseAdaptiveTriggers() {
            releaseHeld.add(Thread.holdsLock(router));
            super.releaseAdaptiveTriggers();
        }
    }

    private static byte[] filled(int value) {
        byte[] out = new byte[10];
        Arrays.fill(out, (byte) value);
        return out;
    }

    private static void pauseRumble(ControllerHandler handler, boolean paused) {
        ReflectionHelpers.callInstanceMethod(handler, "pauseRumble",
                ReflectionHelpers.ClassParameter.from(boolean.class, paused));
    }

    @Test
    public void pauseRumbleSuppressesTriggersAndHapticsKeepsHeadphonesAndReplaysUpdatedTriggers() throws Exception {
        try (ActivityController<Activity> activity = Robolectric.buildActivity(Activity.class).create()) {
            RecordingConnection conn = new RecordingConnection();
            ControllerHandler handler = new ControllerHandler(
                    activity.get(), conn, null, new PreferenceConfiguration());
            MoonBridgeWithUsbAudio.writing = new CountDownLatch(1);
            MoonBridgeWithUsbAudio.release = new CountDownLatch(1);
            AutoCloseable haptics = newReadyDualSenseHaptics();
            DualSenseController pad = null;
            try {
                pad = newAttachedDualSense(handler, 70, (short) 0, haptics);
                RecordingCompanionSink companion = new RecordingCompanionSink();
                handler.companionWaveformSinks.put((short) 1, companion);
                assertTrue("USB playback started", MoonBridgeWithUsbAudio.writing.await(5, TimeUnit.SECONDS));
                // Queue headphone audio (must survive menu pause) and waveform haptics (must clear).
                Object headphonesQueue = ReflectionHelpers.getField(haptics, "headphones");
                short[] headphonePcm = new short[480];
                Arrays.fill(headphonePcm, (short) 1000);
                ReflectionHelpers.callInstanceMethod(haptics, "headphones",
                        ReflectionHelpers.ClassParameter.from(short[].class, headphonePcm),
                        ReflectionHelpers.ClassParameter.from(int.class, headphonePcm.length),
                        ReflectionHelpers.ClassParameter.from(float.class, 1.0f));
                int headphoneFrames = (int) ReflectionHelpers.callInstanceMethod(headphonesQueue, "queuedFrames");
                assertTrue(headphoneFrames > 0);

                byte[] hapticPcm = new byte[960];
                Arrays.fill(hapticPcm, (byte) 0x22);
                handler.handleControllerHaptics((short) 0, 1, hapticPcm);
                handler.handleControllerHaptics((short) 1, 1, hapticPcm);
                assertEquals(1, companion.offers);

                byte[] leftEffect = filled(0x31);
                byte[] rightEffect = filled(0x42);
                handler.handleSetAdaptiveTriggers((short) 0, (byte) (LEFT_TRIGGER | RIGHT_TRIGGER),
                        (byte) 0x02, (byte) 0x06, leftEffect, rightEffect);
                assertEquals((byte) 0x02, (byte) ReflectionHelpers.getField(pad, "triggerTypeLeft"));
                assertEquals((byte) 0x06, (byte) ReflectionHelpers.getField(pad, "triggerTypeRight"));

                // Menu open / Release input pauses feedback.
                Object hapticsQueue = ReflectionHelpers.getField(haptics, "queue");
                assertTrue((int) ReflectionHelpers.callInstanceMethod(hapticsQueue, "queuedFrames") > 0);
                pauseRumble(handler, true);
                assertEquals("USB waveform haptics queue must clear on pause",
                        0, (int) ReflectionHelpers.callInstanceMethod(hapticsQueue, "queuedFrames"));
                assertEquals("Headphone audio must keep playing across menu pause",
                        headphoneFrames, (int) ReflectionHelpers.callInstanceMethod(headphonesQueue, "queuedFrames"));
                assertEquals("Companion waveform sink must discard on pause", 1, companion.discards);
                assertEquals("Left trigger must turn off (0x05) on pause",
                        TRIGGER_OFF, (byte) ReflectionHelpers.getField(pad, "triggerTypeLeft"));
                assertEquals("Right trigger must turn off (0x05) on pause",
                        TRIGGER_OFF, (byte) ReflectionHelpers.getField(pad, "triggerTypeRight"));
                assertEquals(LEFT_TRIGGER | RIGHT_TRIGGER, (int) ReflectionHelpers.getField(pad, "triggerSides"));

                // Incoming haptics while paused are suppressed; incoming trigger updates are remembered only.
                handler.handleControllerHaptics((short) 0, 2, hapticPcm);
                handler.handleControllerHaptics((short) 1, 2, hapticPcm);
                assertEquals(0, (int) ReflectionHelpers.callInstanceMethod(hapticsQueue, "queuedFrames"));
                assertEquals(1, companion.offers);

                byte[] updatedRight = filled(0x55);
                handler.handleSetAdaptiveTriggers((short) 0, (byte) RIGHT_TRIGGER,
                        (byte) 0x00, (byte) 0x21, null, updatedRight);
                assertEquals("Trigger update while paused must not write to pad yet",
                        TRIGGER_OFF, (byte) ReflectionHelpers.getField(pad, "triggerTypeRight"));

                // Resume replays the merged remembered state (original left + updated right).
                ReflectionHelpers.setField(pad, "triggerSides", 0);
                pauseRumble(handler, false);
                assertEquals(LEFT_TRIGGER | RIGHT_TRIGGER, (int) ReflectionHelpers.getField(pad, "triggerSides"));
                assertEquals((byte) 0x02, (byte) ReflectionHelpers.getField(pad, "triggerTypeLeft"));
                assertEquals((byte) 0x21, (byte) ReflectionHelpers.getField(pad, "triggerTypeRight"));
                assertArrayEquals(leftEffect, (byte[]) ReflectionHelpers.getField(pad, "triggerLeft"));
                assertArrayEquals(updatedRight, (byte[]) ReflectionHelpers.getField(pad, "triggerRight"));

                // Waveform haptics resume cleanly too.
                handler.handleControllerHaptics((short) 1, 3, hapticPcm);
                assertEquals(2, companion.offers);
            } finally {
                MoonBridgeWithUsbAudio.release.countDown();
                if (pad != null) pad.stop();
                haptics.close();
                handler.destroy();
            }
        }
    }

    @Test
    public void holdGameOutputReplaysTriggersOnlyWhenNeitherHeldNorPausedAndDetachForgetsSlot() throws Exception {
        try (ActivityController<Activity> activity = Robolectric.buildActivity(Activity.class).create()) {
            RecordingConnection conn = new RecordingConnection();
            ControllerHandler handler = new ControllerHandler(
                    activity.get(), conn, null, new PreferenceConfiguration());
            DualSenseController pad = newAttachedDualSense(handler, 71, (short) 0, null);
            DualSenseController replacement = null;
            try {
                byte[] leftEffect = filled(0x19);
                handler.handleSetAdaptiveTriggers((short) 0, (byte) LEFT_TRIGGER,
                        (byte) 0x02, (byte) 0x00, leftEffect, null);

                // Standalone app switch: hold turns off triggers, un-hold replays remembered trigger.
                handler.holdGameOutput(true);
                assertEquals(TRIGGER_OFF, (byte) ReflectionHelpers.getField(pad, "triggerTypeLeft"));
                ReflectionHelpers.setField(pad, "triggerSides", 0);
                handler.holdGameOutput(false);
                assertEquals(LEFT_TRIGGER, (int) ReflectionHelpers.getField(pad, "triggerSides"));
                assertEquals((byte) 0x02, (byte) ReflectionHelpers.getField(pad, "triggerTypeLeft"));
                assertArrayEquals(leftEffect, (byte[]) ReflectionHelpers.getField(pad, "triggerLeft"));

                // Combined pause + hold: releasing hold while still paused must NOT replay yet.
                pauseRumble(handler, true);
                handler.holdGameOutput(true);
                ReflectionHelpers.setField(pad, "triggerSides", 0);
                handler.holdGameOutput(false);
                assertEquals(0, (int) ReflectionHelpers.getField(pad, "triggerSides"));
                assertEquals(TRIGGER_OFF, (byte) ReflectionHelpers.getField(pad, "triggerTypeLeft"));

                // Releasing pause now restores the remembered effect.
                pauseRumble(handler, false);
                assertEquals(LEFT_TRIGGER, (int) ReflectionHelpers.getField(pad, "triggerSides"));
                assertEquals((byte) 0x02, (byte) ReflectionHelpers.getField(pad, "triggerTypeLeft"));

                // Detaching the last USB controller on slot 0 forgets remembered trigger memory.
                pauseRumble(handler, true);
                handler.deviceRemoved(pad);
                replacement = newAttachedDualSense(handler, 72, (short) 0, null);
                ReflectionHelpers.setField(replacement, "triggerSides", 0);
                pauseRumble(handler, false);
                assertEquals("A new controller in the detached slot must not inherit stale trigger memory",
                        0, (int) ReflectionHelpers.getField(replacement, "triggerSides"));
            } finally {
                pad.stop();
                if (replacement != null) replacement.stop();
                handler.destroy();
            }
        }
    }

    @Test
    public void triggerReplayAndSuppressionRunUnderRouterMonitor() throws Exception {
        try (ActivityController<Activity> activity = Robolectric.buildActivity(Activity.class).create()) {
            RecordingConnection conn = new RecordingConnection();
            ControllerHandler handler = new ControllerHandler(
                    activity.get(), conn, null, new PreferenceConfiguration());
            UsbDevice device = UsbPads.dualSense("/dev/bus/usb/001/072");
            RouterMonitorDualSense pad = new RouterMonitorDualSense(handler.usb, device, 72);
            attachDualSense(handler, pad, device, 72, (short) 0, null);
            try {
                byte[] leftEffect = filled(0x2A);
                handler.handleSetAdaptiveTriggers((short) 0, (byte) LEFT_TRIGGER,
                        (byte) 0x02, (byte) 0x00, leftEffect, null);
                assertEquals(1, pad.setHeld.size());
                assertTrue("host trigger update must hold the router monitor", pad.setHeld.get(0));

                pad.setHeld.clear();
                pad.releaseHeld.clear();
                handler.holdGameOutput(true);
                assertFalse("hold must release triggers on the router monitor", pad.releaseHeld.isEmpty());
                assertTrue(pad.releaseHeld.get(0));
                handler.holdGameOutput(false);
                assertFalse("unhold must replay triggers on the router monitor", pad.setHeld.isEmpty());
                assertTrue(pad.setHeld.get(0));

                pad.setHeld.clear();
                pad.releaseHeld.clear();
                pauseRumble(handler, true);
                assertFalse("pause must release triggers on the router monitor", pad.releaseHeld.isEmpty());
                assertTrue(pad.releaseHeld.get(0));
                assertTrue("paused trigger updates must not reach the pad", pad.setHeld.isEmpty());

                pauseRumble(handler, false);
                assertFalse("resume must replay triggers on the router monitor", pad.setHeld.isEmpty());
                assertTrue(pad.setHeld.get(0));
            } finally {
                pad.stop();
                handler.destroy();
            }
        }
    }
}
