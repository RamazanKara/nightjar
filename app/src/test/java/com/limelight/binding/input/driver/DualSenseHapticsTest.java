package com.limelight.binding.input.driver;

import android.app.Activity;
import android.app.Application;
import android.hardware.usb.UsbDevice;
import android.hardware.usb.UsbDeviceConnection;
import android.hardware.usb.UsbInterface;
import android.hardware.usb.UsbManager;

import com.limelight.binding.input.ControllerHandler;
import com.limelight.nvstream.NvConnection;
import com.limelight.nvstream.NvConnectionControllerMicrophoneTest;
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
import org.robolectric.annotation.Implementation;
import org.robolectric.annotation.Implements;
import org.robolectric.shadow.api.Shadow;
import org.robolectric.shadows.ShadowSystemClock;
import org.robolectric.util.ReflectionHelpers;

import java.util.Arrays;
import java.util.concurrent.CountDownLatch;
import java.util.concurrent.ExecutorService;
import java.util.concurrent.Executors;
import java.util.concurrent.TimeUnit;
import java.util.concurrent.atomic.AtomicBoolean;
import java.util.concurrent.atomic.AtomicInteger;
import java.util.concurrent.atomic.AtomicReference;

import static org.junit.Assert.*;
import static org.robolectric.util.ReflectionHelpers.ClassParameter.from;

@RunWith(RobolectricTestRunner.class)
@Config(sdk = 29, application = Application.class, shadows = DualSenseHapticsTest.FailingWaveformBridge.class,
        instrumentedPackages = "com.limelight.nvstream.jni")
public class DualSenseHapticsTest {
    @Implements(value = MoonBridge.class, isInAndroidSdk = false)
    public static class FailingWaveformBridge {
        static volatile CountDownLatch writeFails;
        static volatile CountDownLatch writing;
        static volatile byte[] status;

        @Implementation protected static void __staticInitializer__() { }

        @Implementation public static boolean writeUsbHaptics(long handle, byte[] samples) {
            if (writing != null) writing.countDown();
            awaitUninterruptibly(writeFails);
            return false;
        }

        static volatile boolean controllerAudioHost = true;

        @Implementation public static boolean hostSupportsControlMessage(int kind) {
            return controllerAudioHost && kind == DualSenseAudioPacket.CONTROL;
        }
        @Implementation public static int getMicrophoneState() { return MoonBridge.MIC_STATE_READY; }
        @Implementation public static boolean sendControllerAudio(int kind, byte[] payload) {
            assertEquals(DualSenseAudioPacket.CONTROL, kind);
            status = payload.clone();
            return true;
        }

        @Implementation public static void closeUsbHaptics(long handle) {
            assertTrue("native buffers freed before the USB owner closed", RevokedAudio.closed);
            assertEquals(123L, handle);
            RevokedAudio.nativeCloses++;
        }
    }

    @Implements(UsbDeviceConnection.class)
    public static class RevokedAudio {
        static boolean closed;
        static int nativeCloses;

        @Implementation protected boolean setInterface(UsbInterface idle) { throw new SecurityException(); }
        @Implementation protected void close() { closed = true; }
    }

    /** An output whose worker already waits in its first write, so that the sound a test queues stays queued. */
    private static DualSenseHaptics stuckOutput(boolean speedUnknown) throws InterruptedException {
        FailingWaveformBridge.writeFails = new CountDownLatch(1);
        CountDownLatch writing = FailingWaveformBridge.writing = new CountDownLatch(1);
        DualSenseHaptics output = new DualSenseHaptics(usbAudio(speedUnknown), active -> { });
        boolean stuck = writing.await(5, TimeUnit.SECONDS);
        FailingWaveformBridge.writing = null;
        assertTrue(stuck);
        return output;
    }

    private static DualSenseUsbAudio usbAudio(boolean speedUnknown) {
        UsbDeviceConnection connection = ReflectionHelpers.callConstructor(UsbDeviceConnection.class,
                from(UsbDevice.class, null));
        DualSenseUsbAudio audio = ReflectionHelpers.callConstructor(DualSenseUsbAudio.class,
                from(UsbManager.class, null), from(UsbDevice.class, null), from(UsbDeviceConnection.class, connection));
        ReflectionHelpers.setField(audio, "speedUnknown", speedUnknown);
        return audio;
    }

    @Test
    @Config(shadows = RevokedAudio.class)
    public void permissionLostDuringProbeStillClosesTheUsbOwnerBeforeNativeBuffers() {
        RevokedAudio.closed = false;
        RevokedAudio.nativeCloses = 0;
        DualSenseUsbAudio audio = ReflectionHelpers.callConstructor(DualSenseUsbAudio.class,
                from(UsbManager.class, null), from(UsbDevice.class, null),
                from(UsbDeviceConnection.class, Shadow.newInstanceOf(UsbDeviceConnection.class)));
        ReflectionHelpers.setField(audio, "handle", 123L);
        ReflectionHelpers.setField(audio, "streamClaimed", true);
        ReflectionHelpers.setField(audio, "controlClaimed", true);
        audio.close();
        audio.close();
        assertEquals(1, RevokedAudio.nativeCloses);
    }

    @Test
    public void appSwitchEmptiesAllThreeUsbAudioQueuesWithoutClosingTheRoute() throws Exception {
        FailingWaveformBridge.writeFails = new CountDownLatch(1);
        FailingWaveformBridge.writing = new CountDownLatch(1);
        DualSenseHaptics haptics = new DualSenseHaptics(usbAudio(false), active -> {});
        try {
            assertTrue(FailingWaveformBridge.writing.await(2, TimeUnit.SECONDS));
            haptics.offer(0, new byte[] {1, 0, 1, 0});
            haptics.speaker(0, new byte[] {1, 0, 1, 0});
            haptics.headphones(new short[] {1, 1}, 2, 1);
            for (String name : new String[] {"queue", "speaker", "headphones"}) {
                DualSenseHapticsQueue queue = ReflectionHelpers.getField(haptics, name);
                assertEquals(name, 1, queue.queuedFrames());
            }
            haptics.discardPlayback();
            assertTrue(haptics.isReady());
            for (String name : new String[] {"queue", "speaker", "headphones"}) {
                DualSenseHapticsQueue queue = ReflectionHelpers.getField(haptics, name);
                assertEquals(name, 0, queue.queuedFrames());
            }
        } finally {
            FailingWaveformBridge.writeFails.countDown();
            haptics.close();
            FailingWaveformBridge.writing = null;
        }
    }

    @Test
    public void aFailedWriterLeavesTheSameSlotAvailableForOptInFallbackAndOrdinaryRumble() throws Exception {
        FailingWaveformBridge.writeFails = new CountDownLatch(1);
        FailingWaveformBridge.writing = new CountDownLatch(1);
        CountDownLatch failed = new CountDownLatch(1);
        AtomicInteger motors = new AtomicInteger();
        DualSenseController pad = new DualSenseController(UsbPads.dualSense("test"), null, 42, null, null) {
            @Override public void rumble(short low, short high) { motors.set(low | high); }
            @Override public void stop() { } // No HID connection. The test owns playback.
        };
        DualSenseHaptics playback = new DualSenseHaptics(usbAudio(true), active -> {
            ReflectionHelpers.callInstanceMethod(pad, "setWaveformMode", from(boolean.class, active));
            failed.countDown();
        });
        pad.capabilities |= MoonBridge.LI_CCAP_HAPTICS_PCM;
        ReflectionHelpers.setField(pad, "haptics", playback);
        ReflectionHelpers.setField(pad, "waveformOpenFinished", true);
        try (ActivityController<Activity> activity = Robolectric.buildActivity(Activity.class).create()) {
            PreferenceConfiguration prefs = new PreferenceConfiguration();
            prefs.waveformRumbleFallback = true;
            ControllerHandler handler = new ControllerHandler(activity.get(), new StreamingMicrophone(), null, prefs);
            try {
                assertTrue(FailingWaveformBridge.writing.await(5, TimeUnit.SECONDS));
                handler.deviceAdded(pad);
                handler.reportControllerState(42, 0, 0, 0, 0, 0, 0, 0);
                // The worker is blocked in its write while the pad owns the motors.
                ReflectionHelpers.callInstanceMethod(pad, "setWaveformMode", from(boolean.class, true));
                byte[] pcm = new byte[192];
                for (int i = 1; i < pcm.length; i += 2) pcm[i] = 0x60;
                handler.handleControllerHaptics((short) 0, 1, pcm);
                DualSenseHapticsQueue queue = ReflectionHelpers.getField(playback, "queue");
                assertEquals(48, queue.queuedFrames());
                assertEquals(0, motors.get());
                FailingWaveformBridge.writeFails.countDown();
                assertTrue(failed.await(5, TimeUnit.SECONDS));
                assertTrue(pad.isWaveformFailed());
                prefs.waveformRumbleFallback = false;
                handler.handleControllerHaptics((short) 0, 2, pcm);
                assertEquals(0, motors.get());
                prefs.waveformRumbleFallback = true;
                handler.handleControllerHaptics((short) 0, 3, pcm);
                assertNotEquals(0, motors.get());
                handler.handleRumble((short) 0, (short) 12000, (short) 0);
                int host = motors.get();
                assertNotEquals(0, host);
                handler.handleControllerHaptics((short) 0, 4, pcm);
                assertEquals("ordinary rumble has priority", host, motors.get());
            } finally {
                FailingWaveformBridge.writeFails.countDown();
                handler.destroy();
            }
        } finally {
            FailingWaveformBridge.writeFails.countDown();
            playback.close();
            FailingWaveformBridge.writing = null;
        }
    }

    @Test
    public void microphoneIsLeftAloneWhereTheKernelCannotReportTheUsbSpeed() throws Exception {
        FailingWaveformBridge.writeFails = new CountDownLatch(1);
        DualSenseUsbAudio audio = usbAudio(true);
        DualSenseHaptics haptics = new DualSenseHaptics(audio, active -> { });
        CountDownLatch rounds = new CountDownLatch(3);
        AtomicBoolean started = new AtomicBoolean();
        haptics.microphone(new DualSenseHaptics.Microphone() {
            @Override public boolean enabled() { return true; }
            @Override public boolean start() { started.set(true); return false; }
            @Override public void finish() { }
            @Override public void samples(byte[] pcm, int length) { }
            @Override public void ready(boolean ready) { rounds.countDown(); }
            @Override public void closed() { }
        });
        try {
            assertTrue(rounds.await(5, TimeUnit.SECONDS));
            assertFalse(haptics.hasMicrophone());
            assertFalse("capture was tried", started.get());
            assertNull(audio.openMicrophone());
        } finally {
            FailingWaveformBridge.writeFails.countDown();
            haptics.close();
        }
    }

    @Test
    public void theMuteLightFollowsTheSharedMuteAlsoWithoutAControllerMicrophone() throws Exception {
        for (boolean speedUnknown : new boolean[] {false, true}) {
            FailingWaveformBridge.writeFails = new CountDownLatch(1);
            DualSenseHaptics haptics = new DualSenseHaptics(usbAudio(speedUnknown), active -> { });
            try {
                StreamingMicrophone connection = new StreamingMicrophone();
                DualSenseController controller = new DualSenseController(
                        Shadow.newInstanceOf(UsbDevice.class), null, 42, null, null);
                ReflectionHelpers.setField(controller, "haptics", haptics);
                ReflectionHelpers.setField(controller, "audioConnection", connection);
                ReflectionHelpers.setField(controller, "microphoneOwner", new Object());
                // A stale host response must not re-enable an unavailable controller mic.
                controller.controllerAudio(DualSenseAudioPacket.CONTROL, new byte[] {1, 3, 0, 0, 3, 0, 0, 0});
                assertEquals(!speedUnknown, ReflectionHelpers.getField(controller, "microphoneAccepted"));
                for (boolean muted : new boolean[] {false, true, false}) {
                    connection.muted = muted;
                    ReflectionHelpers.setField(controller, "lastAudioFlags", -1);
                    ReflectionHelpers.callInstanceMethod(controller, "updateAudioState");
                    int flags = ReflectionHelpers.getField(controller, "lastAudioFlags");
                    assertEquals(1, flags & 1);
                    assertEquals("offered to the host", !speedUnknown, (flags & 2) != 0);
                    assertEquals(muted, (flags & 8) != 0);
                    assertEquals("mute light", muted, ReflectionHelpers.getField(controller, "audioMuted"));
                }
            } finally {
                FailingWaveformBridge.writeFails.countDown();
                haptics.close();
            }
        }
    }

    @Test
    @Config(shadows = UsbPads.Connection.class)
    public void explicitUnmuteAfterWriterFailureClearsTheHidLightAndResumesOnlyThePhoneFake() throws Exception {
        UsbPads.Connection.reset();
        FailingWaveformBridge.status = null;
        AtomicBoolean requestedUsbCapture = new AtomicBoolean();
        CountDownLatch released = new CountDownLatch(1);
        NvConnection connection = new NvConnectionControllerMicrophoneTest.Connection(73) {
            @Override public boolean beginControllerMicrophone() {
                requestedUsbCapture.set(true);
                return false;
            }
            @Override public void releaseControllerMicrophone(Object owner) {
                super.releaseControllerMicrophone(owner);
                released.countDown();
            }
        };
        UsbDevice device = UsbPads.dualSense("test");
        UsbPads.Recorder listener = new UsbPads.Recorder();
        DualSenseController pad = new DualSenseController(device, Shadow.newInstanceOf(UsbDeviceConnection.class),
                42, listener, null);
        ReflectionHelpers.setField(pad, "output", new DualSenseReport.Output(true));
        ReflectionHelpers.setField(pad, "outEndpoint", device.getInterface(0).getEndpoint(1));
        DualSenseHaptics playback = stuckOutput(true);
        ReflectionHelpers.setField(pad, "haptics", playback);
        pad.startOutput();
        try {
            connection.setMicrophoneMuted(false);
            assertTrue(connection.isMicrophoneCapturing());
            pad.bindAudio(connection, 5);
            assertArrayEquals(new byte[] {1, 1, 5, 0, 1, 0, 0, 0}, FailingWaveformBridge.status);
            assertHidAudio(0, 80, 61, 64, 0x30, 0, 0);
            byte[] ack = {1, 3, 5, 0, 3, 0, 0, 0};
            pad.controllerAudio(DualSenseAudioPacket.CONTROL, ack);
            pad.controllerAudio(DualSenseAudioPacket.SPEAKER,
                    DualSenseAudioPacket.pcm(5, 1, new byte[] {1, 0, 1, 0}, 4));
            DualSenseHapticsQueue speaker = ReflectionHelpers.getField(playback, "speaker");
            assertEquals(1, speaker.queuedFrames());
            assertFalse(pad.headphoneAudio(new short[] {1, 1}, 2, 1));
            pad.controllerAudio(DualSenseAudioPacket.CONTROL,
                    new byte[] {1, 2, 5, 0, (byte) 0xf0, 3, 70, 51, 42, 0x37, 1, 0x12});
            assertHidAudio(1, 70, 51, 42, 0x37, 1, 0x12);
            pollStatus(pad, true, 13);
            assertTrue(pad.isHeadphoneAudioActive());
            assertTrue(pad.headphoneAudio(new short[] {1, 1}, 2, 1));
            assertHidAudio(2, 70, 51, 42, 7, 1, 0x12);

            // Hold one HID write so a host command is still queued when playback dies.
            UsbPads.holdOutputs();
            pad.setLed((byte) 1, (byte) 2, (byte) 3);
            UsbPads.awaitOutputHeld();
            byte[] stale = {1, 2, 5, 0, (byte) 0xf0, 3, 99, 98, 97, 0x33, 1, 0x18};
            pad.controllerAudio(DualSenseAudioPacket.CONTROL, stale);
            FailingWaveformBridge.writeFails.countDown();
            assertTrue(released.await(5, TimeUnit.SECONDS));
            assertTrue(connection.isMicrophoneMutedForReconnect());
            assertTrue(connection.isMicrophoneMuted());
            assertFalse(connection.isMicrophoneCapturing());
            assertFalse(pad.isHeadphoneAudioActive());
            assertFalse(pad.headphoneAudio(new short[] {1, 1}, 2, 1));
            pollStatus(pad, true, 12);

            connection.setMicrophoneMuted(false);
            assertTrue(connection.isMicrophoneCapturing());
            assertFalse(connection.isMicrophoneMutedForReconnect());
            pad.controllerAudio(DualSenseAudioPacket.CONTROL, ack);
            pad.controllerAudio(DualSenseAudioPacket.CONTROL, stale);
            pollStatus(pad, true, 4);
            pad.setPlayerNumber(2);
            UsbPads.releaseOutputs();
            // The player light follows all queued controls. Neither report may replay a stale mute.
            assertHidAudio(4, 70, 51, 42, 7, 0, 2);
            assertHidAudio(5, 70, 51, 42, 7, 0, 2);
            assertEquals(0x35, UsbPads.Connection.outputs.get(5)[44]);
            pollStatus(pad, false, 0);
            assertHidAudio(6, 70, 51, 42, 0x37, 0, 2);
            assertFalse(requestedUsbCapture.get());
        } finally {
            UsbPads.releaseOutputs();
            FailingWaveformBridge.writeFails.countDown();
            pad.stop();
            UsbPads.await(() -> listener.has("removed"));
        }
    }

    private static void pollStatus(DualSenseController pad, boolean headphones, int flags) {
        ShadowSystemClock.advanceBy(50, TimeUnit.MILLISECONDS);
        ReflectionHelpers.setField(pad, "headphonesConnected", headphones);
        ReflectionHelpers.callInstanceMethod(pad, "refreshHeadphoneAudioActive");
        ReflectionHelpers.callInstanceMethod(pad, "updateAudioState");
        assertArrayEquals(new byte[] {1, 1, 5, 0, (byte) flags, 0, 0, 0}, FailingWaveformBridge.status);
    }

    private static void assertHidAudio(int index, int hp, int speaker, int mic, int route, int led, int power)
            throws InterruptedException {
        UsbPads.await(() -> UsbPads.Connection.outputs.size() > index);
        byte[] report = UsbPads.Connection.outputs.get(index);
        assertEquals(0xf2, report[1] & 255);
        assertEquals(3, report[2] & 3);
        assertArrayEquals(new byte[] {(byte) hp, (byte) speaker, (byte) mic, (byte) route, (byte) led, (byte) power},
                Arrays.copyOfRange(report, 5, 11));
    }

    @Test
    public void aHostThatSendsOnlySpeakerSoundIsPlayedWithoutTheMicrophoneOrMuteButton() throws Exception {
        FailingWaveformBridge.controllerAudioHost = false;
        DualSenseHaptics haptics = stuckOutput(false);
        try {
            DualSenseController controller = new DualSenseController(
                    Shadow.newInstanceOf(UsbDevice.class), null, 42, null, null);
            assertFalse(controller.playsSpeaker());
            ReflectionHelpers.setField(controller, "haptics", haptics);
            assertTrue(controller.playsSpeaker());
            DualSenseHapticsQueue speaker = ReflectionHelpers.getField(haptics, "speaker");
            byte[] sound = new byte[960];
            java.util.Arrays.fill(sound, (byte) 1);

            controller.controllerAudio(DualSenseAudioPacket.SPEAKER, DualSenseAudioPacket.pcm(3, 900, sound, 960));
            assertEquals("not bound yet", 0, speaker.queuedFrames());

            controller.bindAudio(new StreamingMicrophone(), 3);
            assertNull("no mute button, microphone or headset route", ReflectionHelpers.getField(controller, "audioConnection"));
            assertFalse("the controller is left alone until sound comes",
                    ReflectionHelpers.<Boolean>getField(controller, "speakerPending"));
            controller.controllerAudio(DualSenseAudioPacket.SPEAKER, DualSenseAudioPacket.pcm(2, 900, sound, 960));
            assertEquals("another controller's", 0, speaker.queuedFrames());
            controller.controllerAudio(DualSenseAudioPacket.SPEAKER, DualSenseAudioPacket.pcm(3, 900, sound, 960));
            assertEquals(240, speaker.queuedFrames());
            assertTrue(ReflectionHelpers.<Boolean>getField(controller, "speakerPending"));

            // A headset plugged in takes the sound over.
            ReflectionHelpers.setField(controller, "speakerPending", false);
            ReflectionHelpers.callInstanceMethod(controller, "headphonesChanged", from(boolean.class, true));
            assertTrue(ReflectionHelpers.<Boolean>getField(controller, "speakerPending"));
            assertTrue(ReflectionHelpers.<Boolean>getField(controller, "audioHeadphones"));

            // The next stream counts from the start again and sets the route anew.
            ReflectionHelpers.setField(controller, "speakerPending", false);
            StreamingMicrophone next = new StreamingMicrophone();
            controller.bindAudio(next, 3);
            assertEquals(0, speaker.queuedFrames());
            assertFalse(ReflectionHelpers.<Boolean>getField(controller, "speakerPending"));

            // Silenced with the stream's sound, and heard again after it.
            DualSenseController.muteStreamSound(true);
            controller.controllerAudio(DualSenseAudioPacket.SPEAKER, DualSenseAudioPacket.pcm(3, 1, sound, 960));
            assertEquals("muted", 0, speaker.queuedFrames());
            DualSenseController.muteStreamSound(false);
            controller.controllerAudio(DualSenseAudioPacket.SPEAKER, DualSenseAudioPacket.pcm(3, 2, sound, 960));
            assertEquals(240, speaker.queuedFrames());
            assertTrue(ReflectionHelpers.<Boolean>getField(controller, "speakerPending"));

            // A host with its own controller audio takes the usual path instead.
            FailingWaveformBridge.controllerAudioHost = true;
            controller.bindAudio(next, 3);
            assertNull(ReflectionHelpers.getField(controller, "speakerConnection"));
            assertFalse(ReflectionHelpers.<Boolean>getField(controller, "speakerStarted"));
            assertSame(next, ReflectionHelpers.getField(controller, "audioConnection"));
        } finally {
            FailingWaveformBridge.controllerAudioHost = true;
            DualSenseController.muteStreamSound(false);
            FailingWaveformBridge.writeFails.countDown();
            haptics.close();
        }
    }

    /** A stream whose microphone may be used. */
    private static final class StreamingMicrophone extends NvConnection {
        boolean muted;

        StreamingMicrophone() {
            super(null, new ComputerDetails.AddressTuple("192.0.2.1", 47989), 47984, "test",
                    new StreamConfiguration.Builder().build(), null, null);
        }

        @Override public boolean canSendControllerInput() { return true; }
        @Override public int sendControllerIdentityEvent(byte slot, int vendor, int product) { return 0; }
        @Override public int sendControllerArrivalEvent(byte slot, short mask, byte type, int buttons, short caps) { return 0; }
        @Override public void sendControllerInput(short slot, short mask, int buttons, byte lt, byte rt,
                                                  short lx, short ly, short rx, short ry) { }
        @Override public boolean controllerMicrophonePermitted() { return true; }
        @Override public boolean isMicrophoneMuted() { return muted; }
    }

    @Test
    public void outputThatEndsIsNoLongerReadyWhenItReportsThat() throws Exception {
        FailingWaveformBridge.writeFails = new CountDownLatch(1);
        AtomicReference<DualSenseHaptics> output = new AtomicReference<>();
        AtomicBoolean readyWhenReported = new AtomicBoolean(true);
        CountDownLatch reported = new CountDownLatch(1);
        output.set(new DualSenseHaptics(usbAudio(false), active -> {
            readyWhenReported.set(output.get().isReady());
            reported.countDown();
        }));
        try {
            DualSenseController controller = new DualSenseController(
                    Shadow.newInstanceOf(UsbDevice.class), null, 42, null, null);
            ReflectionHelpers.setField(controller, "haptics", output.get());
            ReflectionHelpers.setField(controller, "audioConnection", new StreamingMicrophone());
            ReflectionHelpers.setField(controller, "microphoneOwner", new Object());
            ReflectionHelpers.setField(controller, "headphonesConnected", true);
            controller.controllerAudio(DualSenseAudioPacket.CONTROL, new byte[] {1, 3, 0, 0, 3, 0, 0, 0});
            assertTrue(controller.isHeadphoneAudioActive());
            FailingWaveformBridge.writeFails.countDown();
            assertTrue(reported.await(5, TimeUnit.SECONDS));
            // The route list reads this state when the output reports that it ended.
            assertFalse(readyWhenReported.get());
            assertFalse(controller.isHeadphoneAudioActive());
            ReflectionHelpers.callInstanceMethod(controller, "updateAudioState");
            int flags = ReflectionHelpers.getField(controller, "lastAudioFlags");
            assertEquals("neither playback nor capture", 0, flags & 3);
        } finally {
            FailingWaveformBridge.writeFails.countDown();
            output.get().close();
        }
    }

    @Test
    public void closingDoesNotWaitForAWorkerStuckInUsbAudioCleanup() throws Exception {
        FailingWaveformBridge.writeFails = new CountDownLatch(1);
        CountDownLatch microphoneStuck = new CountDownLatch(1);
        CountDownLatch unstick = new CountDownLatch(1);
        CountDownLatch motorsFree = new CountDownLatch(1);
        DualSenseHaptics haptics = new DualSenseHaptics(usbAudio(false), active -> {
            if (!active) motorsFree.countDown();
        });
        haptics.microphone(new DualSenseHaptics.Microphone() {
            @Override public boolean enabled() { return false; }
            @Override public boolean start() { return false; }
            @Override public void finish() { }
            @Override public void samples(byte[] pcm, int length) { }
            @Override public void ready(boolean ready) {
                // A capture-side callback that does not return while the controller fails.
                microphoneStuck.countDown();
                awaitUninterruptibly(unstick);
            }
            @Override public void closed() { }
        });
        ExecutorService mainThread = Executors.newSingleThreadExecutor();
        try {
            assertTrue(microphoneStuck.await(2, TimeUnit.SECONDS));
            // The waveform output fails; its worker now waits for the stuck microphone worker.
            FailingWaveformBridge.writeFails.countDown();
            assertTrue("motor fallback must not wait for USB cleanup", motorsFree.await(2, TimeUnit.SECONDS));
            long started = System.nanoTime();
            mainThread.submit(haptics::close).get(2, TimeUnit.SECONDS);
            long waitedMs = TimeUnit.NANOSECONDS.toMillis(System.nanoTime() - started);
            assertTrue("Stopping the controller waited " + waitedMs + " ms",
                    waitedMs < DualSenseHaptics.CLOSE_WAIT_MS + 1000);
            assertFalse(haptics.isReady());
        } finally {
            unstick.countDown();
            mainThread.shutdownNow();
        }
    }

    private static void awaitUninterruptibly(CountDownLatch latch) {
        boolean interrupted = false;
        while (true) {
            try {
                latch.await();
                break;
            } catch (InterruptedException e) {
                interrupted = true;
            }
        }
        if (interrupted) Thread.currentThread().interrupt();
    }
}
