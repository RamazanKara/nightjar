package com.limelight.binding.video;

import android.app.Activity;
import android.app.Application;
import android.media.MediaCodec;
import android.media.MediaFormat;
import android.os.Handler;
import android.os.Looper;

import com.limelight.preferences.PreferenceConfiguration;

import org.junit.Test;
import org.junit.runner.RunWith;
import org.robolectric.Robolectric;
import org.robolectric.RobolectricTestRunner;
import org.robolectric.android.controller.ActivityController;
import org.robolectric.annotation.Config;
import org.robolectric.annotation.Implementation;
import org.robolectric.annotation.Implements;
import org.robolectric.shadows.ShadowMediaCodec;
import org.robolectric.shadows.ShadowSystemClock;
import org.robolectric.util.ReflectionHelpers;

import java.util.ArrayList;
import java.util.Arrays;
import java.util.Collections;
import java.util.List;
import java.time.Duration;

import static com.limelight.preferences.PreferenceConfiguration.*;
import static org.junit.Assert.*;

@RunWith(RobolectricTestRunner.class)
@Config(sdk = 29, application = Application.class, shadows = MediaCodecFramePacingTest.QueuedCodec.class)
public class MediaCodecFramePacingTest {
    @Test public void exactRateCanArriveBeforeSetupAndChangeWithinTheSameRoundedFps() {
        try (ActivityController<Activity> activity = Robolectric.buildActivity(Activity.class).create()) {
            MediaCodecDecoderRenderer renderer = renderer(activity.get(), FRAME_PACING_BALANCED);
            renderer.setStreamFrameRateMilliHz(59_940);
            assertEquals(59_940, renderer.getStreamFrameRateMilliHz());
            long generation = renderer.takeDecodeTiming(60).generation;
            MediaFormat format = MediaFormat.createVideoFormat("video/avc", 1920, 1080);
            ReflectionHelpers.setField(renderer, "configuredFormat", format);
            renderer.setStreamFrameRateMilliHz(59_950);
            assertEquals(59_950, renderer.getStreamFrameRateMilliHz());
            // The codec's format takes it on the input thread, before its next frame.
            ReflectionHelpers.callInstanceMethod(renderer, "applyStreamChanges");
            assertEquals(60, format.getInteger(MediaFormat.KEY_FRAME_RATE));
            assertEquals(generation + 1, renderer.takeDecodeTiming(60).generation);
            renderer.setStreamFrameRateMilliHz(59_950);
            assertEquals(generation + 1, renderer.takeDecodeTiming(60).generation);
            renderer.setFrameRate(60);
            assertEquals(60_000, renderer.getStreamFrameRateMilliHz());
            ReflectionHelpers.setField(renderer, "stopping", true);
            renderer.setStreamFrameRateMilliHz(119_880);
            assertEquals(60_000, renderer.getStreamFrameRateMilliHz());
        }
    }

    @Test public void smoothModesDropOnlyOldDecodedOutputsUntilTheBacklogIsCurrent() throws Exception {
        for (int mode : new int[] {FRAME_PACING_CAP_FPS, FRAME_PACING_MAX_SMOOTHNESS}) {
            Result result = runQueue(mode, new long[] {120, 100, 1, 0}, false, false);
            assertEquals(Arrays.asList(0, 1), result.dropped);
            assertEquals(Collections.singletonList(2), result.rendered);
            assertEquals(3, result.dequeues);
        }
    }

    @Test public void normalSmoothFramesArePresentedInOrderWithoutDraining() throws Exception {
        Result result = runQueue(FRAME_PACING_MAX_SMOOTHNESS, new long[] {1, 0}, false, false);
        assertTrue(result.dropped.isEmpty());
        assertEquals(Collections.singletonList(0), result.rendered);
        assertEquals(1, result.dequeues);
    }

    @Test public void smoothModesDrainPersistentDebtBelowTheOldFiftyMillisecondThreshold() throws Exception {
        for (int mode : new int[] {FRAME_PACING_CAP_FPS, FRAME_PACING_MAX_SMOOTHNESS}) {
            Result result = runQueue(mode, new long[] {42, 28, 8}, false, false);
            assertEquals(Arrays.asList(0, 1), result.dropped);
            assertEquals(Collections.singletonList(2), result.rendered);
        }
    }

    @Test public void smoothModesKeepOneFrameOfJitterBufferAndRetainASparseLastFrame() throws Exception {
        for (int mode : new int[] {FRAME_PACING_CAP_FPS, FRAME_PACING_MAX_SMOOTHNESS}) {
            Result healthy = runQueue(mode, new long[] {8, 0}, false, false);
            assertTrue(healthy.dropped.isEmpty());
            assertEquals(Collections.singletonList(0), healthy.rendered);
            Result sparse = runQueue(mode, new long[] {28}, false, false);
            assertTrue(sparse.dropped.isEmpty());
            assertEquals(Collections.singletonList(0), sparse.rendered);
        }
    }

    @Test @Config(sdk = 30)
    public void lowestLatencySkipsTheFractionalHoldUnlessTheHostLocksThePhase() {
        long vsync = 1_000_000_000L;
        long interval = 8_333_333L;
        long release = vsync + 2 * interval + 1_000_000L;
        try (ActivityController<Activity> activity = Robolectric.buildActivity(Activity.class).create()) {
            MediaCodecDecoderRenderer renderer = renderer(activity.get(), FRAME_PACING_MIN_LATENCY);
            PreferenceConfiguration prefs = ReflectionHelpers.getField(renderer, "prefs");
            prefs.fractionalVsync = true;
            renderer.setStreamFrameRateMilliHz(60_000);
            ReflectionHelpers.setField(renderer, "outputHasArrSupport", false);
            ReflectionHelpers.setField(renderer, "vsyncTimeNs", vsync);
            ReflectionHelpers.setField(renderer, "vsyncIntervalNs", interval);
            ReflectionHelpers.setField(renderer, "vsyncPresentationDeadlineNs", 2_000_000L);
            int refreshes = ReflectionHelpers.callInstanceMethod(renderer, "heldRefreshes");
            assertEquals("60 fps on a 90 Hz screen would hold two refreshes", 2, refreshes);
            long display = ReflectionHelpers.callInstanceMethod(renderer, "heldDisplayNs",
                    ReflectionHelpers.ClassParameter.from(long.class, release));
            assertEquals("lowest latency without the host's phase lock waits for nothing",
                    release, display);
            // A host that locks the phase keeps the hold.
            ReflectionHelpers.setField(renderer, "hostPhaseLock", true);
            long held = ReflectionHelpers.callInstanceMethod(renderer, "heldDisplayNs",
                    ReflectionHelpers.ClassParameter.from(long.class, release));
            assertTrue("held for its turn: " + held, held > release);
        }
    }

    @Test @Config(sdk = 30)
    public void codecCallbackDeliveryDelayIsRecordedSeparatelyFromItsRenderTimestamp() throws Exception {
        try (ActivityController<Activity> activity = Robolectric.buildActivity(Activity.class).create()) {
            ShadowSystemClock.advanceBy(Duration.ofSeconds(2));
            MediaCodecDecoderRenderer renderer = renderer(activity.get(), FRAME_PACING_MIN_LATENCY);
            FrameLatencyStats stats = ReflectionHelpers.getField(renderer, "frameLatencyStats");
            MediaCodec codec = MediaCodec.createDecoderByType("video/avc");
            try {
                long now = System.nanoTime();
                stats.onDecoderInput(1, 1, now - 100_000_000, now - 100_000_000, now - 90_000_000, (char) 0);
                stats.onDecoderQueued(1, now - 90_000_000);
                stats.onDecoderOutput(0, 1, now - 80_000_000);
                stats.onOutputReleased(0, now - 79_000_000, true, true);
                ReflectionHelpers.setField(renderer, "videoDecoder", codec);
                ReflectionHelpers.setField(renderer, "latencyHandler", new Handler(Looper.getMainLooper()));
                QueuedCodec.renderedListener = null;
                ReflectionHelpers.callInstanceMethod(renderer, "setFrameRenderedListener");
                assertNotNull(QueuedCodec.renderedListener);
                long beforeCallbackNs = System.nanoTime();
                QueuedCodec.renderedListener.onFrameRendered(codec, 1, now - 70_000_000);
                long afterCallbackNs = System.nanoTime();
                assertEquals(10, stats.summarize()[2][1], 0.00001);
                java.io.StringWriter csv = new java.io.StringWriter();
                stats.writeCsv(csv);
                String[] fields = csv.toString().trim().split(",", -1);
                assertEquals(Long.toString(now - 70_000_000), fields[5]);
                long callbackNs = Long.parseLong(fields[30]);
                assertTrue(callbackNs >= beforeCallbackNs && callbackNs <= afterCallbackNs);
                assertEquals((callbackNs - (now - 70_000_000)) / 1_000_000.0,
                        Double.parseDouble(fields[31]), 0.000001);
            } finally {
                renderer.stop();
                codec.release();
            }
        }
    }

    @Test @Config(sdk = 30)
    public void echoedCodecCallbacksArmQueueRecoveryWithoutCountingAsShown() throws Exception {
        try (ActivityController<Activity> activity = Robolectric.buildActivity(Activity.class).create()) {
            ShadowSystemClock.advanceBy(Duration.ofSeconds(2));
            MediaCodecDecoderRenderer r = renderer(activity.get(), FRAME_PACING_BALANCED);
            r.setStreamFrameRateMilliHz(60_000);
            r.activeDecoderName = "c2.vendor.avc.decoder";
            r.vsyncIntervalNs = 16_666_667L;
            r.hostPhaseLock = true;
            ReflectionHelpers.setField(r, "outputVsyncAvailable", true);
            assertFalse(r.vsyncPacer.balancedPacesOnVsync());
            QueuedCodec.renderer = r;
            QueuedCodec.agesMs = new long[0];
            QueuedCodec.result = new Result();
            MediaCodec codec = MediaCodec.createDecoderByType("video/avc");
            try {
                r.videoDecoder = codec;
                r.latencyHandler = new Handler(Looper.getMainLooper());
                QueuedCodec.renderedListener = null;
                ReflectionHelpers.callInstanceMethod(r, "setFrameRenderedListener");
                FrameLatencyStats stats = r.frameLatencyStats;
                long now = System.nanoTime();
                for (int i = 1; i <= 3; i++) {
                    long t = now - (4 - i) * 16_666_667L;
                    stats.onDecoderInput(i, i, t - 3, t - 2, t - 1, (char) 0);
                    stats.onDecoderOutput(0, i, t);
                    stats.onOutputHandedOff(0, t, t, true);
                    QueuedCodec.renderedListener.onFrameRendered(codec, i, t);
                }
                assertFalse(stats.displayTimesUsable());
                assertEquals(-1, stats.getFrameRates(now)[FrameLatencyStats.PRESENTED_STAGE], 0);
                assertTrue(r.framePresenter.cadenceGuard.hasValidatedDisplayCallbacks());
                assertFalse(r.debt.watchesDisplay());
                r.testClockNs = now;
                stats.onDecoderInput(4, 4, now - 3, now - 2, now - 1, (char) 0);
                MediaCodec.BufferInfo info = new MediaCodec.BufferInfo();
                info.presentationTimeUs = 4;
                r.framePresenter.handleDecodedOutput(0, now, info, now);
                assertTrue(r.debt.watchesDisplay());
            } finally {
                r.stop();
                codec.release();
            }
        }
    }

    @Test public void oldLastFrameIsRetainedWhenNoReplacementExists() throws Exception {
        Result result = runQueue(FRAME_PACING_CAP_FPS, new long[] {120}, false, false);
        assertTrue(result.dropped.isEmpty());
        assertEquals(Collections.singletonList(0), result.rendered);
        assertEquals(2, result.dequeues);
    }

    @Test public void formatChangeDuringCatchupStillReachesTheRenderer() throws Exception {
        Result result = runQueue(FRAME_PACING_MAX_SMOOTHNESS, new long[] {120}, true, false);
        assertTrue(result.formatRead);
        assertTrue(result.dropped.isEmpty());
        assertEquals(Collections.singletonList(0), result.rendered);
    }

    @Test public void continuouslyStaleOutputCannotStarveStopAndRecoveryChecks() throws Exception {
        long[] ages = new long[100];
        Arrays.fill(ages, 120);
        Result result = runQueue(FRAME_PACING_MAX_SMOOTHNESS, ages, false, false);
        assertEquals(FramePacingPolicy.MAX_OUTPUT_DRAIN, result.dropped.size());
        assertEquals(Collections.singletonList(FramePacingPolicy.MAX_OUTPUT_DRAIN), result.rendered);
        assertEquals(FramePacingPolicy.MAX_OUTPUT_DRAIN + 1, result.dequeues);
    }

    @Test public void aRenderedOutputCountsDisplayWaitAndClientLatencyAtTheHandOff() throws Exception {
        for (int mode : new int[] {FRAME_PACING_MIN_LATENCY, FRAME_PACING_CAP_FPS, FRAME_PACING_MAX_SMOOTHNESS}) {
            Result result = runQueue(mode, new long[] {1}, false, false);
            assertEquals(Collections.singletonList(0), result.rendered);
            // Counted when the renderer released the frame, not when a render callback came.
            double[][] summary = QueuedCodec.stats.summarize();
            assertEquals(1, summary[2][0], 0);
            assertEquals(1, summary[3][0], 0);
            assertEquals(0, summary[FrameLatencyStats.SCREEN_STAGE][0], 0);
            assertTrue("display wait " + summary[2][1], summary[2][1] < 50);
            // Received 1 ms before its output, then released: client latency covers both.
            assertTrue("client latency " + summary[3][1], summary[3][1] >= summary[2][1] + 0.9);
        }
    }

    @Test public void stopDuringCatchupLeavesNoDequeuedOutputUnreleased() throws Exception {
        Result result = runQueue(FRAME_PACING_MAX_SMOOTHNESS, new long[] {120, 100, 80}, false, true);
        assertEquals(Collections.singletonList(0), result.dropped);
        assertEquals(Collections.singletonList(1), result.rendered);
        assertEquals(2, result.dequeues);
    }

    @Test public void cadenceGuardStandsAsideForVrrAndArrOnMismatchedRefresh() throws Exception {
        // Control: fixed 144 Hz refresh with 60 fps stream triggers mismatched-refresh trimming.
        int fixedTrims = runCadenceGuardResidencyCase(false, false);
        assertEquals("fixed mismatched refresh should trim sustained residency debt", 1, fixedTrims);

        // VRR on stands aside from mismatched-refresh residency trimming.
        int vrrTrims = runCadenceGuardResidencyCase(true, false);
        assertEquals("VRR must skip mismatched-refresh cadence trimming", 0, vrrTrims);

        // VRR off on an Android 16 ARR panel pins a fixed display mode (nightjar#382): trims like fixed refresh.
        int arrVrrOffTrims = runCadenceGuardResidencyCase(false, true);
        assertEquals("ARR panel with VRR off uses fixed timing and should trim sustained residency debt", 1, arrVrrOffTrims);

        // Active Android 16 ARR (VRR on + ARR panel) stands aside from mismatched-refresh residency trimming.
        int arrVrrOnTrims = runCadenceGuardResidencyCase(true, true);
        assertEquals("active ARR with VRR on must skip mismatched-refresh cadence trimming", 0, arrVrrOnTrims);
    }

    private static int runCadenceGuardResidencyCase(boolean vrr, boolean arrSupported) throws Exception {
        try (ActivityController<Activity> activity = Robolectric.buildActivity(Activity.class).create()) {
            ShadowSystemClock.advanceBy(Duration.ofSeconds(2));
            MediaCodecDecoderRenderer renderer = renderer(activity.get(), FRAME_PACING_MAX_SMOOTHNESS);
            renderer.prefs.vrr = vrr;
            renderer.setStreamFrameRateMilliHz(60_000);
            synchronized (renderer.vsyncMonitor) {
                renderer.vsyncIntervalNs = 6_944_444L; // 144 Hz (mismatched with 60 fps)
                renderer.outputHasArrSupport = arrSupported;
            }
            renderer.framePresenter.cadenceGuard.onStreamOrDisplayCadence(60_000, 6_944_444L);
            renderer.framePresenter.cadenceGuard.consumePendingFlush();

            Result result = new Result();
            QueuedCodec.renderer = renderer;
            QueuedCodec.stats = renderer.frameLatencyStats;
            QueuedCodec.agesMs = new long[0];
            QueuedCodec.formatChange = false;
            QueuedCodec.stopOnDrop = false;
            QueuedCodec.result = result;
            MediaCodec codec = MediaCodec.createDecoderByType("video/avc");
            try {
                ReflectionHelpers.setField(renderer, "videoDecoder", codec);
                long clockNs = 10_000_000_000L;
                MediaCodec.BufferInfo info = new MediaCodec.BufferInfo();
                // 1 baseline frame (8 ms) followed by SUSTAINED_RESIDENCY_FRAMES over-budget frames (38 ms).
                int totalFrames = PacingCadenceGuard.SUSTAINED_RESIDENCY_FRAMES + 1;
                for (int i = 0; i < totalFrames; i++) {
                    clockNs += 16_666_667L;
                    renderer.testClockNs = clockNs;
                    ReflectionHelpers.setField(renderer, "stopping", false);
                    long residencyNs = (i == 0 ? 8L : 38L) * 1_000_000L;
                    long enqueueNs = clockNs - residencyNs;
                    long ptsUs = i + 1;
                    renderer.frameLatencyStats.onDecoderInput(i + 1, ptsUs, enqueueNs, enqueueNs, enqueueNs, (char) 0);
                    renderer.frameLatencyStats.onDecoderOutput(i, ptsUs, clockNs);
                    renderer.numFramesIn = i + 2; // framesBehind >= 1
                    renderer.numFramesOut = i + 1;
                    info.presentationTimeUs = ptsUs;
                    renderer.framePresenter.releaseNewestOutput(i, ptsUs, info, clockNs);
                }
                if (vrr) {
                    assertTrue("adaptive refresh must not drop frames via cadence_residency", result.dropped.isEmpty());
                } else {
                    assertEquals("fixed mismatched refresh should drop exactly one frame", 1, result.dropped.size());
                }
                return renderer.framePresenter.cadenceGuard.totalTrims();
            } finally {
                renderer.stop();
                codec.release();
            }
        }
    }

    @Test public void balancedOnVsyncConsumesPendingCadenceFlush() throws Exception {
        try (ActivityController<Activity> activity = Robolectric.buildActivity(Activity.class).create()) {
            ShadowSystemClock.advanceBy(Duration.ofSeconds(2));
            MediaCodecDecoderRenderer renderer = renderer(activity.get(), FRAME_PACING_BALANCED);
            renderer.setStreamFrameRateMilliHz(60_000);
            synchronized (renderer.vsyncMonitor) {
                ReflectionHelpers.setField(renderer, "outputVsyncAvailable", true);
                renderer.vsyncIntervalNs = 8_333_333L; // 120 Hz -> balancedPacesOnVsync() == true
            }
            assertTrue("precondition: Balanced routes through on-vsync queue", renderer.vsyncPacer.balancedPacesOnVsync());

            Result result = new Result();
            QueuedCodec.renderer = renderer;
            QueuedCodec.stats = renderer.frameLatencyStats;
            QueuedCodec.agesMs = new long[0];
            QueuedCodec.formatChange = false;
            QueuedCodec.stopOnDrop = false;
            QueuedCodec.result = result;
            MediaCodec codec = MediaCodec.createDecoderByType("video/avc");
            try {
                ReflectionHelpers.setField(renderer, "videoDecoder", codec);
                long clockNs = 10_000_000_000L;
                renderer.testClockNs = clockNs;
                renderer.frameLatencyStats.onDecoderInput(1, 1, clockNs - 5_000_000L,
                        clockNs - 5_000_000L, clockNs - 5_000_000L, (char) 0);
                renderer.framePresenter.cadenceGuard.onReconnect();

                MediaCodec.BufferInfo info = new MediaCodec.BufferInfo();
                info.presentationTimeUs = 1;
                renderer.framePresenter.handleDecodedOutput(0, clockNs, info, clockNs);

                assertEquals("Balanced on-vsync path must have been taken", 1, renderer.balancedOnVsync);
                assertFalse("pending cadence flush must be consumed before Balanced on-vsync branch",
                        renderer.framePresenter.cadenceGuard.consumePendingFlush());
            } finally {
                renderer.stop();
                codec.release();
            }
        }
    }

    private static MediaCodecDecoderRenderer renderer(Activity activity, int mode) {
        ReflectionHelpers.setStaticField(MediaCodecHelper.class, "initialized", true);
        PreferenceConfiguration prefs = new PreferenceConfiguration();
        prefs.videoFormat = PreferenceConfiguration.FormatOption.AUTO;
        prefs.framePacing = mode;
        return new MediaCodecDecoderRenderer(activity, prefs, null, 0, false, false, "", null);
    }

    @Test public void burstSkipsTwoAlreadyDecodedPicturesBeforeTheSurfaceOrVulkanHandoff() throws Exception {
        for (boolean vulkan : new boolean[]{false, true}) {
            Result result = runQueue(FRAME_PACING_MIN_LATENCY, new long[]{2, 1, 0}, true, false, vulkan);
            assertEquals(Arrays.asList(0, 1), result.dropped);
            assertEquals(Collections.singletonList(2), result.rendered);
            assertEquals(3, result.outputs);
            assertTrue(result.formatRead);
            assertEquals("Vulkan keeps the decoder PTS, direct output is due now",
                    vulkan ? 0L : QueuedCodec.clockNs, result.timestampNs);
        }
    }

    @Test public void aLoneLatencyOutputNeedsNoSecondCodecCallEvenAfterAReset() throws Exception {
        for (boolean vulkan : new boolean[]{false, true}) {
            for (int base : new int[]{0, 3}) {
                Result single = runQueue(FRAME_PACING_MIN_LATENCY, new long[]{0}, false, false, vulkan, base);
                assertEquals(1, single.dequeues);
                assertEquals(Collections.singletonList(0), single.rendered);
            }
        }
    }

    @Test public void vulkanLeavesPacedOutputsAlone() throws Exception {
        for (int mode : new int[]{FRAME_PACING_BALANCED, FRAME_PACING_CAP_FPS, FRAME_PACING_MAX_SMOOTHNESS}) {
            Result paced = runQueue(mode, new long[]{2, 1, 0}, false, false, true);
            assertEquals(1, paced.dequeues);
            assertTrue(paced.dropped.isEmpty());
            assertEquals(Collections.singletonList(0), paced.rendered);
        }
    }

    private static Result runQueue(int mode, long[] agesMs, boolean formatChange, boolean stopOnDrop) throws Exception {
        return runQueue(mode, agesMs, formatChange, stopOnDrop, false);
    }

    private static Result runQueue(int mode, long[] agesMs, boolean formatChange, boolean stopOnDrop,
                                   boolean vulkan) throws Exception {
        return runQueue(mode, agesMs, formatChange, stopOnDrop, vulkan, 0);
    }

    private static Result runQueue(int mode, long[] agesMs, boolean formatChange, boolean stopOnDrop,
                                   boolean vulkan, int base) throws Exception {
        try (ActivityController<Activity> activity = Robolectric.buildActivity(Activity.class).create()) {
            ShadowSystemClock.advanceBy(Duration.ofSeconds(2));
            MediaCodecDecoderRenderer renderer = renderer(activity.get(), mode);
            renderer.setStreamFrameRateMilliHz(60_000);
            // The output path reads one pinned instant (nowNs/elapsedNs), and each frame's age is
            // counted back from it, so a slow scheduler never ages a frame or cuts a drain short.
            long clockNs = System.nanoTime();
            renderer.testClockNs = clockNs;
            renderer.decoderDepthBase = base;
            renderer.numFramesIn = base + agesMs.length;
            if (vulkan) renderer.vulkanRenderer = new VulkanRendererBridge(0);
            Result result = new Result();
            QueuedCodec.clockNs = clockNs;
            QueuedCodec.renderer = renderer;
            QueuedCodec.stats = ReflectionHelpers.getField(renderer, "frameLatencyStats");
            QueuedCodec.agesMs = agesMs;
            QueuedCodec.formatChange = formatChange;
            QueuedCodec.stopOnDrop = stopOnDrop;
            QueuedCodec.result = result;
            MediaCodec codec = MediaCodec.createDecoderByType("video/avc");
            try {
                ReflectionHelpers.setField(renderer, "videoDecoder", codec);
                ReflectionHelpers.callInstanceMethod(renderer, "startRendererThread");
                Thread thread = ReflectionHelpers.getField(renderer, "rendererThread");
                thread.join(5000);
                assertFalse("Renderer did not finish its output turn", thread.isAlive());
                result.outputs = renderer.numFramesOut;
                return result;
            } finally {
                renderer.stop();
                codec.release();
            }
        }
    }

    private static final class Result {
        final List<Integer> dropped = new ArrayList<>();
        final List<Integer> rendered = new ArrayList<>();
        int dequeues;
        int outputs;
        long timestampNs;
        boolean formatRead;
    }

    @Implements(MediaCodec.class)
    public static class QueuedCodec extends ShadowMediaCodec {
        static MediaCodec.OnFrameRenderedListener renderedListener;
        static MediaCodecDecoderRenderer renderer;
        static FrameLatencyStats stats;
        static long[] agesMs;
        // The renderer's pinned clock (testClockNs) that the ages count back from.
        static long clockNs;
        static boolean formatChange;
        static boolean stopOnDrop;
        static Result result;

        @Implementation public void setOnFrameRenderedListener(MediaCodec.OnFrameRenderedListener listener, Handler handler) {
            renderedListener = listener;
        }

        @Implementation public int dequeueOutputBuffer(MediaCodec.BufferInfo info, long timeoutUs) {
            int index = result.dequeues++;
            if (index >= agesMs.length) {
                return formatChange ? MediaCodec.INFO_OUTPUT_FORMAT_CHANGED : MediaCodec.INFO_TRY_AGAIN_LATER;
            }
            long enqueue = clockNs - agesMs[index] * 1_000_000L;
            info.presentationTimeUs = index + 1;
            stats.onDecoderInput(index + 1, info.presentationTimeUs, enqueue, enqueue, enqueue, (char) 0);
            return index;
        }

        @Implementation public MediaFormat getOutputFormat() {
            result.formatRead = true;
            return MediaFormat.createVideoFormat("video/avc", 1920, 1080);
        }

        @Implementation public void releaseOutputBuffer(int index, boolean render) {
            if (render) {
                result.rendered.add(index);
                ReflectionHelpers.setField(renderer, "stopping", true);
                return;
            }
            result.dropped.add(index);
            if (stopOnDrop) ReflectionHelpers.setField(renderer, "stopping", true);
        }

        @Implementation public void releaseOutputBuffer(int index, long timestampNs) {
            result.timestampNs = timestampNs;
            result.rendered.add(index);
            ReflectionHelpers.setField(renderer, "stopping", true);
        }
    }
}
