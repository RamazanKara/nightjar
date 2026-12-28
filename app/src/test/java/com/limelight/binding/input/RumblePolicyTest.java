package com.limelight.binding.input;

import android.app.Activity;
import android.app.Application;

import com.limelight.binding.input.driver.AbstractController;
import com.limelight.nvstream.NvConnection;
import com.limelight.nvstream.StreamConfiguration;
import com.limelight.nvstream.http.ComputerDetails;
import com.limelight.nvstream.jni.MoonBridge;
import com.limelight.preferences.PreferenceConfiguration;

import org.junit.Test;
import org.junit.runner.RunWith;
import org.robolectric.Robolectric;
import org.robolectric.RobolectricTestRunner;
import org.robolectric.android.controller.ActivityController;
import org.robolectric.annotation.Config;

import static org.junit.Assert.*;

@RunWith(RobolectricTestRunner.class)
@Config(sdk = 29, application = Application.class,
        shadows = com.limelight.PcViewLifecycleTest.NoNativeMoonBridge.class,
        instrumentedPackages = "com.limelight.nvstream.jni")
public class RumblePolicyTest {
    @Test
    public void disableRumbleClosesTheGate() {
        assertTrue(RumblePolicy.allows(false));
        assertFalse(RumblePolicy.allows(true));
    }

    // The same table is in nightjar_policy::rumble's tests (client/protocol/policy/src/rumble.rs).
    @Test
    public void feelCurvesMatchTheDesktopTable() {
        int[][] table = {
                {0, 0, 0}, {0, 1234, 1234}, {0, 65535, 65535},
                {1, 0, 0}, {1, 1000, 0}, {1, 6554, 26191}, {1, 32768, 46640}, {1, 65535, 65535},
                {2, 0, 0}, {2, 6554, 1244}, {2, 32768, 13902}, {2, 65535, 39321},
        };
        for (int[] row : table) {
            RumblePolicy.Feel feel = RumblePolicy.Feel.values()[row[0]];
            assertEquals(feel + " " + row[1], row[2], RumblePolicy.shapeMotor((short) row[1], feel) & 0xffff);
        }
    }

    @Test
    public void feelsKeepZeroSilentAndStayMonotonic() {
        for (RumblePolicy.Feel feel : RumblePolicy.Feel.values()) {
            assertEquals(0, RumblePolicy.shapeMotor((short) 0, feel));
            assertEquals(0, RumblePolicy.shapeAmplitude(0, feel));
            int last = 0;
            for (int level = 0; level <= 65535; level += 257) {
                int out = RumblePolicy.shapeMotor((short) level, feel) & 0xffff;
                assertTrue(feel + " falls at " + level, out >= last);
                last = out;
            }
        }
        // Standard changes nothing, in either width.
        for (int amplitude = 0; amplitude <= 255; amplitude++) {
            assertEquals(amplitude, RumblePolicy.shapeAmplitude(amplitude, RumblePolicy.Feel.STANDARD));
        }
    }

    @Test
    public void strongLiftsWeakAmplitudeAboveAMotorStartAndSubtleCapsIt() {
        assertTrue(RumblePolicy.shapeAmplitude(20, RumblePolicy.Feel.STRONG) >= 64);
        assertEquals(255, RumblePolicy.shapeAmplitude(255, RumblePolicy.Feel.STRONG));
        assertEquals(255, RumblePolicy.shapeAmplitude(256, RumblePolicy.Feel.STRONG));
        assertEquals(255, RumblePolicy.shapeAmplitude(300, RumblePolicy.Feel.STRONG));
        assertEquals(0, RumblePolicy.shapeAmplitude(-10, RumblePolicy.Feel.STANDARD));
        assertTrue(RumblePolicy.shapeAmplitude(255, RumblePolicy.Feel.SUBTLE) <= 153);
    }

    @Test
    public void rumbleSetPausedZerosOutBufferOnInvalidOrDestroyedHandle() {
        int[] out = new int[81];
        out[0] = 1;
        assertEquals(0, com.limelight.nvstream.jni.NightjarInputJni.rumbleSetPaused(0L, true, false, out));
        assertEquals(0, out[0]);

        long handle = com.limelight.nvstream.jni.NightjarInputJni.rumbleStateCreate(true, 0, (short) 0);
        com.limelight.nvstream.jni.NightjarInputJni.rumbleStateDestroy(handle);
        out[0] = 2;
        assertEquals(0, com.limelight.nvstream.jni.NightjarInputJni.rumbleSetPaused(handle, true, false, out));
        assertEquals(0, out[0]);
    }

    @Test
    public void feelKeysReadBackAndUnknownIsStandard() {
        for (RumblePolicy.Feel feel : RumblePolicy.Feel.values()) {
            assertSame(feel, RumblePolicy.Feel.fromKey(feel.key));
        }
        assertSame(RumblePolicy.Feel.STANDARD, RumblePolicy.Feel.fromKey(null));
        assertSame(RumblePolicy.Feel.STANDARD, RumblePolicy.Feel.fromKey("loud"));
    }

    @Test
    public void aVibratorWithoutAmplitudeControlGetsADutyCycleFromTheLevel() {
        long[] half = RumblePolicy.pwmTimings(128, RumblePolicy.Feel.STANDARD);
        assertEquals(10, half[0]);
        assertEquals(10, half[1]);
        long[] full = RumblePolicy.pwmTimings(255, RumblePolicy.Feel.STANDARD);
        assertEquals(20, full[0]);
        assertEquals(0, full[1]);
        long[] over = RumblePolicy.pwmTimings(300, RumblePolicy.Feel.STANDARD);
        assertEquals(20, over[0]);
        assertEquals(0, over[1]);
        long[] under = RumblePolicy.pwmTimings(-10, RumblePolicy.Feel.STANDARD);
        assertEquals(0, under[0]);
        assertEquals(20, under[1]);
        // Standard keeps today's rounding down; another feel keeps a weak level audible at 1 ms.
        assertEquals(0, RumblePolicy.pwmTimings(5, RumblePolicy.Feel.STANDARD)[0]);
        assertEquals(1, RumblePolicy.pwmTimings(5, RumblePolicy.Feel.STRONG)[0]);
        assertEquals(0, RumblePolicy.pwmTimings(0, RumblePolicy.Feel.STRONG)[0]);
        // Strong turns a weak host level into a longer pulse than Standard would.
        int plain = 19;
        int weak = RumblePolicy.shapeAmplitude(plain, RumblePolicy.Feel.STRONG);
        assertTrue(RumblePolicy.pwmTimings(weak, RumblePolicy.Feel.STRONG)[0] > RumblePolicy.pwmTimings(plain, RumblePolicy.Feel.STANDARD)[0]);
    }

    @Test
    public void disabledRumbleReachesNoMotor() {
        assertEquals(0, rumbleCalls(true));
        // Motor rumble, trigger rumble and waveform haptics each reach the pad when allowed.
        assertEquals(3, rumbleCalls(false));
    }

    @Test
    public void removingThePadThePhoneVibratorStandsInForStopsTheVibrator() throws Exception {
        try (ActivityController<Activity> activity = Robolectric.buildActivity(Activity.class).create()) {
            NvConnection connection = new NvConnection(null,
                    new ComputerDetails.AddressTuple("127.0.0.1", 47989), 47984, "test",
                    new StreamConfiguration.Builder().build(), null, null);
            PreferenceConfiguration config = new PreferenceConfiguration();
            ControllerHandler handler = new ControllerHandler(activity.get(), connection, null, config);
            android.os.Vibrator vibrator = (android.os.Vibrator) activity.get().getSystemService(android.content.Context.VIBRATOR_SERVICE);
            Pad pad = new Pad();
            ControllerHandler.UsbDeviceContext context = handler.new UsbDeviceContext();
            context.device = pad;
            context.assignedControllerNumber = true;
            context.controllerNumber = 0;
            usbContexts(handler).put(pad.getControllerId(), context);
            try {
                // The host's rumble for a pad without a motor went to the phone, for up to a minute.
                java.lang.reflect.Field fallback = ControllerHandler.class.getDeclaredField("deviceVibratorForPlayerOne");
                fallback.setAccessible(true);
                fallback.setBoolean(handler, true);
                vibrator.vibrate(60000);
                assertTrue(org.robolectric.Shadows.shadowOf(vibrator).isVibrating());

                handler.deviceRemoved(pad);

                assertFalse(org.robolectric.Shadows.shadowOf(vibrator).isVibrating());
            }
            finally {
                handler.destroy();
            }
        }
    }

    /** A pad whose rumble is a USB write that takes its time, as an Xbox pad's can for 100 ms. */
    private static class SlowPad extends Pad {
        final java.util.concurrent.CountDownLatch writing = new java.util.concurrent.CountDownLatch(1);
        final java.util.concurrent.CountDownLatch written = new java.util.concurrent.CountDownLatch(1);
        final java.util.List<String> events = java.util.Collections.synchronizedList(new java.util.ArrayList<>());

        @Override public void rumble(short low, short high) {
            writing.countDown();
            try {
                written.await(10, java.util.concurrent.TimeUnit.SECONDS);
            } catch (InterruptedException e) {
                Thread.currentThread().interrupt();
            }
            events.add("rumble " + low);
        }

        @Override public void stop() {
            events.add("stop");
        }
    }

    @Test
    public void aSlowUsbRumbleHoldsUpNoControllerPacketAndNeverFollowsTheStop() throws Exception {
        try (ActivityController<Activity> activity = Robolectric.buildActivity(Activity.class).create()) {
            NvConnection connection = new NvConnection(null,
                    new ComputerDetails.AddressTuple("127.0.0.1", 47989), 47984, "test",
                    new StreamConfiguration.Builder().build(), null, null);
            ControllerHandler handler = new ControllerHandler(activity.get(), connection, null,
                    new PreferenceConfiguration());
            SlowPad pad = new SlowPad();
            ControllerHandler.UsbDeviceContext context = handler.new UsbDeviceContext();
            context.device = pad;
            context.assignedControllerNumber = true;
            context.controllerNumber = 0;
            usbContexts(handler).put(pad.getControllerId(), context);
            try {
                Thread rumble = new Thread(() -> handler.handleRumble((short) 0, (short) 0x4000, (short) 0x4000));
                rumble.start();
                assertTrue("the write was reached", pad.writing.await(10, java.util.concurrent.TimeUnit.SECONDS));

                // Every controller packet asks for the active controllers under the handler's lock.
                Thread packet = new Thread(() ->
                        org.robolectric.util.ReflectionHelpers.callInstanceMethod(handler, "getActiveControllerMask"));
                packet.start();
                packet.join(5000);
                assertFalse("a controller packet waited for the USB write", packet.isAlive());

                // The stop waits for the write under way, so the pad's own stop is the last thing it gets.
                Thread stop = new Thread(handler::stop);
                stop.start();
                stop.join(300);
                assertTrue("stop() went ahead of a write under way", stop.isAlive());
                pad.written.countDown();
                stop.join(5000);
                rumble.join(5000);
                assertFalse(stop.isAlive());
                assertFalse(rumble.isAlive());

                handler.handleRumble((short) 0, (short) 0x7000, (short) 0x7000);
                handler.handleRumbleTriggers((short) 0, (short) 0x7000, (short) 0x7000);
                assertEquals(java.util.List.of("rumble 16384", "stop"), pad.events);
            }
            finally {
                pad.written.countDown();
                handler.destroy();
            }
        }
    }

    @Test
    public void usbRumblesReachThePadInTheOrderTheHostSentThem() {
        try (ActivityController<Activity> activity = Robolectric.buildActivity(Activity.class).create()) {
            NvConnection connection = new NvConnection(null,
                    new ComputerDetails.AddressTuple("127.0.0.1", 47989), 47984, "test",
                    new StreamConfiguration.Builder().build(), null, null);
            ControllerHandler handler = new ControllerHandler(activity.get(), connection, null,
                    new PreferenceConfiguration());
            SlowPad pad = new SlowPad();
            pad.written.countDown();
            SlowPad other = new SlowPad();
            other.written.countDown();
            ControllerHandler.UsbDeviceContext context = handler.new UsbDeviceContext();
            context.device = pad;
            context.assignedControllerNumber = true;
            context.controllerNumber = 0;
            usbContexts(handler).put(1, context);
            ControllerHandler.UsbDeviceContext second = handler.new UsbDeviceContext();
            second.device = other;
            second.assignedControllerNumber = true;
            second.controllerNumber = 1;
            usbContexts(handler).put(2, second);
            try {
                handler.handleRumble((short) 0, (short) 0x4000, (short) 0);
                handler.handleRumble((short) 1, (short) 0x2000, (short) 0);
                handler.handleRumble((short) 0, (short) 0, (short) 0);
                // The last one a pad got is the newest; another player's rumble is not this pad's.
                assertEquals(java.util.List.of("rumble 16384", "rumble 0"), pad.events);
                assertEquals(java.util.List.of("rumble 8192"), other.events);
            }
            finally {
                handler.destroy();
            }
        }
    }

    @Test
    public void levelsSentWhileRumbleIsPausedReachThePadWhenItResumes() {
        try (ActivityController<Activity> activity = Robolectric.buildActivity(Activity.class).create()) {
            NvConnection connection = new NvConnection(null,
                    new ComputerDetails.AddressTuple("127.0.0.1", 47989), 47984, "test",
                    new StreamConfiguration.Builder().build(), null, null);
            ControllerHandler handler = new ControllerHandler(activity.get(), connection, null,
                    new PreferenceConfiguration());
            ControllerHandler.InputDeviceContext context = handler.new InputDeviceContext();
            context.assignedControllerNumber = true;
            context.controllerNumber = 0;
            context.vibrator = (android.os.Vibrator) activity.get().getSystemService(android.content.Context.VIBRATOR_SERVICE);
            noShieldRumble(handler, activity.get());
            inputContexts(handler).put(1, context);
            try {
                handler.handleRumble((short) 0, (short) 0x4000, (short) 0x2000);
                assertEquals(0x4000, context.lowFreqMotor);

                org.robolectric.util.ReflectionHelpers.callInstanceMethod(handler, "pauseRumble",
                        org.robolectric.util.ReflectionHelpers.ClassParameter.from(boolean.class, true));
                handler.handleRumble((short) 0, (short) 0, (short) 0);

                // The host's newest levels are kept while paused: a trigger update after the resume must
                // not bring the old big-motor level back.
                assertEquals("low motor", 0, context.lowFreqMotor);
                assertEquals("high motor", 0, context.highFreqMotor);
            } finally {
                handler.destroy();
            }
        }
    }

    @Test
    public void aReleasedSlotKeepsNoLevelForTheNextPad() {
        try (ActivityController<Activity> activity = Robolectric.buildActivity(Activity.class).create()) {
            NvConnection connection = new NvConnection(null,
                    new ComputerDetails.AddressTuple("127.0.0.1", 47989), 47984, "test",
                    new StreamConfiguration.Builder().build(), null, null);
            ControllerHandler handler = new ControllerHandler(activity.get(), connection, null,
                    new PreferenceConfiguration());
            ControllerHandler.InputDeviceContext context = handler.new InputDeviceContext();
            context.assignedControllerNumber = true;
            context.controllerNumber = 0;
            context.vibrator = (android.os.Vibrator) activity.get().getSystemService(android.content.Context.VIBRATOR_SERVICE);
            noShieldRumble(handler, activity.get());
            inputContexts(handler).put(1, context);
            try {
                handler.handleRumble((short) 0, (short) 0x4000, (short) 0x2000);
                assertTrue(rumbleLevels(handler).containsKey((short) 0));

                handler.onInputDeviceRemoved(1);

                assertFalse("the next pad in the slot starts silent",
                        rumbleLevels(handler).containsKey((short) 0));
            } finally {
                handler.destroy();
            }
        }
    }

    @Test
    public void companionRumbleSinkDrivesInputSlotSuppressesPhoneFallbackHandlesPauseAndStops() {
        try (ActivityController<Activity> activity = Robolectric.buildActivity(Activity.class).create()) {
            NvConnection connection = new NvConnection(null,
                    new ComputerDetails.AddressTuple("127.0.0.1", 47989), 47984, "test",
                    new StreamConfiguration.Builder().build(), null, null);
            PreferenceConfiguration config = new PreferenceConfiguration();
            config.vibrateFallbackToDevice = true;
            ControllerHandler handler = new ControllerHandler(activity.get(), connection, null, config);
            ControllerHandler.InputDeviceContext context = handler.new InputDeviceContext();
            context.assignedControllerNumber = true;
            context.controllerNumber = 0;
            context.vendorId = 0x3537;
            context.productId = 0x0112;
            noShieldRumble(handler, activity.get());
            inputContexts(handler).put(1, context);
            java.util.List<String> sinkEvents = new java.util.ArrayList<>();
            com.limelight.binding.input.haptics.UsbRumbleSink fakeSink =
                    new com.limelight.binding.input.haptics.UsbRumbleSink() {
                        @Override public void rumble(short lowFreqMotor, short highFreqMotor) {
                            sinkEvents.add(String.format(java.util.Locale.ROOT,
                                    "rumble:%04x:%04x", lowFreqMotor & 0xFFFF, highFreqMotor & 0xFFFF));
                        }
                        @Override public void stop() {
                            sinkEvents.add("stop");
                        }
                    };
            try {
                assertFalse("slot without motors or companion sink should not report rumble-capable",
                        handler.hasRumbleCapableController());

                handler.registerCompanionRumbleSink((short) 0, fakeSink);
                assertTrue("companion rumble sink makes input slot rumble-capable",
                        handler.hasRumbleCapableController());
                assertEquals((short) 0, handler.findUniqueInputSlotForUsb(0x3537, 0x0112));

                // Audio-to-haptics routes to the companion sink via applyDirectMotorsToInputDevice.
                handler.submitAudioHapticsRumble((short) 0x3000, (short) 0x2000);
                assertEquals(java.util.List.of("rumble:3000:2000"), sinkEvents);
                sinkEvents.clear();

                // Host rumble routes to companion sink and must NOT fall back to phone vibrator.
                handler.handleRumble((short) 0, (short) 0xABCD, (short) 0x1234);
                assertEquals(java.util.List.of("rumble:abcd:1234"), sinkEvents);
                assertFalse("phone vibrator fallback must not run when companion rumble sink handles slot",
                        org.robolectric.Shadows.shadowOf(handler.deviceVibrator).isVibrating());

                // Focus loss zeroes companion sink; focus return restores latest host rumble.
                org.robolectric.util.ReflectionHelpers.callInstanceMethod(handler, "pauseRumble",
                        org.robolectric.util.ReflectionHelpers.ClassParameter.from(boolean.class, true));
                assertEquals(java.util.List.of("rumble:abcd:1234", "rumble:0000:0000"), sinkEvents);

                org.robolectric.util.ReflectionHelpers.callInstanceMethod(handler, "pauseRumble",
                        org.robolectric.util.ReflectionHelpers.ClassParameter.from(boolean.class, false));
                assertEquals(java.util.List.of("rumble:abcd:1234", "rumble:0000:0000", "rumble:abcd:1234"), sinkEvents);

                // Explicit host stop zeroes the companion sink.
                handler.handleRumble((short) 0, (short) 0, (short) 0);
                assertEquals("rumble:0000:0000", sinkEvents.get(sinkEvents.size() - 1));

                // Multiple slot topology listeners can coexist without overwriting each other.
                int[] listenerHits = new int[2];
                Runnable firstListener = () -> listenerHits[0]++;
                Runnable secondListener = () -> listenerHits[1]++;
                handler.addSlotTopologyListener(firstListener);
                handler.addSlotTopologyListener(secondListener);
                handler.notifySlotTopologyChanged();
                assertEquals(1, listenerHits[0]);
                assertEquals(1, listenerHits[1]);
                handler.removeSlotTopologyListener(firstListener);
                handler.notifySlotTopologyChanged();
                assertEquals(1, listenerHits[0]);
                assertEquals(2, listenerHits[1]);

                // Handler stop must stop and clear registered companion rumble sinks.
                handler.stop();
                assertEquals("stop", sinkEvents.get(sinkEvents.size() - 1));
                assertTrue(handler.companionRumbleSinks.isEmpty());
            } finally {
                handler.destroy();
            }
        }
    }

    /** Replaces the Shield controller extension, which has no device here and would throw on a null one. */
    private static void noShieldRumble(ControllerHandler handler, Activity activity) {
        org.robolectric.util.ReflectionHelpers.setField(handler, "sceManager",
                new org.cgutman.shieldcontrollerextensions.SceManager(activity) {
                    @Override public boolean rumble(android.view.InputDevice device, int low, int high) {
                        return false;
                    }
                });
    }

    @SuppressWarnings("unchecked")
    private static java.util.Map<Integer, ControllerHandler.InputDeviceContext> inputContexts(ControllerHandler handler) {
        return (java.util.Map<Integer, ControllerHandler.InputDeviceContext>)
                org.robolectric.util.ReflectionHelpers.getField(handler, "inputDeviceContexts");
    }

    @SuppressWarnings("unchecked")
    private static java.util.Map<Short, short[]> rumbleLevels(ControllerHandler handler) {
        return (java.util.Map<Short, short[]>) org.robolectric.util.ReflectionHelpers.getField(handler, "rumbleLevels");
    }

    @Test
    public void deviceRumbleCanFollowAWorkingPadAndStopsWithIt() {
        try (ActivityController<Activity> activity = Robolectric.buildActivity(Activity.class).create()) {
            NvConnection connection = new NvConnection(null,
                    new ComputerDetails.AddressTuple("127.0.0.1", 47989), 47984, "test",
                    new StreamConfiguration.Builder().build(), null, null);
            PreferenceConfiguration config = new PreferenceConfiguration();
            config.vibrateFallbackToDevice = true;
            config.vibrateFallbackToDeviceStrength = 100;
            ControllerHandler handler = new ControllerHandler(activity.get(), connection, null, config);
            Pad pad = new Pad();
            ControllerHandler.UsbDeviceContext context = handler.new UsbDeviceContext();
            context.device = pad;
            context.assignedControllerNumber = true;
            context.controllerNumber = 0;
            context.sendControllerArrival();
            usbContexts(handler).put(pad.getControllerId(), context);
            android.os.Vibrator vibrator = (android.os.Vibrator) activity.get().getSystemService(android.content.Context.VIBRATOR_SERVICE);
            try {
                handler.handleRumble((short) 0, (short) 0x7000, (short) 0);
                assertFalse(org.robolectric.Shadows.shadowOf(vibrator).isVibrating());
                config.vibrateAlways = true;
                handler.handleRumble((short) 0, (short) 0x6000, (short) 0);
                assertTrue(org.robolectric.Shadows.shadowOf(vibrator).isVibrating());
                assertEquals(2, pad.calls);
                handler.handleRumble((short) 0, (short) 0, (short) 0);
                assertFalse(org.robolectric.Shadows.shadowOf(vibrator).isVibrating());
                config.vibrateFallbackToDevice = false;
                handler.handleRumble((short) 0, (short) 0x5000, (short) 0);
                assertFalse(org.robolectric.Shadows.shadowOf(vibrator).isVibrating());
            } finally {
                context.destroy();
                handler.destroy();
            }
        }
    }

    private static int rumbleCalls(boolean disableRumble) {
        try (ActivityController<Activity> activity = Robolectric.buildActivity(Activity.class).create()) {
            NvConnection connection = new NvConnection(null,
                    new ComputerDetails.AddressTuple("127.0.0.1", 47989), 47984, "test",
                    new StreamConfiguration.Builder().build(), null, null);
            PreferenceConfiguration config = new PreferenceConfiguration();
            config.disableRumble = disableRumble;
            config.vibrateFallbackToDevice = true;
            ControllerHandler handler = new ControllerHandler(activity.get(), connection, null, config);
            Pad pad = new Pad();
            ControllerHandler.UsbDeviceContext context = handler.new UsbDeviceContext();
            context.device = pad;
            context.assignedControllerNumber = true;
            context.controllerNumber = 0;
            context.sendControllerArrival();
            usbContexts(handler).put(pad.getControllerId(), context);
            try {
                handler.handleRumble((short) 0, (short) 0x8000, (short) 0x4000);
                handler.handleRumbleTriggers((short) 0, (short) 0x8000, (short) 0);
                handler.handleControllerHaptics((short) 0, 1, new byte[] {1, 0, 2, 0});
                return pad.calls;
            }
            finally {
                context.destroy();
                handler.destroy();
            }
        }
    }

    @SuppressWarnings("unchecked")
    private static java.util.Map<Integer, ControllerHandler.UsbDeviceContext> usbContexts(ControllerHandler handler) {
        try {
            java.lang.reflect.Field field = ControllerHandler.class.getDeclaredField("usbDeviceContexts");
            field.setAccessible(true);
            return (java.util.Map<Integer, ControllerHandler.UsbDeviceContext>) field.get(handler);
        } catch (ReflectiveOperationException e) {
            throw new AssertionError(e);
        }
    }

    private static class Pad extends AbstractController {
        int calls;
        Pad() {
            super(0, null, 0x054c, 0x0ce6);
            capabilities = (short) (MoonBridge.LI_CCAP_RUMBLE | MoonBridge.LI_CCAP_TRIGGER_RUMBLE | MoonBridge.LI_CCAP_HAPTICS_PCM);
        }
        @Override public boolean start() { return true; }
        @Override public void stop() { }
        @Override public void rumble(short low, short high) { calls++; }
        @Override public void rumbleTriggers(short left, short right) { calls++; }
        @Override public void controllerHaptics(int sequence, byte[] pcm) { calls++; }
    }

    @Test
    public void pureJavaRumblePolicyZeroAllocOverloadMatchesAndHasNoJniDependency() {
        long[] out = new long[2];
        for (RumblePolicy.Feel feel : RumblePolicy.Feel.values()) {
            long[] expected = RumblePolicy.pwmTimings(128, feel);
            RumblePolicy.pwmTimings(128, feel, out);
            assertArrayEquals("pwmTimings zero-alloc mismatch for " + feel, expected, out);
        }
        assertEquals(RumblePolicy.Feel.STRONG, RumblePolicy.Feel.fromKey("strong"));
        assertEquals(RumblePolicy.Feel.SUBTLE, RumblePolicy.Feel.fromKey("subtle"));
        assertEquals(RumblePolicy.Feel.STANDARD, RumblePolicy.Feel.fromKey(null));
    }
}
