package com.limelight.binding.video;

import android.app.Activity;
import android.app.Application;
import android.media.MediaCodec;
import android.media.MediaCodecInfo;
import android.media.MediaCodecInfo.CodecCapabilities;
import android.media.MediaCodecInfo.CodecProfileLevel;
import android.media.MediaFormat;

import com.limelight.PcViewLifecycleTest;
import com.limelight.nvstream.NvConnectionListener;
import com.limelight.nvstream.jni.MoonBridge;
import com.limelight.preferences.PreferenceConfiguration;

import org.junit.After;
import org.junit.Before;
import org.junit.Test;
import org.junit.runner.RunWith;
import org.robolectric.Robolectric;
import org.robolectric.RobolectricTestRunner;
import org.robolectric.android.controller.ActivityController;
import org.robolectric.annotation.Config;
import org.robolectric.shadows.MediaCodecInfoBuilder;
import org.robolectric.shadows.MediaCodecInfoBuilder.CodecCapabilitiesBuilder;
import org.robolectric.shadows.ShadowSystemClock;
import org.robolectric.util.ReflectionHelpers;

import java.lang.reflect.Proxy;
import java.time.Duration;
import java.util.ArrayList;
import java.util.Arrays;
import java.util.Collections;
import java.util.List;
import java.util.concurrent.CopyOnWriteArrayList;
import java.util.concurrent.atomic.AtomicInteger;

import static com.limelight.binding.video.DecoderFailureTest.FailingCodec;
import static org.junit.Assert.assertEquals;
import static org.junit.Assert.assertFalse;
import static org.junit.Assert.assertNotNull;
import static org.junit.Assert.assertNull;
import static org.junit.Assert.assertTrue;

/** Vendor low-latency key hangs: stripping vendor keys on repeat hangs, recording proven drops, and Dolby Vision takeover. */
@RunWith(RobolectricTestRunner.class)
@Config(sdk = 29, application = Application.class, instrumentedPackages = "com.limelight.nvstream.jni",
        shadows = {DecoderFailureTest.FailingCodec.class, PcViewLifecycleTest.NoNativeMoonBridge.class})
public class DecoderFailureVendorKeysTest {
    private static final String AML_AV1 = "OMX.amlogic.av1.decoder.awesome2";
    private static final String AV1 = "video/av01";
    private static final String HEVC = "video/hevc";
    private static final String MTK_HEVC = "c2.mtk.hevc.decoder";
    private static final String MTK_DV = "c2.mtk.dvhe.st.decoder";
    private static final String MTK_DV_AV1 = "c2.mtk.dvav1.10.decoder";

    private final List<Integer> terminated = new CopyOnWriteArrayList<>();
    private final List<Throwable> uncaught = new CopyOnWriteArrayList<>();
    private final List<Exception> crashes = new CopyOnWriteArrayList<>();
    // The stream log's lines (LimeLog) while a test runs, and a test's hook run with each as it is logged.
    private final List<String> log = new CopyOnWriteArrayList<>();
    private volatile java.util.function.Consumer<String> onLogLine;
    private final java.util.logging.Handler logLines = new java.util.logging.Handler() {
        @Override public void publish(java.util.logging.LogRecord record) {
            log.add(record.getMessage());
            java.util.function.Consumer<String> hook = onLogLine;
            if (hook != null) hook.accept(record.getMessage());
        }
        @Override public void flush() {}
        @Override public void close() {}
    };
    private Thread.UncaughtExceptionHandler previousHandler;
    private ActivityController<Activity> activity;
    private MediaCodecDecoderRenderer renderer;
    private final PreferenceConfiguration prefs = new PreferenceConfiguration();

    @Before
    public void setUp() {
        ReflectionHelpers.setStaticField(MediaCodecHelper.class, "initialized", true);
        java.util.logging.Logger.getLogger(com.limelight.LimeLog.class.getName()).addHandler(logLines);
        previousHandler = Thread.getDefaultUncaughtExceptionHandler();
        Thread.setDefaultUncaughtExceptionHandler((thread, e) -> uncaught.add(e));
        NvConnectionListener listener = (NvConnectionListener) Proxy.newProxyInstance(
                NvConnectionListener.class.getClassLoader(), new Class<?>[] {NvConnectionListener.class},
                (proxy, method, args) -> {
                    if (method.getName().equals("connectionTerminated")) terminated.add((Integer) args[0]);
                    return null;
                });
        ReflectionHelpers.setStaticField(MoonBridge.class, "connectionListener", listener);

        activity = Robolectric.buildActivity(Activity.class).create();
        FailingCodec.released = true;
        FailingCodec.refuseName = null;
        FailingCodec.duringDequeue = null;
    }

    @After
    public void tearDown() throws Exception {
        onLogLine = null;
        if (renderer != null) {
            ReflectionHelpers.setField(renderer, "stopping", true);
            Thread thread = ReflectionHelpers.getField(renderer, "rendererThread");
            if (thread != null) thread.join(5000);
            MediaCodec own = ReflectionHelpers.getField(renderer, "videoDecoder");
            if (own != null) own.release();
        }
        ReflectionHelpers.setStaticField(MoonBridge.class, "connectionListener", null);
        Thread.setDefaultUncaughtExceptionHandler(previousHandler);
        FailingCodec.released = true;
        FailingCodec.refuseName = null;
        FailingCodec.duringDequeue = null;
        activity.get().getSharedPreferences(VendorKeyHangs.PREFS, 0).edit().clear().commit();
        activity.close();
        java.util.logging.Logger.getLogger(com.limelight.LimeLog.class.getName()).removeHandler(logLines);
    }

    private void failOnce() {
        DecoderFailureTest.failOnce(renderer);
    }

    private void recoverOnTheInputThread() {
        DecoderFailureTest.recoverOnTheInputThread(renderer);
    }

    /**
     * The TV's hang (TCL C6K: no input after one to four frames with the vendor keys, a clean stream
     * without them): the first hang gets the reset with the same keys any decoder gets; hanging again
     * before it ran well, the decoder is set up by setup's ladder without them, and once it ran well
     * so, the next streams start it without them.
     */
    @Test
    public void aDecoderThatHangsWithItsVendorKeysAgainAfterAResetRunsWithoutThem() {
        renderer = streamWithVendorKeys(MTK_HEVC, HEVC);
        RealRebuild recovery = realRebuild();
        List<String> tuned = vendorKeys(ReflectionHelpers.getField(renderer, "configuredFormat"));
        assertFalse("the MediaTek preset", tuned.isEmpty());

        FailingCodec.released = false;
        assertFalse(fetch());
        recoverOnTheInputThread();
        assertEquals(Arrays.asList("reset", "configure"), recovery.steps);

        // Three frames, as the TV put out, and no input again: set up anew without the keys instead
        // of another reset with them.
        ReflectionHelpers.setField(renderer, "numFramesOut", 3);
        assertFalse(fetch());
        recoverOnTheInputThread();
        assertEquals(Arrays.asList("reset", "configure", "rebuild"), recovery.steps);
        assertTrue(terminated.isEmpty());
        assertNull(renderer.getDecoderFailure());
        MediaFormat keyless = ReflectionHelpers.getField(renderer, "configuredFormat");
        assertEquals(Collections.emptyList(), vendorKeys(keyless));
        assertEquals("Android's own flag stays", 1, keyless.getInteger(MediaFormat.KEY_LOW_LATENCY));
        List<String> dropped = hungKeys(MTK_HEVC, HEVC);
        List<String> droppedNames = new ArrayList<>();
        for (String key : dropped) droppedNames.add(key.substring(0, key.indexOf('=')));
        assertTrue(dropped.toString(), droppedNames.containsAll(tuned));
        assertFalse(dropped.toString(), droppedNames.contains(MediaFormat.KEY_LOW_LATENCY));
        // The log says the keys went after a hang, and which.
        assertTrue(log.toString(), log.stream().anyMatch(line -> line.startsWith(MTK_HEVC + " took no input for ") &&
                line.endsWith(" ms with its vendor low-latency keys, again after a reset; setting it up again" +
                        " without them: " + String.join(", ", dropped))));
        assertTrue(log.toString(), log.contains("Decoder " + MTK_HEVC + " gets no vendor low-latency keys: it hung" +
                " with them (" + String.join(", ", dropped) + ")"));
        assertTrue(log.toString(), log.stream().anyMatch(line -> line.startsWith("Decoder " + MTK_HEVC +
                " (vendor keys not run on this hardware) tuning keys applied: ") &&
                line.endsWith("; dropped after a hang: " + String.join(", ", dropped))));

        // Not recorded before it ran well without them (600 frames over 10 s)...
        ReflectionHelpers.setField(renderer, "numFramesOut", 3 + 599);
        ShadowSystemClock.advanceBy(Duration.ofMillis(10_000));
        ReflectionHelpers.callInstanceMethod(renderer, "recordVendorKeyHang");
        assertNull(VendorKeyHangs.recorded(activity.get(), VendorKeyHangs.key(MTK_HEVC, HEVC)));
        // ...and once it did, for the next streams, with the keys it hung with.
        ReflectionHelpers.setField(renderer, "numFramesOut", 3 + 600);
        ReflectionHelpers.callInstanceMethod(renderer, "recordVendorKeyHang");
        assertEquals(dropped, VendorKeyHangs.recorded(activity.get(), VendorKeyHangs.key(MTK_HEVC, HEVC)));
        assertTrue(terminated.isEmpty());
    }

    /**
     * Another app in front: a view that gives no buffer back stops the decoder too, on either end. That says nothing
     * about its keys, and nothing may stay of it. Back in view, a decoder that then hangs is reset as always.
     */
    @Test
    public void aDecoderThatStopsBehindAHiddenViewKeepsItsKeys() {
        renderer = streamWithVendorKeys(MTK_HEVC, HEVC);
        RealRebuild recovery = realRebuild();
        MediaCodecRecovery watch = ReflectionHelpers.getField(renderer, "recovery");
        renderer.setInView(false);
        FailingCodec.released = false;
        for (int i = 0; i < 3; i++) {
            assertFalse(fetch());
            assertEquals(MediaCodecDecoderRenderer.CR_RECOVERY_TYPE_NONE, (int) renderer.codecRecoveryType.get());
        }
        for (int second = 1; second <= 20; second++) {
            ReflectionHelpers.setField(renderer, "numFramesIn", second * 60);
            watch.onOutputProgressTick();
        }
        assertEquals(MediaCodecDecoderRenderer.CR_RECOVERY_TYPE_NONE, (int) renderer.codecRecoveryType.get());
        assertTrue(recovery.steps.toString(), recovery.steps.isEmpty());
        assertTrue(renderer.hungKeys.isEmpty());

        // Seen again after most of a wait: the part behind the other app doesn't count.
        renderer.setInView(true);
        assertEquals(0, renderer.tookPicturesForMs(0));
        assertFalse(fetch());
        recoverOnTheInputThread();
        assertEquals(Arrays.asList("reset", "configure"), recovery.steps);
        assertTrue(terminated.isEmpty());
        ReflectionHelpers.setField(renderer, "numFramesOut", 2000);
        ShadowSystemClock.advanceBy(Duration.ofMillis(20_000));
        ReflectionHelpers.callInstanceMethod(renderer, "recordVendorKeyHang");
        assertNull(VendorKeyHangs.recorded(activity.get(), VendorKeyHangs.key(MTK_HEVC, HEVC)));
    }

    /** Hanging without its vendor keys as well, the decoder loses Android's flag too, and the record names both. */
    @Test
    public void aDecoderThatStillHangsWithoutItsVendorKeysRunsWithoutAndroidsFlagToo() {
        renderer = streamWithVendorKeys(MTK_HEVC, HEVC);
        RealRebuild recovery = realRebuild();
        hangTwice();
        recoverOnTheInputThread();
        List<String> both = new ArrayList<>(hungKeys(MTK_HEVC, HEVC));
        assertFalse(both.toString(), both.isEmpty() || both.contains("low-latency=1"));
        both.add(0, "low-latency=1");

        assertFalse(fetch());
        recoverOnTheInputThread();
        assertEquals(Arrays.asList("reset", "configure", "rebuild", "rebuild"), recovery.steps);
        assertNoLowLatencyKeys(renderer);
        assertTrue(log.toString(), log.contains("Decoder " + MTK_HEVC + " gets no low-latency keys: it hung with them (" +
                String.join(", ", both) + ")"));
        assertTrue(terminated.isEmpty());
        assertEquals(both, recordAfter(MTK_HEVC, HEVC, 600, 10_000));
    }

    @Test
    public void aDecoderThatHangsWithoutAnyLowLatencyKeyEndsTheStreamUnrecorded() {
        renderer = streamWithVendorKeys(MTK_HEVC, HEVC);
        RealRebuild recovery = realRebuild();
        FailingCodec.released = false;
        assertFalse(fetch());
        recoverOnTheInputThread();
        // No frame since the reset: today this ended the stream; now the keys go first.
        assertFalse(fetch());
        recoverOnTheInputThread();
        assertEquals(Arrays.asList("reset", "configure", "rebuild"), recovery.steps);
        // No frame without them either: Android's flag goes.
        assertFalse(fetch());
        recoverOnTheInputThread();
        assertEquals(Arrays.asList("reset", "configure", "rebuild", "rebuild"), recovery.steps);
        assertTrue(terminated.isEmpty());

        // Still none, and nothing left to leave out: the stream ends, with no other try.
        assertFalse(fetch());
        assertEquals(Collections.singletonList(MoonBridge.CLIENT_ERROR_DECODER), terminated);
        String failure = renderer.getDecoderFailure();
        assertTrue(failure, failure.startsWith(MTK_HEVC + " took no input for "));
        assertTrue(failure, failure.contains(", also after its setup without low-latency keys"));
        assertEquals(Arrays.asList("reset", "configure", "rebuild", "rebuild"), recovery.steps);
        // The keys were not what hung it: nothing is recorded against them.
        ReflectionHelpers.setField(renderer, "numFramesOut", 600);
        ShadowSystemClock.advanceBy(Duration.ofMillis(10_000));
        ReflectionHelpers.callInstanceMethod(renderer, "recordVendorKeyHang");
        assertNull(VendorKeyHangs.recorded(activity.get(), VendorKeyHangs.key(MTK_HEVC, HEVC)));
    }

    @Test
    public void aDecoderThatAlsoHangsWithoutItsKeysIsNotRecordedThoughItRunsWellLater() {
        renderer = streamWithVendorKeys(MTK_HEVC, HEVC);
        RealRebuild recovery = realRebuild();
        FailingCodec.released = false;
        assertFalse(fetch());
        recoverOnTheInputThread();
        assertFalse(fetch());
        recoverOnTheInputThread();
        assertFalse(fetch());
        recoverOnTheInputThread();
        // Frames without any of the keys, then no input again: reset as any decoder, without the keys.
        ReflectionHelpers.setField(renderer, "numFramesOut", 10);
        assertFalse(fetch());
        recoverOnTheInputThread();
        assertEquals(Arrays.asList("reset", "configure", "rebuild", "rebuild", "reset", "configure"), recovery.steps);
        // It runs well after that reset, but the keys were not all of the hang: no record.
        ReflectionHelpers.setField(renderer, "numFramesOut", 10 + 600);
        ShadowSystemClock.advanceBy(Duration.ofMillis(10_000));
        ReflectionHelpers.callInstanceMethod(renderer, "recordVendorKeyHang");
        assertNull(VendorKeyHangs.recorded(activity.get(), VendorKeyHangs.key(MTK_HEVC, HEVC)));
        assertTrue(terminated.isEmpty());
    }

    @Test
    public void aDecoderThatRanWellAfterItsResetIsResetWithItsKeysAgain() {
        renderer = streamWithVendorKeys(MTK_HEVC, HEVC);
        RealRebuild recovery = realRebuild();
        FailingCodec.released = false;
        assertFalse(fetch());
        recoverOnTheInputThread();
        // 600 frames over 10 s since: a later hang is a first one again, and the keys stay.
        ReflectionHelpers.setField(renderer, "numFramesOut", 600);
        ShadowSystemClock.advanceBy(Duration.ofMillis(10_000));
        assertFalse(fetch());
        recoverOnTheInputThread();
        assertEquals(Arrays.asList("reset", "configure", "reset", "configure"), recovery.steps);
        assertNull(hungKeys(MTK_HEVC, HEVC));
        assertFalse(((List<?>) ReflectionHelpers.getField(renderer, "lowLatencyKeysVendor")).isEmpty());
        assertTrue(terminated.isEmpty());
    }

    /**
     * nightjar#243: a box's AV1 decoder takes every frame and shows none, and whether the vendor key or
     * Android's flag does it was never found out. The setup after the hang has neither, and the next
     * streams start that way, also after an app update.
     */
    @Test
    public void anAmlogicAv1DecoderThatShowsNothingRunsWithoutAnyLowLatencyKeyAlsoAfterAnAppUpdate() {
        renderer = streamWithVendorKeys(AML_AV1, AV1);
        MediaFormat asked = ReflectionHelpers.getField(renderer, "configuredFormat");
        assertEquals(1, asked.getInteger(MediaFormat.KEY_LOW_LATENCY));
        assertEquals(1, asked.getInteger("vendor.low-latency.enable"));
        RealRebuild recovery = realRebuild();
        assertTrue(renderer.recovery.resetHungDecoder(6000, true));
        recoverOnTheInputThread();
        assertTrue(renderer.recovery.resetHungDecoder(6000, true));
        recoverOnTheInputThread();
        assertEquals(Arrays.asList("reset", "configure", "rebuild"), recovery.steps);
        assertNoLowLatencyKeys(renderer);
        assertTrue(terminated.isEmpty());
        assertNotNull(recordAfter(AML_AV1, AV1, 600, 10_000));
        releaseDecoder(renderer);

        activity.get().getSharedPreferences(VendorKeyHangs.PREFS, 0).edit()
                .putString(VendorKeyHangs.STAMP, "801|" + android.os.Build.FINGERPRINT).commit();
        renderer = streamWithVendorKeys(AML_AV1, AV1);
        assertNoLowLatencyKeys(renderer);
        releaseDecoder(renderer);

        // On asks for them all the same.
        prefs.av1LowLatencyMode = PreferenceConfiguration.AV1_LOW_LATENCY_ON;
        renderer = streamWithVendorKeys(AML_AV1, AV1);
        MediaFormat on = ReflectionHelpers.getField(renderer, "configuredFormat");
        assertEquals(1, on.getInteger(MediaFormat.KEY_LOW_LATENCY));
        assertEquals(1, on.getInteger("vendor.low-latency.enable"));
    }

    @Test
    public void av1FlagsOffLeaveOutEveryLowLatencyKeyForAv1Only() {
        prefs.av1LowLatencyMode = PreferenceConfiguration.AV1_LOW_LATENCY_OFF;
        renderer = streamWithVendorKeys(AML_AV1, AV1);
        assertNoLowLatencyKeys(renderer);
        assertEquals("off (av1_off)", MediaCodecOverlayReport.describeVendor(renderer));
        releaseDecoder(renderer);
        renderer = streamWithVendorKeys(MTK_HEVC, HEVC);
        MediaFormat hevc = ReflectionHelpers.getField(renderer, "configuredFormat");
        assertEquals(1, hevc.getInteger(MediaFormat.KEY_LOW_LATENCY));
        assertFalse(vendorKeys(hevc).isEmpty());
    }

    /** A Dolby Vision decoder takes AV1 (profile 10) as video/dolby-vision: what holds for AV1 holds there too. */
    @Test
    public void dolbyVisionOnAv1LosesEveryKeyAtOnceAndFollowsTheAv1Setting() {
        renderer = dolbyVisionAv1StreamWithVendorKeys();
        MediaFormat asked = ReflectionHelpers.getField(renderer, "configuredFormat");
        assertEquals(HdrFormatPolicy.MIME_DOLBY_VISION, asked.getString(MediaFormat.KEY_MIME));
        assertEquals(1, asked.getInteger(MediaFormat.KEY_LOW_LATENCY));
        assertFalse(((List<?>) ReflectionHelpers.getField(renderer, "lowLatencyKeysVendor")).isEmpty());
        RealRebuild recovery = realRebuild();
        hangTwice();
        recoverOnTheInputThread();
        assertEquals(Arrays.asList("reset", "configure", "rebuild"), recovery.steps);
        assertNoLowLatencyKeys(renderer);
        assertTrue(hungKeys(MTK_DV_AV1, HdrFormatPolicy.MIME_DOLBY_VISION).contains("low-latency=1"));
        releaseDecoder(renderer);

        prefs.av1LowLatencyMode = PreferenceConfiguration.AV1_LOW_LATENCY_OFF;
        renderer = dolbyVisionAv1StreamWithVendorKeys();
        MediaFormat off = ReflectionHelpers.getField(renderer, "configuredFormat");
        assertEquals(HdrFormatPolicy.MIME_DOLBY_VISION, off.getString(MediaFormat.KEY_MIME));
        assertNoLowLatencyKeys(renderer);
        assertEquals("off (av1_off)", MediaCodecOverlayReport.describeVendor(renderer));
    }

    // A record of vendor keys only, as every one up to 8.0.1: the decoder ran well with Android's flag and
    // keeps it, until it hangs with that as well.
    @Test
    public void aDecoderOfAnOlderRecordLosesAndroidsFlagOnlyOnceItHangsWithThatToo() {
        List<String> vendorOnly = Collections.singletonList("vendor.mtk.vdec.low-latency.mode=1");
        VendorKeyHangs.record(activity.get(), VendorKeyHangs.key(MTK_HEVC, HEVC), vendorOnly);
        renderer = streamWithVendorKeys(MTK_HEVC, HEVC);
        MediaFormat format = ReflectionHelpers.getField(renderer, "configuredFormat");
        assertEquals(Collections.emptyList(), vendorKeys(format));
        assertEquals(1, format.getInteger(MediaFormat.KEY_LOW_LATENCY));

        RealRebuild recovery = realRebuild();
        hangTwice();
        recoverOnTheInputThread();
        assertEquals(Arrays.asList("reset", "configure", "rebuild"), recovery.steps);
        assertNoLowLatencyKeys(renderer);
        assertEquals(Arrays.asList("low-latency=1", "vendor.mtk.vdec.low-latency.mode=1"), hungKeys(MTK_HEVC, HEVC));
        assertEquals(hungKeys(MTK_HEVC, HEVC), recordAfter(MTK_HEVC, HEVC, 600, 10_000));
    }

    @Test
    public void aDecoderWithOnlyAndroidsFlagIsSetUpWithoutItAfterASecondHang() {
        renderer = streamWithVendorKeys("c2.android.hevc.decoder", HEVC);
        assertEquals(Collections.emptyList(), ReflectionHelpers.getField(renderer, "lowLatencyKeysVendor"));
        RealRebuild recovery = realRebuild();
        hangTwice();
        recoverOnTheInputThread();
        assertEquals(Arrays.asList("reset", "configure", "rebuild"), recovery.steps);
        assertNoLowLatencyKeys(renderer);
        assertTrue(log.toString(), log.contains("Decoder c2.android.hevc.decoder gets no low-latency keys: it hung with" +
                " them (low-latency=1)"));
        assertTrue(terminated.isEmpty());
    }

    private static void assertNoLowLatencyKeys(MediaCodecDecoderRenderer stream) {
        MediaFormat format = ReflectionHelpers.getField(stream, "configuredFormat");
        assertFalse(format.toString(), format.containsKey(MediaFormat.KEY_LOW_LATENCY));
        assertEquals(Collections.emptyList(), vendorKeys(format));
    }

    @Test
    public void aDecoderWhoseFormatHasNoLowLatencyKeysEndsTheStreamAsBefore() {
        // The HEVC setting is Off, so there is nothing to leave out.
        prefs.disableHevcLowLatency = true;
        renderer = streamWithVendorKeys("c2.android.hevc.decoder", HEVC);
        assertNoLowLatencyKeys(renderer);
        RealRebuild recovery = realRebuild();
        FailingCodec.released = false;
        assertFalse(fetch());
        recoverOnTheInputThread();
        assertFalse(fetch());
        assertEquals(Arrays.asList("reset", "configure"), recovery.steps);
        assertEquals(Collections.singletonList(MoonBridge.CLIENT_ERROR_DECODER), terminated);
        assertTrue(renderer.getDecoderFailure(), renderer.getDecoderFailure().startsWith(
                "c2.android.hevc.decoder took no input for 5000 ms, also after a reset"));
    }

    @Test
    public void aDecoderThatCannotBeSetUpWithoutItsVendorKeysEndsTheStream() {
        renderer = streamWithVendorKeys(MTK_HEVC, HEVC);
        RealRebuild recovery = realRebuild();
        hangTwice();
        // No codec of that name can be created any more: every try of the ladder fails.
        FailingCodec.refuseName = MTK_HEVC;
        recoverOnTheInputThread();
        assertEquals(Arrays.asList("reset", "configure", "rebuild"), recovery.steps);
        assertEquals(Collections.singletonList(MoonBridge.CLIENT_ERROR_DECODER), terminated);
        String failure = renderer.getDecoderFailure();
        assertTrue(failure, failure.startsWith(MTK_HEVC + " could not be set up again after it failed (") &&
                failure.contains("no free decoder"));
        assertEquals(1, crashes.size());
        assertNull(recordAfter(MTK_HEVC, HEVC, 600, 10_000));
    }

    @Test
    public void aSetupWithoutTheVendorKeysThatHangsItselfEndsTheStream() throws Exception {
        renderer = streamWithVendorKeys(MTK_HEVC, HEVC);
        RealRebuild recovery = realRebuild();
        FailingCodec.released = false;
        assertFalse(fetch());
        recoverOnTheInputThread();
        // The setup without the keys hangs inside MediaCodec, holding the recovery monitor, until released.
        java.util.concurrent.CountDownLatch inSetup = new java.util.concurrent.CountDownLatch(1);
        java.util.concurrent.CountDownLatch release = new java.util.concurrent.CountDownLatch(1);
        recovery.beforeRebuild = () -> {
            inSetup.countDown();
            try {
                release.await(30, java.util.concurrent.TimeUnit.SECONDS);
            } catch (InterruptedException e) {
                Thread.currentThread().interrupt();
            }
        };
        ReflectionHelpers.setField(renderer, "hangResetTimeoutMs", 1000L);
        assertFalse(fetch());
        List<Throwable> failed = new CopyOnWriteArrayList<>();
        Thread setup = new Thread(() -> {
            try {
                recoverOnTheInputThread();
            } catch (Throwable e) {
                failed.add(e);
            }
        });
        setup.setDaemon(true);
        setup.start();
        try {
            assertTrue("the setup began", inSetup.await(10, java.util.concurrent.TimeUnit.SECONDS));
            long deadline = System.nanoTime() + 10_000_000_000L;
            while (terminated.isEmpty() && System.nanoTime() < deadline) Thread.sleep(5);
            assertEquals(Collections.singletonList(MoonBridge.CLIENT_ERROR_DECODER), terminated);
            String failure = renderer.getDecoderFailure();
            assertTrue(failure, failure.startsWith(MTK_HEVC + " took no input for ") && failure.endsWith(
                    " ms, and its setup without vendor low-latency keys did not finish within 1000 ms"));
        } finally {
            release.countDown();
            setup.join(10_000);
        }
        assertFalse("the setup never finished", setup.isAlive());
        assertEquals(Collections.emptyList(), failed);
        assertEquals(1, crashes.size());
        // The stream ended: the setup finishing afterwards records nothing.
        assertNull(recordAfter(MTK_HEVC, HEVC, 600, 10_000));
    }

    @Test
    public void aDolbyVisionDecoderIsSetUpAgainWithoutItsVendorKeysRatherThanDropped() {
        renderer = dolbyVisionStreamWithVendorKeys();
        assertTrue((boolean) ReflectionHelpers.getField(renderer, "dolbyVisionActive"));
        assertFalse(vendorKeys(ReflectionHelpers.getField(renderer, "configuredFormat")).isEmpty());
        RealRebuild recovery = realRebuild();
        hangTwice();
        recoverOnTheInputThread();
        assertEquals(Arrays.asList("reset", "configure", "rebuild"), recovery.steps);
        assertFalse("the Dolby Vision decoder is what is tried without the keys",
                (boolean) ReflectionHelpers.getField(renderer, "dolbyVisionFailed"));
        MediaFormat keyless = ReflectionHelpers.getField(renderer, "configuredFormat");
        assertEquals(HdrFormatPolicy.MIME_DOLBY_VISION, keyless.getString(MediaFormat.KEY_MIME));
        assertEquals(Collections.emptyList(), vendorKeys(keyless));
        assertTrue(terminated.isEmpty());
        assertNotNull(recordAfter(MTK_DV, HdrFormatPolicy.MIME_DOLBY_VISION, 600, 10_000));
        assertNull(VendorKeyHangs.recorded(activity.get(), VendorKeyHangs.key(MTK_HEVC, HEVC)));
    }

    @Test
    public void anotherDecoderTakingOverFromTheOneThatHungLeavesNoRecord() {
        renderer = dolbyVisionStreamWithVendorKeys();
        realRebuild();
        hangTwice();
        // The Dolby Vision decoder refuses its setup without the keys; HEVC takes the stream, with its own.
        FailingCodec.refuseName = MTK_DV;
        recoverOnTheInputThread();
        assertTrue(terminated.isEmpty());
        assertTrue((boolean) ReflectionHelpers.getField(renderer, "dolbyVisionFailed"));
        MediaFormat taken = ReflectionHelpers.getField(renderer, "configuredFormat");
        assertEquals(HEVC, taken.getString(MediaFormat.KEY_MIME));
        assertFalse(vendorKeys(taken).isEmpty());
        // However well HEVC runs, it shows nothing about the Dolby Vision decoder without its keys.
        assertNull(recordAfter(MTK_DV, HdrFormatPolicy.MIME_DOLBY_VISION, 600, 10_000));
        assertNull(VendorKeyHangs.recorded(activity.get(), VendorKeyHangs.key(MTK_HEVC, HEVC)));
    }

    @Test
    public void sixHundredFramesInUnderTenSecondsAreNotYetRunningWell() {
        renderer = streamWithVendorKeys(MTK_HEVC, HEVC);
        realRebuild();
        hangTwice();
        recoverOnTheInputThread();
        assertNull(recordAfter(MTK_HEVC, HEVC, 600, 9_999));
        assertNotNull(recordAfter(MTK_HEVC, HEVC, 600, 1));
    }

    @Test
    public void aRecoveryAfterTheSetupWithoutTheVendorKeysLeavesNoRecord() {
        renderer = streamWithVendorKeys(MTK_HEVC, HEVC);
        RealRebuild recovery = realRebuild();
        hangTwice();
        recoverOnTheInputThread();
        // It fails again without a hang, and a reset recovers it: still failing, not running well.
        failOnce();
        recoverOnTheInputThread();
        assertEquals(Arrays.asList("reset", "configure", "rebuild", "reset", "configure"), recovery.steps);
        assertTrue(terminated.isEmpty());
        assertNull(recordAfter(MTK_HEVC, HEVC, 600, 10_000));
    }

    @Test
    public void aStallRightAtTheTenSecondMarkLeavesNoRecord() {
        renderer = streamWithVendorKeys(MTK_HEVC, HEVC);
        realRebuild();
        hangTwice();
        recoverOnTheInputThread();
        // 600 frames (5 s at 120 FPS), then no input: the latency thread looks at the 10 s mark, a second
        // into the wait, 4 s before the hang check would time it.
        ReflectionHelpers.setField(renderer, "numFramesOut", 600);
        ShadowSystemClock.advanceBy(Duration.ofMillis(9_000));
        List<Boolean> looked = new CopyOnWriteArrayList<>();
        FailingCodec.duringDequeue = () -> {
            if (looked.isEmpty()) {
                looked.add(true);
                ReflectionHelpers.callInstanceMethod(renderer, "recordVendorKeyHang");
            }
        };
        assertFalse(fetch());
        assertEquals(Collections.singletonList(true), looked);
        assertNull(VendorKeyHangs.recorded(activity.get(), VendorKeyHangs.key(MTK_HEVC, HEVC)));
        // The hang it was then cleared the record for good.
        FailingCodec.duringDequeue = null;
        ReflectionHelpers.callInstanceMethod(renderer, "recordVendorKeyHang");
        assertNull(VendorKeyHangs.recorded(activity.get(), VendorKeyHangs.key(MTK_HEVC, HEVC)));
    }

    @Test
    public void aWaitAsLongAsAHangLeavesNoRecordBeforeTheHangCheckTimesIt() {
        renderer = streamWithVendorKeys(MTK_HEVC, HEVC);
        realRebuild();
        hangTwice();
        recoverOnTheInputThread();
        // 600 frames, then no input from 5 s on: the wait ends at the 10 s mark. The latency thread looks
        // after the wait stopped showing, as the stall line is logged, before the hang check runs.
        ReflectionHelpers.setField(renderer, "numFramesOut", 600);
        ShadowSystemClock.advanceBy(Duration.ofMillis(5_000));
        List<Boolean> looked = new CopyOnWriteArrayList<>();
        onLogLine = line -> {
            if (line.startsWith("Decoder input waits over 20 ms") && looked.isEmpty()) {
                looked.add(true);
                assertEquals(-1L, (long) ReflectionHelpers.getField(renderer, "inputWaitSinceMs"));
                ReflectionHelpers.callInstanceMethod(renderer, "recordVendorKeyHang");
            }
        };
        assertFalse(fetch());
        onLogLine = null;
        assertEquals(Collections.singletonList(true), looked);
        assertNull(VendorKeyHangs.recorded(activity.get(), VendorKeyHangs.key(MTK_HEVC, HEVC)));
        ReflectionHelpers.callInstanceMethod(renderer, "recordVendorKeyHang");
        assertNull(VendorKeyHangs.recorded(activity.get(), VendorKeyHangs.key(MTK_HEVC, HEVC)));
        assertTrue(terminated.isEmpty());
    }

    @Test
    public void plannedRestartsAfterTheSetupWithoutTheVendorKeysStillLetItBeRecorded() {
        renderer = streamWithVendorKeys(MTK_HEVC, HEVC);
        RealRebuild recovery = realRebuild();
        hangTwice();
        recoverOnTheInputThread();
        // A size change and HDR metadata missing from the output restart it as planned, not as failures.
        for (String reason : Arrays.asList("size change", "HDR metadata missing from the output")) {
            ReflectionHelpers.callInstanceMethod(renderer, "requestRestart",
                    ReflectionHelpers.ClassParameter.from(String.class, reason));
            recoverOnTheInputThread();
        }
        assertEquals(Arrays.asList("reset", "configure", "rebuild", "stop", "configure", "stop", "configure"),
                recovery.steps);
        assertTrue(terminated.isEmpty());
        assertNotNull(recordAfter(MTK_HEVC, HEVC, 600, 10_000));
    }

    @Test
    public void aPlannedRestartThatFailsPartwayLeavesNoRecord() {
        renderer = streamWithVendorKeys(MTK_HEVC, HEVC);
        RealRebuild recovery = realRebuild();
        hangTwice();
        recoverOnTheInputThread();
        // At 9 s a size change restarts it; its configure() fails, and a reset and configure bring it back.
        ShadowSystemClock.advanceBy(Duration.ofMillis(9_000));
        recovery.configureFails = new IllegalStateException("configure");
        ReflectionHelpers.callInstanceMethod(renderer, "requestRestart",
                ReflectionHelpers.ClassParameter.from(String.class, "size change"));
        recoverOnTheInputThread();
        assertEquals(Arrays.asList("reset", "configure", "rebuild", "stop", "configure", "reset", "configure"),
                recovery.steps);
        assertTrue(terminated.isEmpty());
        // At 10 s, 600 frames since the hang reset: it failed meanwhile, so it did not run well.
        assertNull(recordAfter(MTK_HEVC, HEVC, 600, 1_000));
    }

    @Test
    public void anExceptionSwallowedWhileARecoveryIsPendingLeavesNoRecord() {
        renderer = streamWithVendorKeys(MTK_HEVC, HEVC);
        RealRebuild recovery = realRebuild();
        hangTwice();
        recoverOnTheInputThread();
        // No attempt left and a size change pending: the exception asks for no recovery of its own and
        // is not thrown, but the decoder failed.
        int maxTries = ReflectionHelpers.getStaticField(MediaCodecDecoderRenderer.class, "CR_MAX_TRIES");
        ReflectionHelpers.setField(renderer, "codecRecoveryAttempts", maxTries);
        ReflectionHelpers.callInstanceMethod(renderer, "requestRestart",
                ReflectionHelpers.ClassParameter.from(String.class, "size change"));
        failOnce();
        assertFalse((boolean) ReflectionHelpers.getField(renderer, "recoveryAfterFailure"));
        recoverOnTheInputThread();
        assertEquals(Arrays.asList("reset", "configure", "rebuild", "stop", "configure"), recovery.steps);
        assertTrue(terminated.isEmpty());
        assertNull(recordAfter(MTK_HEVC, HEVC, 600, 10_000));
    }

    @Test
    public void aRecoveryAskedForByAnyOtherPathLeavesNoRecord() {
        renderer = streamWithVendorKeys(MTK_HEVC, HEVC);
        RealRebuild recovery = realRebuild();
        hangTwice();
        recoverOnTheInputThread();
        // A reset asked for by no path that clears the flag itself: the recovery clears it all the same.
        int reset = ReflectionHelpers.getStaticField(MediaCodecDecoderRenderer.class, "CR_RECOVERY_TYPE_RESET");
        ((AtomicInteger) ReflectionHelpers.getField(renderer, "codecRecoveryType")).set(reset);
        recoverOnTheInputThread();
        assertEquals(Arrays.asList("reset", "configure", "rebuild", "reset", "configure"), recovery.steps);
        assertTrue(terminated.isEmpty());
        assertNull(recordAfter(MTK_HEVC, HEVC, 600, 10_000));
    }

    @Test
    public void aDecoderTakingOverGetsItsOwnResetAndSetupWithoutItsVendorKeys() {
        renderer = dolbyVisionStreamWithVendorKeys();
        RealRebuild recovery = realRebuild();
        hangTwice();
        // The Dolby Vision decoder refuses its setup without the keys; HEVC takes the stream, with its own.
        FailingCodec.refuseName = MTK_DV;
        recoverOnTheInputThread();
        assertTrue((boolean) ReflectionHelpers.getField(renderer, "dolbyVisionFailed"));
        assertFalse(vendorKeys(ReflectionHelpers.getField(renderer, "configuredFormat")).isEmpty());
        assertNotNull(hungKeys(MTK_DV, HdrFormatPolicy.MIME_DOLBY_VISION));
        assertNull(hungKeys(MTK_HEVC, HEVC));

        // A few frames, then HEVC hangs: the reset with its keys any decoder's first hang gets...
        ReflectionHelpers.setField(renderer, "numFramesOut", 3);
        assertFalse(fetch());
        recoverOnTheInputThread();
        assertEquals(Arrays.asList("reset", "configure", "rebuild", "reset", "configure"), recovery.steps);
        assertNull(hungKeys(MTK_HEVC, HEVC));
        // ...and hanging again before it ran well, its own setup without them.
        ReflectionHelpers.setField(renderer, "numFramesOut", 5);
        assertFalse(fetch());
        recoverOnTheInputThread();
        assertEquals(Arrays.asList("reset", "configure", "rebuild", "reset", "configure", "rebuild"), recovery.steps);
        assertTrue(terminated.isEmpty());
        MediaFormat keyless = ReflectionHelpers.getField(renderer, "configuredFormat");
        assertEquals(HEVC, keyless.getString(MediaFormat.KEY_MIME));
        assertEquals(Collections.emptyList(), vendorKeys(keyless));
        assertNotNull(hungKeys(MTK_HEVC, HEVC));
        // Once HEVC ran well so, it is recorded; the Dolby Vision decoder never ran without its keys.
        assertNotNull(recordAfter(MTK_HEVC, HEVC, 600, 10_000));
        assertNull(VendorKeyHangs.recorded(activity.get(), VendorKeyHangs.key(MTK_DV, HdrFormatPolicy.MIME_DOLBY_VISION)));
        // Having run well, it gets the reset any decoder's first hang gets.
        assertFalse(fetch());
        recoverOnTheInputThread();
        assertEquals(Arrays.asList("reset", "configure", "rebuild", "reset", "configure", "rebuild", "reset", "configure"),
                recovery.steps);
        assertTrue(terminated.isEmpty());
    }

    // The low-latency keys this decoder hung with, which it runs without, or null.
    private List<String> hungKeys(String decoderName, String mime) {
        Object hung = ((java.util.Map<?, ?>) ReflectionHelpers.getField(renderer, "hungKeys"))
                .get(VendorKeyHangs.key(decoderName, mime));
        return hung == null ? null : ReflectionHelpers.getField(hung, "keys");
    }

    // The first hang and its reset with the same keys, then the second: the setup without them is due.
    private void hangTwice() {
        FailingCodec.released = false;
        assertFalse(fetch());
        recoverOnTheInputThread();
        assertFalse(fetch());
        assertTrue((boolean) ReflectionHelpers.getField(renderer, "restartWithoutVendorKeys"));
    }

    // This many frames since the last hang reset, the given time on; then the latency thread looks.
    private List<String> recordAfter(String decoderName, String mime, int frames, long ms) {
        int base = ReflectionHelpers.getField(renderer, "framesOutAtHangReset");
        ReflectionHelpers.setField(renderer, "numFramesOut", base + frames);
        ShadowSystemClock.advanceBy(Duration.ofMillis(ms));
        ReflectionHelpers.callInstanceMethod(renderer, "recordVendorKeyHang");
        return VendorKeyHangs.recorded(activity.get(), VendorKeyHangs.key(decoderName, mime));
    }

    @Test
    public void theNextStreamStartsThatDecoderWithoutItsVendorKeysAndNoOtherOne() {
        List<String> hung = Arrays.asList("vendor.mtk.vdec.low-latency.mode=1", "operating-rate=32767");
        VendorKeyHangs.record(activity.get(), VendorKeyHangs.key(MTK_HEVC, HEVC), hung);

        renderer = streamWithVendorKeys(MTK_HEVC, HEVC);
        assertEquals(Collections.emptyList(), vendorKeys(ReflectionHelpers.getField(renderer, "configuredFormat")));
        assertEquals(Collections.emptyList(), ReflectionHelpers.getField(renderer, "lowLatencyKeysVendor"));
        assertTrue(log.toString(), log.contains("Decoder " + MTK_HEVC + " gets no vendor low-latency keys: it hung" +
                " with them in an earlier stream (" + String.join(", ", hung) +
                "); a system update tries them again"));
        releaseDecoder(renderer);

        // Another decoder of the same kind keeps them, as does the same name for another format.
        renderer = streamWithVendorKeys("OMX.MTK.VIDEO.DECODER.HEVC", HEVC);
        assertFalse(vendorKeys(ReflectionHelpers.getField(renderer, "configuredFormat")).isEmpty());
        releaseDecoder(renderer);
        renderer = streamWithVendorKeys(MTK_HEVC, "video/av01");
        assertFalse(vendorKeys(ReflectionHelpers.getField(renderer, "configuredFormat")).isEmpty());
        releaseDecoder(renderer);

        // A system update gives them back.
        activity.get().getSharedPreferences(VendorKeyHangs.PREFS, 0).edit()
                .putString(VendorKeyHangs.STAMP, "1|an older build").commit();
        renderer = streamWithVendorKeys(MTK_HEVC, HEVC);
        assertFalse(vendorKeys(ReflectionHelpers.getField(renderer, "configuredFormat")).isEmpty());
        assertNull(VendorKeyHangs.recorded(activity.get(), VendorKeyHangs.key(MTK_HEVC, HEVC)));
    }

    // A stream of this decoder set up by setup's own ladder with the vendor keys on (the setting's
    // default), as a stream starts.
    private MediaCodecDecoderRenderer streamWithVendorKeys(String decoderName, String mime) {
        boolean av1 = "video/av01".equals(mime);
        return streamWithVendorKeys(av1 ? MoonBridge.VIDEO_FORMAT_AV1_MAIN8 : MoonBridge.VIDEO_FORMAT_H265,
                stream -> ReflectionHelpers.setField(stream, av1 ? "av1Decoder" : "hevcDecoder", decoder(decoderName, mime)));
    }

    // A Dolby Vision profile 8 stream on MediaTek's decoder, with its HEVC decoder to fall back to.
    private MediaCodecDecoderRenderer dolbyVisionStreamWithVendorKeys() {
        return streamWithVendorKeys(MoonBridge.VIDEO_FORMAT_H265_MAIN10, stream -> {
            ReflectionHelpers.setField(stream, "announcedHdrFormat", HdrFormatPolicy.DOLBY_VISION_HEVC);
            ReflectionHelpers.setField(stream, "dolbyVisionDecoder", decoder(MTK_DV, HdrFormatPolicy.MIME_DOLBY_VISION));
            ReflectionHelpers.setField(stream, "hevcDecoder", decoder(MTK_HEVC, HEVC));
        });
    }

    // The same on AV1, profile 10.
    private MediaCodecDecoderRenderer dolbyVisionAv1StreamWithVendorKeys() {
        return streamWithVendorKeys(MoonBridge.VIDEO_FORMAT_AV1_MAIN10, stream -> {
            ReflectionHelpers.setField(stream, "announcedHdrFormat", HdrFormatPolicy.DOLBY_VISION_AV1);
            ReflectionHelpers.setField(stream, "dolbyVisionAv1Decoder", decoder(MTK_DV_AV1, HdrFormatPolicy.MIME_DOLBY_VISION));
            ReflectionHelpers.setField(stream, "av1Decoder", decoder("c2.mtk.av1.decoder", AV1));
        });
    }

    private MediaCodecDecoderRenderer streamWithVendorKeys(int videoFormat,
                                                           java.util.function.Consumer<MediaCodecDecoderRenderer> decoders) {
        MediaCodecDecoderRenderer stream = new MediaCodecDecoderRenderer(activity.get(), prefs, crashes::add, 0,
                false, false, "", null);
        ReflectionHelpers.setField(stream, "videoFormat", videoFormat);
        decoders.accept(stream);
        ReflectionHelpers.setField(stream, "initialWidth", 3840);
        ReflectionHelpers.setField(stream, "initialHeight", 2160);
        ReflectionHelpers.setField(stream, "refreshRate", 60);
        ReflectionHelpers.setField(stream, "recoveryBackoff", new DecoderRecoveryBackoff(new long[] {0, 0, 0, 0, 0}));
        // The reset watchdog runs on real time: a test that never lets it expire is not at the mercy of a loaded machine.
        ReflectionHelpers.setField(stream, "hangResetTimeoutMs", 10 * 60_000L);
        assertEquals(0, stream.initializeDecoder(true));
        return stream;
    }

    private static void releaseDecoder(MediaCodecDecoderRenderer stream) {
        MediaCodec decoder = ReflectionHelpers.getField(stream, "videoDecoder");
        decoder.release();
        ReflectionHelpers.setField(stream, "videoDecoder", null);
    }

    private static MediaCodecInfo decoder(String name, String mime) {
        MediaFormat capabilities = MediaFormat.createVideoFormat(mime, 3840, 2160);
        return MediaCodecInfoBuilder.newBuilder().setName(name).setCapabilities(
                CodecCapabilitiesBuilder.newBuilder().setMediaFormat(capabilities)
                        .setProfileLevels(new CodecProfileLevel[0])
                        .setColorFormats(new int[] {CodecCapabilities.COLOR_FormatYUV420Flexible}).build()).build();
    }

    // The vendor keys a configured format carries.
    private static List<String> vendorKeys(MediaFormat format) {
        List<String> keys = new ArrayList<>();
        for (String key : format.getKeys()) {
            if (key.startsWith("vendor.") || key.equals("vdec-lowlatency")) keys.add(key);
        }
        return keys;
    }

    private boolean fetch() {
        return ReflectionHelpers.callInstanceMethod(renderer, "fetchNextInputBuffer");
    }

    // Records the steps of each recovery; a rebuild runs the renderer's own, setup's ladder on a new codec.
    private RealRebuild realRebuild() {
        RealRebuild recovery = new RealRebuild(ReflectionHelpers.getField(renderer, "recoveryCodec"));
        ReflectionHelpers.setField(renderer, "recoveryCodec", recovery);
        return recovery;
    }

    private static final class RealRebuild implements CodecRecoverySteps.Codec {
        final List<String> steps = new CopyOnWriteArrayList<>();
        private final CodecRecoverySteps.Codec real;
        // Runs before the renderer's own rebuild, on the thread running the recovery.
        volatile Runnable beforeRebuild;
        // Thrown by the next configure(), once.
        volatile RuntimeException configureFails;

        RealRebuild(CodecRecoverySteps.Codec real) {
            this.real = real;
        }

        @Override public void stop() { steps.add("stop"); }
        @Override public boolean recreate() { steps.add("recreate"); return true; }
        @Override public void reset() { steps.add("reset"); }
        @Override public void configure() {
            steps.add("configure");
            RuntimeException fails = configureFails;
            configureFails = null;
            if (fails != null) throw fails;
        }
        @Override public void rebuild(boolean codecFailed) {
            steps.add("rebuild");
            Runnable before = beforeRebuild;
            if (before != null) before.run();
            real.rebuild(codecFailed);
        }
        @Override public void escalated() { real.escalated(); }
    }
}
