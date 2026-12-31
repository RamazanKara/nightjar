package com.limelight.binding.input;

import android.app.Activity;
import android.app.Application;
import com.limelight.binding.input.driver.AbstractController;
import com.limelight.nvstream.NvConnection;
import com.limelight.nvstream.StreamConfiguration;
import com.limelight.nvstream.http.ComputerDetails;
import com.limelight.nvstream.input.ControllerPacket;
import com.limelight.nvstream.jni.MoonBridge;
import com.limelight.preferences.PreferenceConfiguration;

import java.util.concurrent.CountDownLatch;
import java.util.concurrent.TimeUnit;
import java.util.concurrent.atomic.AtomicReference;
import org.junit.Test;
import org.junit.runner.RunWith;
import org.robolectric.Robolectric;
import org.robolectric.RobolectricTestRunner;
import org.robolectric.Shadows;
import org.robolectric.android.controller.ActivityController;
import org.robolectric.annotation.Config;
import org.robolectric.shadows.ShadowLooper;
import static org.junit.Assert.*;

@RunWith(RobolectricTestRunner.class)
@Config(sdk = 29, application = Application.class,
        shadows = com.limelight.PcViewLifecycleTest.NoNativeMoonBridge.class,
        instrumentedPackages = "com.limelight.nvstream.jni")
public class ControllerHapticsRoutingTest {
    @Test
    public void routesOnlyToReadySlotsAndRetiresOldControllerBeforeSlotReuse() {
        try (ActivityController<Activity> activity = Robolectric.buildActivity(Activity.class).create()) {
            NvConnection connection = new NvConnection(null,
                    new ComputerDetails.AddressTuple("127.0.0.1", 47989), 47984, "test",
                    new StreamConfiguration.Builder().build(), null, null);
            ControllerHandler handler = new ControllerHandler(activity.get(), connection, null, new PreferenceConfiguration());
            Pad first = new Pad(true), second = new Pad(true), unsupported = new Pad(false);
            ControllerHandler.UsbDeviceContext a = register(handler, first, (short)0);
            ControllerHandler.UsbDeviceContext b = register(handler, second, (short)1);
            ControllerHandler.UsbDeviceContext c = register(handler, unsupported, (short)2);
            try {
                byte[] pcm = {1, 0, 2, 0};
                handler.handleControllerHaptics((short)1, 4, pcm);
                handler.handleControllerHaptics((short)2, 4, pcm);
                handler.handleControllerHaptics((short)15, 4, pcm);
                assertEquals(0, first.received);
                assertEquals(1, second.received);
                assertEquals(0, unsupported.received);
                a.destroy();
                handler.handleControllerHaptics((short)0, 5, pcm);
                assertEquals(0, first.received);
                ControllerHandler.UsbDeviceContext replacement = register(handler, second, (short)0);
                a.destroy(); // Late cleanup must not remove the replacement slot.
                handler.handleControllerHaptics((short)0, 6, pcm);
                assertEquals(2, second.received);
                handler.stop();
                handler.handleControllerHaptics((short)0, 7, pcm);
                assertEquals(2, second.received);
                replacement.destroy();
            }
            finally {
                a.destroy(); b.destroy(); c.destroy();
                handler.destroy();
            }
        }
    }

    @Test
    public void rumbleRoutingNeverDeadlocksWithSynchronizedHandlerDisconnect() throws Exception {
        try (ActivityController<Activity> activity = Robolectric.buildActivity(Activity.class).create()) {
            NvConnection connection = new NvConnection(null,
                    new ComputerDetails.AddressTuple("127.0.0.1", 47989), 47984, "test",
                    new StreamConfiguration.Builder().build(), null, null);
            ControllerHandler handler = new ControllerHandler(activity.get(), connection, null, new PreferenceConfiguration());
            Pad pad = new Pad(true);
            ControllerHandler.UsbDeviceContext ctx = register(handler, pad, (short) 0);
            handler.usbDeviceContexts.put(pad.getControllerId(), ctx);
            try {
                // Deterministic AB-BA check: hold synchronized(handler) on the main thread (just
                // like onInputDeviceRemoved / deviceRemoved) while a background thread enters
                // handler.rumbleLock and queries handler.usb.usbPadsOf(0) via submitAudioHapticsRumble.
                CountDownLatch workerDone = new CountDownLatch(1);
                AtomicReference<Throwable> workerError = new AtomicReference<>();
                Thread worker = new Thread(() -> {
                    try {
                        for (int i = 0; i < 20; i++) {
                            handler.submitAudioHapticsRumble((short) (1000 + i), (short) (500 + i));
                            handler.submitAuthoredFallbackRumble((short) 0, (short) (2000 + i), (short) (1000 + i));
                        }
                    } catch (Throwable t) {
                        workerError.set(t);
                    } finally {
                        workerDone.countDown();
                    }
                }, "RumbleLockOrderTest");

                synchronized (handler) {
                    worker.start();
                    // If usbPadsOf() tried to acquire synchronized(handler), worker would deadlock
                    // here forever. It must complete cleanly while handler's monitor is held.
                    assertTrue("Rumble router deadlocked waiting on synchronized(handler)",
                            workerDone.await(5, TimeUnit.SECONDS));
                    // Now acquire handler.rumbleLock while still holding synchronized(handler),
                    // matching disconnect paths (releaseControllerNumber -> resetSlot).
                    handler.rumble.resetSlot((short) 0);
                    handler.setHardwareWaveformActive((short) 0, false);
                }
                worker.join(2000);
                assertNull("Unexpected exception in rumble worker", workerError.get());
                assertTrue("USB pad should have received rumble commands", pad.rumbleCount > 0);
            } finally {
                ctx.destroy();
                handler.destroy();
            }
        }
    }

    /** Waveforms played on ordinary motors: each pad stops at its own time, whatever another one gets. */
    @Test
    public void onePadsWaveformNeverKeepsAnotherPadsMotorsRunning() {
        try (ActivityController<Activity> activity = Robolectric.buildActivity(Activity.class).create()) {
            NvConnection connection = new NvConnection(null,
                    new ComputerDetails.AddressTuple("127.0.0.1", 47989), 47984, "test",
                    new StreamConfiguration.Builder().build(), null, null) {
                @Override public boolean canSendControllerInput() { return true; }
            };
            PreferenceConfiguration prefs = new PreferenceConfiguration();
            prefs.waveformRumbleFallback = true;
            ControllerHandler handler = new ControllerHandler(activity.get(), connection, null, prefs);
            Pad first = new Pad(false), second = new Pad(false);
            ControllerHandler.UsbDeviceContext a = register(handler, first, (short) 0);
            ControllerHandler.UsbDeviceContext b = register(handler, second, (short) 1);
            handler.usbDeviceContexts.put(1, a);
            handler.usbDeviceContexts.put(2, b);
            ShadowLooper background = Shadows.shadowOf(handler.backgroundThreadHandler.getLooper());
            byte[] loud = new byte[192], silent = new byte[192];
            for (int i = 1; i < loud.length; i += 2) loud[i] = 0x60;
            try {
                // Silence for the second pad, 5 ms after the first one's effect.
                handler.handleControllerHaptics((short) 0, 1, loud);
                assertTrue(first.motors != 0);
                background.idleFor(5, TimeUnit.MILLISECONDS);
                handler.handleControllerHaptics((short) 1, 1, silent);
                background.idleFor(60, TimeUnit.MILLISECONDS);
                assertEquals(0, first.motors);

                // An effect for the second pad that goes on and on.
                handler.handleControllerHaptics((short) 0, 2, loud);
                assertTrue(first.motors != 0);
                for (int sequence = 2; sequence < 15; sequence++) {
                    handler.handleControllerHaptics((short) 1, sequence, loud);
                    background.idleFor(5, TimeUnit.MILLISECONDS);
                }
                assertEquals(0, first.motors);
                assertTrue("the first pad's end leaves the second one running", second.motors != 0);
                background.idleFor(60, TimeUnit.MILLISECONDS);
                assertEquals(0, second.motors);
            } finally {
                a.destroy();
                b.destroy();
                handler.destroy();
            }
        }
    }

    /** The menu, another app or picture-in-picture: rumble the game's own levels know nothing of stops too. */
    @Test
    public void rumbleMadeFromSoundOrWaveformsStopsWithThePause() {
        try (ActivityController<Activity> activity = Robolectric.buildActivity(Activity.class).create()) {
            NvConnection connection = new NvConnection(null,
                    new ComputerDetails.AddressTuple("127.0.0.1", 47989), 47984, "test",
                    new StreamConfiguration.Builder().build(), null, null);
            ControllerHandler handler = new ControllerHandler(activity.get(), connection, null, new PreferenceConfiguration());
            Pad pad = new Pad(false);
            ControllerHandler.UsbDeviceContext ctx = register(handler, pad, (short) 0);
            handler.usbDeviceContexts.put(pad.getControllerId(), ctx);
            ShadowLooper background = Shadows.shadowOf(handler.backgroundThreadHandler.getLooper());
            Runnable sound = () -> handler.submitAudioHapticsRumble((short) 0x4000, (short) 0x2000);
            Runnable waveform = () -> handler.submitAuthoredFallbackRumble((short) 0, (short) 0x4000, (short) 0x2000);
            try {
                for (Runnable source : new Runnable[] {sound, waveform}) {
                    source.run();
                    assertTrue(pad.motors != 0);
                    handler.setInputEnabled(false);
                    background.idle();
                    assertEquals(0, pad.motors);
                    source.run();
                    assertEquals("nothing starts it again meanwhile", 0, pad.motors);
                    handler.setInputEnabled(true);
                    background.idle();
                    source.run();
                    assertTrue("back in the game it goes on", pad.motors != 0);
                }
            } finally {
                ctx.destroy();
                handler.destroy();
            }
        }
    }

    @Test
    public void rapidUsbStartDoubleTapClearsUsbStartTappingWhileHoldIsArmed() {
        try (ActivityController<Activity> activity = Robolectric.buildActivity(Activity.class).create()) {
            NvConnection connection = new NvConnection(null,
                    new ComputerDetails.AddressTuple("127.0.0.1", 47989), 47984, "test",
                    new StreamConfiguration.Builder().build(), null, null);
            ControllerHandler handler = new ControllerHandler(activity.get(), connection, null, new PreferenceConfiguration());
            Pad pad = new Pad(true);
            ControllerHandler.UsbDeviceContext ctx = register(handler, pad, (short) 0);
            handler.usbDeviceContexts.put(pad.getControllerId(), ctx);
            final int[] sentButtons = new int[1];
            handler.setRadialWheelHost(new ControllerHandler.RadialWheelHost() {
                @Override public StartRadialWheelState.StartDownAction onStartDown(Object key, boolean repeat) {
                    return StartRadialWheelState.StartDownAction.HOLD_START;
                }
                @Override public StartRadialWheelState.StartUpAction onStartUp(Object key) {
                    return StartRadialWheelState.StartUpAction.TAP;
                }
                @Override public boolean onChord(Object key) { return false; }
                @Override public boolean isOverlayVisible() { return false; }
                @Override public boolean isWheelOpen() { return false; }
                @Override public void onStickInput(float x, float y) { }
                @Override public void onHatInput(float x, float y) { }
                @Override public boolean onButtonWhileOverlayVisible(int keyCode, boolean pressed) { return false; }
                @Override public void dismiss(boolean keepSwallowingIfHeld) { }
                @Override public void onOwnerGone(Object key) { }
            });
            try {
                // Tap 1: press then release Start -> enters usbStartTapping window.
                handler.reportControllerState(pad.getControllerId(), ControllerPacket.PLAY_FLAG, 0, 0, 0, 0, 0, 0);
                handler.reportControllerState(pad.getControllerId(), 0, 0, 0, 0, 0, 0, 0);
                assertTrue("First quick Start release should arm usbStartTapping", ctx.usbStartTapping);

                // Tap 2 within the 25 ms window: Start-down arms HOLD_START and must clear
                // usbStartTapping so PLAY_FLAG is not leaked into the report.
                handler.reportControllerState(pad.getControllerId(), ControllerPacket.PLAY_FLAG, 0, 0, 0, 0, 0, 0);
                sentButtons[0] = ctx.inputMap;
                assertFalse("Fresh Start-down must clear usbStartTapping", ctx.usbStartTapping);
                assertNull("Fresh Start-down must cancel pending usbStartTapEnd", ctx.usbStartTapEnd);
                assertEquals("PLAY_FLAG must not leak while radial hold is armed",
                        0, sentButtons[0] & ControllerPacket.PLAY_FLAG);
            } finally {
                ctx.destroy();
                handler.destroy();
            }
        }
    }

    private static ControllerHandler.RadialWheelHost wheelHost(StartRadialWheelState wheelState, int[] startDownCalls,
                                                               Runnable beforeDismiss) {
        return new ControllerHandler.RadialWheelHost() {
            @Override public boolean continuingDismissedStart(Object key, boolean repeat) {
                return wheelState.continuingDismissedStart(key, repeat);
            }
            @Override public StartRadialWheelState.StartDownAction onStartDown(Object key, boolean repeat) {
                startDownCalls[0]++;
                return wheelState.onStartDown(true, key, repeat);
            }
            @Override public StartRadialWheelState.StartUpAction onStartUp(Object key) {
                return wheelState.onStartUp(key);
            }
            @Override public boolean onChord(Object key) {
                return wheelState.onChord(key);
            }
            @Override public boolean isOverlayVisible() { return wheelState.isOverlayVisible(); }
            @Override public boolean isWheelOpen() { return wheelState.isWheelOpen(); }
            @Override public void onStickInput(float x, float y) { }
            @Override public void onHatInput(float x, float y) { }
            @Override public boolean onButtonWhileOverlayVisible(int keyCode, boolean pressed) { return false; }
            @Override public void dismiss(boolean keepSwallowingIfHeld) {
                if (beforeDismiss != null) beforeDismiss.run();
                wheelState.dismiss(keepSwallowingIfHeld);
            }
            @Override public void onOwnerGone(Object key) { }
        };
    }

    @Test public void usbStartReleasedWhileDisabledCanBeTappedAgain() throws Exception { recaptureUsbStart(true, false); }
    @Test public void usbStartStillHeldAcrossRecaptureStaysSwallowed() throws Exception { recaptureUsbStart(false, false); }
    @Test public void usbReleaseBeforeDismissDoesNotSwallowTheNextTap() throws Exception { recaptureUsbStart(true, true); }

    private void recaptureUsbStart(boolean releaseWhileDisabled, boolean race) throws Exception {
        try (ActivityController<Activity> activity = Robolectric.buildActivity(Activity.class).create()) {
            NvConnection connection = new NvConnection(null,
                    new ComputerDetails.AddressTuple("127.0.0.1", 47989), 47984, "test",
                    new StreamConfiguration.Builder().build(), null, null);
            ControllerHandler handler = new ControllerHandler(activity.get(), connection, null, new PreferenceConfiguration());
            Pad pad = new Pad(true);
            ControllerHandler.UsbDeviceContext ctx = register(handler, pad, (short) 0);
            int id = pad.getControllerId();
            handler.usbDeviceContexts.put(id, ctx);
            StartRadialWheelState state = new StartRadialWheelState();
            CountDownLatch dismissing = new CountDownLatch(1), resume = new CountDownLatch(1);
            handler.setRadialWheelHost(wheelHost(state, new int[1], !race ? null : () -> {
                dismissing.countDown();
                try {
                    assertTrue(resume.await(5, TimeUnit.SECONDS));
                } catch (InterruptedException interrupted) {
                    throw new AssertionError(interrupted);
                }
            }));
            try {
                handler.reportControllerState(id, ControllerPacket.PLAY_FLAG, 0, 0, 0, 0, 0, 0);
                assertEquals(StartRadialWheelState.Phase.HOLD_PENDING, state.phase());
                if (race) {
                    AtomicReference<Throwable> error = new AtomicReference<>();
                    Thread disable = new Thread(() -> handler.setInputEnabled(false));
                    disable.setUncaughtExceptionHandler((thread, thrown) -> error.set(thrown));
                    disable.start();
                    try {
                        assertTrue(dismissing.await(5, TimeUnit.SECONDS));
                        assertFalse(handler.inputEnabled);
                        handler.reportControllerState(id, 0, 0, 0, 0, 0, 0, 0);
                    } finally {
                        resume.countDown();
                        disable.join(5000);
                    }
                    assertFalse(disable.isAlive());
                    assertNull(error.get());
                } else {
                    handler.setInputEnabled(false);
                    if (releaseWhileDisabled) handler.reportControllerState(id, 0, 0, 0, 0, 0, 0, 0);
                }
                handler.setInputEnabled(true);
                handler.reportControllerState(id, ControllerPacket.PLAY_FLAG, 0, 0, 0, 0, 0, 0);
                assertEquals(0, ctx.inputMap & ControllerPacket.PLAY_FLAG);
                handler.reportControllerState(id, 0, 0, 0, 0, 0, 0, 0);
                assertEquals(releaseWhileDisabled, ctx.usbStartTapping);
                assertEquals(StartRadialWheelState.Phase.IDLE, state.phase());
            } finally {
                handler.destroy();
            }
        }
    }

    @Test
    public void startAfterHeldSelectPassesThroughImmediatelyAndHatCancelsStartHoldPending() {
        try (ActivityController<Activity> activity = Robolectric.buildActivity(Activity.class).create()) {
            NvConnection connection = new NvConnection(null,
                    new ComputerDetails.AddressTuple("127.0.0.1", 47989), 47984, "test",
                    new StreamConfiguration.Builder().build(), null, null);
            ControllerHandler handler = new ControllerHandler(activity.get(), connection, null, new PreferenceConfiguration());
            StartRadialWheelState wheelState = new StartRadialWheelState();
            int[] startDownCalls = {0};
            handler.setRadialWheelHost(wheelHost(wheelState, startDownCalls, null));
            try {
                // Controller has its own Guide button so Select+Start forwards directly without Guide emulation.
                handler.defaultContext.hasMode = true;

                // 1. Holding Select then pressing Start must pass Start straight through (no HoldPending).
                android.view.KeyEvent selectDown = new android.view.KeyEvent(
                        10, 10, android.view.KeyEvent.ACTION_DOWN, android.view.KeyEvent.KEYCODE_BUTTON_SELECT,
                        0, 0, 0, 0, 0, android.view.InputDevice.SOURCE_GAMEPAD);
                android.view.KeyEvent startDown = new android.view.KeyEvent(
                        10, 10, android.view.KeyEvent.ACTION_DOWN, android.view.KeyEvent.KEYCODE_BUTTON_START,
                        0, 0, 0, 0, 0, android.view.InputDevice.SOURCE_GAMEPAD);
                assertTrue(handler.handleButtonDown(selectDown));
                assertTrue((handler.defaultContext.inputMap & ControllerPacket.BACK_FLAG) != 0);
                assertTrue(handler.handleButtonDown(startDown));
                assertEquals("Start after held Select must bypass radial hold timer", 0, startDownCalls[0]);
                assertEquals(StartRadialWheelState.Phase.IDLE, wheelState.phase());
                assertTrue("Start must be immediately active in inputMap",
                        (handler.defaultContext.inputMap & ControllerPacket.PLAY_FLAG) != 0);

                handler.handleButtonUp(new android.view.KeyEvent(
                        10, 200, android.view.KeyEvent.ACTION_UP, android.view.KeyEvent.KEYCODE_BUTTON_START,
                        0, 0, 0, 0, 0, android.view.InputDevice.SOURCE_GAMEPAD));
                handler.handleButtonUp(new android.view.KeyEvent(
                        10, 200, android.view.KeyEvent.ACTION_UP, android.view.KeyEvent.KEYCODE_BUTTON_SELECT,
                        0, 0, 0, 0, 0, android.view.InputDevice.SOURCE_GAMEPAD));
                assertEquals(0, ControllerHandler.heldButtons(handler.defaultContext));

                // 2. Pressing Start alone enters HOLD_PENDING; pressing hat D-pad must cancel HOLD_PENDING and replay Start.
                android.view.KeyEvent startAlone = new android.view.KeyEvent(
                        300, 300, android.view.KeyEvent.ACTION_DOWN, android.view.KeyEvent.KEYCODE_BUTTON_START,
                        0, 0, 0, 0, 0, android.view.InputDevice.SOURCE_GAMEPAD);
                assertTrue(handler.handleButtonDown(startAlone));
                assertEquals(StartRadialWheelState.Phase.HOLD_PENDING, wheelState.phase());
                assertEquals(0, handler.defaultContext.inputMap & ControllerPacket.PLAY_FLAG);

                handler.defaultContext.hatXAxis = android.view.MotionEvent.AXIS_HAT_X;
                handler.defaultContext.hatYAxis = android.view.MotionEvent.AXIS_HAT_Y;
                android.view.MotionEvent.PointerProperties[] props = {new android.view.MotionEvent.PointerProperties()};
                props[0].id = 0;
                android.view.MotionEvent.PointerCoords[] coords = {new android.view.MotionEvent.PointerCoords()};
                coords[0].setAxisValue(android.view.MotionEvent.AXIS_HAT_X, 1f);
                coords[0].setAxisValue(android.view.MotionEvent.AXIS_HAT_Y, 0f);
                android.view.MotionEvent hatEvent = android.view.MotionEvent.obtain(
                        10, 10, android.view.MotionEvent.ACTION_MOVE, 1, props, coords,
                        0, 0, 1f, 1f, 0, 0, android.view.InputDevice.SOURCE_JOYSTICK, 0);
                try {
                    assertTrue(handler.handleMotionEvent(hatEvent));
                } finally {
                    hatEvent.recycle();
                }
                assertEquals("Hat press must cancel Start HOLD_PENDING",
                        StartRadialWheelState.Phase.IDLE, wheelState.phase());
                assertTrue("Held Start must be replayed on hat chord",
                        (handler.defaultContext.inputMap & ControllerPacket.PLAY_FLAG) != 0);
                assertTrue("Hat direction must also be applied",
                        (handler.defaultContext.inputMap & ControllerPacket.RIGHT_FLAG) != 0);
            } finally {
                handler.destroy();
            }
        }
    }

    @Test
    public void radialWheelGuideButtonSuppressesGuideMenuHoldAndFreesStart() {
        try (ActivityController<Activity> controller = Robolectric.buildActivity(Activity.class).create()) {
            PreferenceConfiguration config = new PreferenceConfiguration();
            config.gamepadRadialWheel = true;
            config.gamepadRadialWheelButton = "guide";
            config.guideMenuHoldMs = 1000;
            NvConnection connection = new NvConnection(null,
                    new ComputerDetails.AddressTuple("127.0.0.1", 47989), 47984, "test",
                    new StreamConfiguration.Builder().build(), null, null);
            ControllerHandler handler = new ControllerHandler(controller.get(), connection, null, config);
            StartRadialWheelState wheelState = new StartRadialWheelState();
            int[] downCalls = {0};
            handler.setRadialWheelHost(wheelHost(wheelState, downCalls, null));
            try {
                // Controller has its own Select and Guide buttons so Start forwards directly without emulation.
                handler.defaultContext.hasSelect = true;
                handler.defaultContext.hasMode = true;

                // Start passes straight through to the game without touching the radial wheel.
                android.view.KeyEvent startDown = new android.view.KeyEvent(
                        10, 10, android.view.KeyEvent.ACTION_DOWN, android.view.KeyEvent.KEYCODE_BUTTON_START,
                        0, 0, 0, 0, 0, android.view.InputDevice.SOURCE_GAMEPAD);
                assertTrue(handler.handleButtonDown(startDown));
                assertEquals(0, downCalls[0]);
                assertEquals(StartRadialWheelState.Phase.IDLE, wheelState.phase());
                assertTrue((handler.defaultContext.inputMap & ControllerPacket.PLAY_FLAG) != 0);
                handler.handleButtonUp(new android.view.KeyEvent(
                        10, 200, android.view.KeyEvent.ACTION_UP, android.view.KeyEvent.KEYCODE_BUTTON_START,
                        0, 0, 0, 0, 0, android.view.InputDevice.SOURCE_GAMEPAD));

                // Guide enters radial wheel HOLD_PENDING and suppresses guideHold Control Center hold.
                android.view.KeyEvent guideDown = new android.view.KeyEvent(
                        300, 300, android.view.KeyEvent.ACTION_DOWN, android.view.KeyEvent.KEYCODE_BUTTON_MODE,
                        0, 0, 0, 0, 0, android.view.InputDevice.SOURCE_GAMEPAD);
                assertTrue(handler.handleButtonDown(guideDown));
                assertEquals(1, downCalls[0]);
                assertEquals(StartRadialWheelState.Phase.HOLD_PENDING, wheelState.phase());
                assertFalse("guideHold must be suppressed when radial wheel owns Guide",
                        handler.defaultContext.guideHold.active());
                assertEquals(0, handler.defaultContext.inputMap & ControllerPacket.SPECIAL_BUTTON_FLAG);

                // Short release replays Guide tap straight through to SPECIAL_BUTTON_FLAG.
                android.view.KeyEvent guideUp = new android.view.KeyEvent(
                        300, 360, android.view.KeyEvent.ACTION_UP, android.view.KeyEvent.KEYCODE_BUTTON_MODE,
                        0, 0, 0, 0, 0, android.view.InputDevice.SOURCE_GAMEPAD);
                assertTrue(handler.handleButtonUp(guideUp));
                assertEquals(StartRadialWheelState.Phase.IDLE, wheelState.phase());
                assertTrue("Short Guide tap must reach host SPECIAL_BUTTON_FLAG",
                        (handler.defaultContext.inputMap & ControllerPacket.SPECIAL_BUTTON_FLAG) != 0);
                assertFalse(handler.defaultContext.guideHold.active());

                // Guide chord replays Guide down ahead of the second button.
                handler.defaultContext.inputMap = 0;
                handler.defaultContext.pressedButtons.clear();
                android.view.KeyEvent guideChordStart = new android.view.KeyEvent(
                        500, 500, android.view.KeyEvent.ACTION_DOWN, android.view.KeyEvent.KEYCODE_BUTTON_MODE,
                        0, 0, 0, 0, 0, android.view.InputDevice.SOURCE_GAMEPAD);
                assertTrue(handler.handleButtonDown(guideChordStart));
                assertEquals(StartRadialWheelState.Phase.HOLD_PENDING, wheelState.phase());
                android.view.KeyEvent aDown = new android.view.KeyEvent(
                        520, 520, android.view.KeyEvent.ACTION_DOWN, android.view.KeyEvent.KEYCODE_BUTTON_A,
                        0, 0, 0, 0, 0, android.view.InputDevice.SOURCE_GAMEPAD);
                assertTrue(handler.handleButtonDown(aDown));
                assertEquals(StartRadialWheelState.Phase.IDLE, wheelState.phase());
                assertTrue((handler.defaultContext.inputMap & ControllerPacket.SPECIAL_BUTTON_FLAG) != 0);
                assertTrue((handler.defaultContext.inputMap & ControllerPacket.A_FLAG) != 0);
            } finally {
                handler.destroy();
            }
        }
    }

    private static ControllerHandler.UsbDeviceContext register(ControllerHandler handler, Pad pad, short slot) {
        ControllerHandler.UsbDeviceContext context = handler.new UsbDeviceContext();
        context.device = pad;
        context.assignedControllerNumber = true;
        context.controllerNumber = slot;
        context.sendControllerArrival();
        return context;
    }

    private static class Pad extends AbstractController {
        int received;
        int rumbleCount;
        volatile int motors;
        Pad(boolean ready) {
            super(0, null, 0x054c, 0x0ce6);
            capabilities = ready ? MoonBridge.LI_CCAP_HAPTICS_PCM : MoonBridge.LI_CCAP_RUMBLE;
        }
        @Override public void controllerHaptics(int sequence, byte[] pcm) { received++; }
        @Override public boolean start() { return true; }
        @Override public void stop() { }
        @Override public void rumble(short low, short high) { rumbleCount++; motors = low | high; }
        @Override public void rumbleTriggers(short left, short right) { }
    }
}
