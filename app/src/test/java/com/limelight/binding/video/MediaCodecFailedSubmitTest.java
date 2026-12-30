/** Exercises MediaCodec input failures and output stalls with a controllable decoder. */
package com.limelight.binding.video;

import android.app.Activity;
import android.app.Application;
import android.graphics.SurfaceTexture;
import android.media.MediaCodec;
import android.media.MediaCodecInfo;
import android.media.MediaCrypto;
import android.media.MediaFormat;
import android.view.Surface;

import com.limelight.LimeLog;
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
import org.robolectric.annotation.Implementation;
import org.robolectric.annotation.Implements;
import org.robolectric.shadows.MediaCodecInfoBuilder;
import org.robolectric.shadows.ShadowMediaCodec;
import org.robolectric.shadows.ShadowSystemClock;
import org.robolectric.util.ReflectionHelpers;
import org.robolectric.util.ReflectionHelpers.ClassParameter;

import java.io.StringWriter;
import java.nio.ByteBuffer;
import java.time.Duration;
import java.util.ArrayDeque;
import java.util.ArrayList;
import java.util.Arrays;
import java.util.List;

import static org.junit.Assert.assertEquals;
import static org.junit.Assert.assertFalse;
import static org.junit.Assert.assertNotNull;
import static org.junit.Assert.assertTrue;

/**
 * Decoder queue accounting when a codec refuses input or silently discards accepted pictures.
 */
@RunWith(RobolectricTestRunner.class)
@Config(sdk = 34, application = Application.class,
        shadows = {MediaCodecFailedSubmitTest.RefusingCodec.class, com.limelight.PcViewLifecycleTest.NoNativeMoonBridge.class},
        instrumentedPackages = "com.limelight.nvstream.jni")
public class MediaCodecFailedSubmitTest {
    /** Takes buffers, but refuses the next one with a transient error when told to. */
    @Implements(MediaCodec.class)
    public static class RefusingCodec extends ShadowMediaCodec {
        // Frames taken, without parameter-set buffers.
        static int queued;
        static boolean refuseNext;
        static boolean refuseNextPrefetch;
        static boolean failDequeue;
        static boolean outputInline;
        static MediaCodecDecoderRenderer renderer;
        // numFramesIn as each frame reached queueInputBuffer.
        static final List<Integer> countedAtQueue = new ArrayList<>();

        @Implementation public void configure(MediaFormat format, Surface surface, MediaCrypto crypto, int flags) {}
        @Implementation public void start() {}
        @Implementation public int dequeueInputBuffer(long timeoutUs) {
            if (failDequeue) {
                failDequeue = false;
                throw busy();
            }
            return 0;
        }
        @Implementation public ByteBuffer getInputBuffer(int index) {
            return ByteBuffer.allocate(4096);
        }
        @Implementation public int dequeueOutputBuffer(MediaCodec.BufferInfo info, long timeoutUs) {
            return MediaCodec.INFO_TRY_AGAIN_LATER;
        }
        @Implementation public void releaseOutputBuffer(int index, boolean render) {}
        @Implementation public void releaseOutputBuffer(int index, long timeNs) {}
        @Implementation public MediaCodecInfo getCodecInfo() {
            return null;
        }
        private static MediaCodec.CodecException busy() {
            int transientAction = ReflectionHelpers.getStaticField(MediaCodec.CodecException.class, "ACTION_TRANSIENT");
            return ReflectionHelpers.callConstructor(MediaCodec.CodecException.class,
                    ClassParameter.from(int.class, 0), ClassParameter.from(int.class, transientAction),
                    ClassParameter.from(String.class, "busy"));
        }

        @Implementation public void queueInputBuffer(int index, int offset, int size, long timeUs, int flags) {
            // An IDR's parameter sets go first in their own buffer; only frames count here.
            if ((flags & MediaCodec.BUFFER_FLAG_CODEC_CONFIG) != 0) return;
            if (renderer != null) countedAtQueue.add(ReflectionHelpers.getField(renderer, "numFramesIn"));
            if (refuseNext) {
                refuseNext = false;
                // ACTION_TRANSIENT: the renderer keeps the buffer and asks for an IDR, no recovery
                // (a recovery would wait for a renderer thread this test has not started).
                throw busy();
            }
            queued++;
            if (refuseNextPrefetch) {
                refuseNextPrefetch = false;
                failDequeue = true;
            }
            if (outputInline) output(timeUs);
        }
    }

    private ActivityController<Activity> activity;
    private SurfaceTexture texture;
    private Surface surface;
    private MediaCodecDecoderRenderer renderer;
    private int frame;

    @Before
    public void setUp() {
        ReflectionHelpers.setStaticField(MediaCodecHelper.class, "initialized", true);
        RefusingCodec.queued = 0;
        RefusingCodec.refuseNext = false;
        RefusingCodec.refuseNextPrefetch = false;
        RefusingCodec.failDequeue = false;
        RefusingCodec.outputInline = false;
        RefusingCodec.renderer = null;
        RefusingCodec.countedAtQueue.clear();
        activity = Robolectric.buildActivity(Activity.class).create();
        texture = new SurfaceTexture(0);
        surface = new Surface(texture);
        frame = 0;

        PreferenceConfiguration prefs = new PreferenceConfiguration();
        prefs.videoFormat = PreferenceConfiguration.FormatOption.FORCE_HEVC;
        renderer = new MediaCodecDecoderRenderer(activity.get(), prefs, null, 0, false, false, "", null);
        ReflectionHelpers.setField(renderer, "streamFrameRateMilliHz", 60_000);
        ReflectionHelpers.setField(renderer, "renderTarget", surface);
        ReflectionHelpers.setField(renderer, "videoFormat", MoonBridge.VIDEO_FORMAT_H265);
        MediaCodecInfo info = MediaCodecInfoBuilder.newBuilder().setName("c2.qti.hevc.decoder").build();
        ReflectionHelpers.callInstanceMethod(renderer, "tryConfigureDecoder",
                ClassParameter.from(MediaCodecInfo.class, info),
                ClassParameter.from(MediaFormat.class, MediaFormat.createVideoFormat("video/hevc", 1920, 1080)),
                ClassParameter.from(boolean.class, true));
        RefusingCodec.renderer = renderer;
    }

    @After
    public void tearDown() {
        RefusingCodec.renderer = null;
        surface.release();
        texture.release();
        activity.close();
    }

    private int submit(int frameType) {
        frame++;
        return renderer.submitDecodeUnit(new byte[64], 64, MoonBridge.BUFFER_TYPE_PICDATA, frame, frameType, (char) 0,
                frame * 16_000L, frame * 16_000L, frame * 16_000_000L, frame * 16_000L);
    }

    private int depth() {
        int in = ReflectionHelpers.getField(renderer, "numFramesIn");
        int out = ReflectionHelpers.getField(renderer, "numFramesOut");
        int base = ReflectionHelpers.getField(renderer, "decoderDepthBase");
        return DecoderQueuePolicy.depth(in, out, base);
    }

    private static void output(long ptsUs) {
        MediaCodec.BufferInfo info = new MediaCodec.BufferInfo();
        info.presentationTimeUs = ptsUs;
        long nowNs = System.nanoTime();
        RefusingCodec.renderer.framePresenter.handleDecodedOutput(0, nowNs, info, nowNs);
    }

    private int nextPicture() {
        ShadowSystemClock.advanceBy(Duration.ofMillis(17));
        return submit(MoonBridge.FRAME_TYPE_PFRAME);
    }

    private void feedStalledDecoder() {
        for (int i = 0; i < 15; i++) {
            // The synchronous output poll times out after 50 ms.
            if (i == 3) renderer.recovery.onOutputPollTimeout();
            assertEquals("a short delay is not a stall", MoonBridge.DR_OK, nextPicture());
        }
    }

    private void playUntilStalled() {
        assertEquals(MoonBridge.DR_OK, submit(MoonBridge.FRAME_TYPE_IDR));
        output(renderer.decodeLoop.lastTimestampUs);
        feedStalledDecoder();
        assertEquals("60 fps with no decoder output (#291)", MoonBridge.DR_NEED_IDR, nextPicture());
    }

    private void repeatShortRecovery(int extraPictures) {
        playUntilStalled();
        assertEquals(MoonBridge.DR_OK, submit(MoonBridge.FRAME_TYPE_IDR));
        output(renderer.decodeLoop.lastTimestampUs);
        for (int i = 0; i < extraPictures; i++) {
            assertEquals(MoonBridge.DR_OK, nextPicture());
            output(renderer.decodeLoop.lastTimestampUs);
        }
        feedStalledDecoder();
        assertEquals(MoonBridge.DR_NEED_IDR, nextPicture());
        assertEquals(MoonBridge.DR_OK, submit(MoonBridge.FRAME_TYPE_IDR));
        output(renderer.decodeLoop.lastTimestampUs);
        feedStalledDecoder();
    }

    @Test
    public void repeatedRecoveryKeyframesLetTheDecoderFillPastFifteenPictures() {
        repeatShortRecovery(0);
        assertEquals("let the sixteenth picture through (#483)", MoonBridge.DR_OK, nextPicture());
        output(renderer.decodeLoop.lastTimestampUs);
        for (int i = 0; i < 15; i++) {
            assertEquals(MoonBridge.DR_OK, nextPicture());
            output(renderer.decodeLoop.lastTimestampUs);
        }
        feedStalledDecoder();
        assertEquals("normal playback restores fast recovery", MoonBridge.DR_NEED_IDR, nextPicture());
    }

    @Test
    public void aShortBurstBetweenRepairsExtendsButDoesNotDisableStallRecovery() {
        repeatShortRecovery(3);
        feedStalledDecoder();
        assertEquals("still silent after 510 ms", MoonBridge.DR_NEED_IDR, nextPicture());
    }

    // A decoder shows the first picture, then holds N pictures before streaming normally.
    // Interrupting that fill releases just one picture and starts the wait all over again.
    private void playWithHeldPictures(int held, int intervalMs, boolean returnsIdr, int expectedRequests) {
        assertEquals(MoonBridge.DR_OK, submit(MoonBridge.FRAME_TYPE_IDR));
        output(renderer.decodeLoop.lastTimestampUs);
        ArrayDeque<Long> pending = new ArrayDeque<>();
        int requests = 0;
        int continuous = 0;
        for (int i = 0; i < 80; i++) {
            ShadowSystemClock.advanceBy(Duration.ofMillis(intervalMs));
            if (continuous == 0 && pending.size() * intervalMs >= 50) renderer.recovery.onOutputPollTimeout();
            int result = submit(MoonBridge.FRAME_TYPE_PFRAME);
            if (result == MoonBridge.DR_NEED_IDR) {
                requests++;
                continuous = 0;
                ShadowSystemClock.advanceBy(Duration.ofMillis(intervalMs));
                assertEquals(MoonBridge.DR_OK, submit(MoonBridge.FRAME_TYPE_IDR));
                output(returnsIdr ? renderer.decodeLoop.lastTimestampUs : pending.getLast());
                pending.clear();
            } else {
                assertEquals(MoonBridge.DR_OK, result);
                pending.addLast(renderer.decodeLoop.lastTimestampUs);
                if (pending.size() > held) {
                    output(pending.removeFirst());
                    continuous++;
                }
            }
        }
        assertEquals("requests during refill", expectedRequests, requests);
        assertTrue("decoder reached steady output", continuous >= 12);
        feedStalledDecoder();
        assertEquals("a new stall still recovers promptly", MoonBridge.DR_NEED_IDR, nextPicture());
    }

    @Test
    public void repeatedRepairsThatReleaseAnOlderPictureLetTheDecoderFill() {
        playWithHeldPictures(16, 17, false, 2);
    }

    @Test
    public void repeatedRepairsAllowEnoughPicturesEvenWhenTheStreamSlowsDown() {
        playWithHeldPictures(16, 34, true, 2);
    }

    @Test
    public void ordinaryDecoderBufferingDoesNotRequestARepair() {
        playWithHeldPictures(6, 17, true, 0);
    }

    @Test
    public void aReconnectDoesNotInheritTheLongerStallWindow() {
        repeatShortRecovery(0);
        renderer.decodeLoop.resetForSetup();
        playUntilStalled();
    }

    @Test
    public void syncPresenterMustPollAgainBeforeSilenceImpliesAStalledDecoder() {
        assertEquals(MoonBridge.DR_OK, submit(MoonBridge.FRAME_TYPE_IDR));
        output(renderer.decodeLoop.lastTimestampUs);
        renderer.recovery.onOutputPollTimeout();
        assertEquals(MoonBridge.DR_OK, nextPicture());
        output(renderer.decodeLoop.lastTimestampUs);
        // No subsequent dequeue while the renderer is still releasing the previous picture.
        for (int i = 0; i < 20; i++) {
            assertEquals("a blocked presenter must not force a keyframe", MoonBridge.DR_OK, nextPicture());
        }
        assertFalse(renderer.recovery.awaitingStallKeyframe());
        renderer.recovery.onOutputProgressTick();
        for (int i = 0; i < 2; i++) {
            assertEquals(MoonBridge.DR_OK, nextPicture());
            renderer.recovery.onOutputProgressTick();
        }
        assertEquals("the original watchdog still covers a stuck renderer", MoonBridge.DR_NEED_IDR, nextPicture());
    }

    @Test
    public void aPlayingDecoderThatKeepsTakingPicturesRequestsOneKeyframeBeforeTheNextStatsTick() throws Exception {
        playUntilStalled();
        frame += 3; // The depacketizer discards P-frames until the requested IDR arrives.
        assertEquals(MoonBridge.DR_OK, submit(MoonBridge.FRAME_TYPE_IDR));
        assertEquals(0, renderer.activeWindowVideoStats.framesLost);
        long repair = renderer.decodeLoop.lastTimestampUs;
        // A keyframe accepted without output must not start a storm of requests.
        renderer.recovery.onOutputProgressTick();
        for (int i = 0; i < 25; i++) {
            assertEquals(MoonBridge.DR_OK, nextPicture());
            if (i == 9 || i == 19) renderer.recovery.onOutputProgressTick();
        }
        int accepted = renderer.numFramesIn;
        output(repair);
        assertEquals("keep the real pictures queued behind the keyframe", 25, depth());
        assertEquals("the report retains all accepted inputs", accepted, renderer.numFramesIn);
        assertEquals(2, renderer.numFramesOut);
        String report = LimeLog.getRedactedLog();
        assertTrue(report.contains("requesting IDR at frame 17"));
        assertTrue(report.contains("returned the recovery IDR at frame 21 after 425 ms, 15 older inputs without output"));
        StringWriter csv = new StringWriter();
        renderer.frameLatencyStats.writeCsv(csv);
        assertEquals(15, csv.toString().split(",decoder_stall,", -1).length - 1);
        frame += 2;
        feedStalledDecoder();
        assertEquals("unrelated gaps still count as loss", 2, renderer.activeWindowVideoStats.framesLost);
        assertEquals("a second freeze can recover independently", MoonBridge.DR_NEED_IDR, nextPicture());
    }

    @Test
    public void lateOutputAndARefusedRepairCountOnlyMissingPicturesWhenTheRetryDecodesInline() {
        playUntilStalled();
        output(renderer.decodeLoop.lastTimestampUs);
        assertEquals(14, depth());
        RefusingCodec.refuseNext = true;
        assertEquals(MoonBridge.DR_NEED_IDR, submit(MoonBridge.FRAME_TYPE_IDR));
        assertEquals("a refused IDR proves nothing about old inputs", 14, depth());
        RefusingCodec.outputInline = true;
        assertEquals(MoonBridge.DR_OK, submit(MoonBridge.FRAME_TYPE_IDR));
        assertEquals(0, depth());
        assertEquals(14, renderer.decoderDepthBase);
        assertEquals(MoonBridge.DR_OK, nextPicture());
        assertEquals(0, depth());
    }

    @Test
    public void aLaterDecodedKeyframeAccountsForAnAcceptedButNeverReturnedRepair() throws Exception {
        playUntilStalled();
        assertEquals(MoonBridge.DR_OK, submit(MoonBridge.FRAME_TYPE_IDR));
        // The first recovery IDR and two dependent P-pictures never leave the codec.
        assertEquals(MoonBridge.DR_OK, nextPicture());
        assertEquals(MoonBridge.DR_OK, nextPicture());
        assertEquals(MoonBridge.DR_OK, submit(MoonBridge.FRAME_TYPE_IDR));
        long laterRepair = renderer.decodeLoop.lastTimestampUs;
        assertEquals(MoonBridge.DR_OK, nextPicture());
        output(laterRepair);
        assertEquals("only the picture after the decoded IDR is still queued", 1, depth());
        assertEquals(18, renderer.decoderDepthBase);
        StringWriter csv = new StringWriter();
        renderer.frameLatencyStats.writeCsv(csv);
        assertEquals(18, csv.toString().split(",decoder_stall,", -1).length - 1);
    }

    @Test
    public void aLateFirstRepairStillCountsWhenAnotherKeyframeHasBeenQueued() {
        playUntilStalled();
        assertEquals(MoonBridge.DR_OK, submit(MoonBridge.FRAME_TYPE_IDR));
        long first = renderer.decodeLoop.lastTimestampUs;
        assertEquals(MoonBridge.DR_OK, nextPicture());
        long dependent = renderer.decodeLoop.lastTimestampUs;
        assertEquals(MoonBridge.DR_OK, submit(MoonBridge.FRAME_TYPE_IDR));
        long second = renderer.decodeLoop.lastTimestampUs;
        output(first);
        assertEquals(2, depth());
        assertEquals(15, renderer.decoderDepthBase);
        output(dependent);
        output(second);
        assertEquals(0, depth());
        assertEquals(15, renderer.decoderDepthBase);
    }

    @Test
    public void aRefusedSecondKeyframeDoesNotEraseTheFirstOrRearmTheRequest() {
        playUntilStalled();
        assertEquals(MoonBridge.DR_OK, submit(MoonBridge.FRAME_TYPE_IDR));
        long first = renderer.decodeLoop.lastTimestampUs;
        RefusingCodec.refuseNext = true;
        assertEquals(MoonBridge.DR_NEED_IDR, submit(MoonBridge.FRAME_TYPE_IDR));
        assertFalse(renderer.recovery.awaitingStallKeyframe());
        output(first);
        assertEquals(0, depth());
        assertEquals(15, renderer.decoderDepthBase);
    }

    @Test
    public void firstKnownOutputAfterAMissingRepairClearsOnlyEarlierInputs() throws Exception {
        playUntilStalled();
        assertEquals(MoonBridge.DR_OK, submit(MoonBridge.FRAME_TYPE_IDR));
        assertEquals(MoonBridge.DR_OK, nextPicture());
        long resumed = renderer.decodeLoop.lastTimestampUs;
        assertEquals(MoonBridge.DR_OK, nextPicture());
        renderer.recovery.noteOutput(resumed + 1);
        assertEquals("unrecognised timestamps cannot discard inputs", 0, renderer.decoderDepthBase);
        output(resumed);
        assertEquals(16, renderer.decoderDepthBase);
        assertEquals(1, depth());
        output(renderer.decodeLoop.lastTimestampUs);
        assertEquals(0, depth());
        StringWriter csv = new StringWriter();
        renderer.frameLatencyStats.writeCsv(csv);
        assertEquals(16, csv.toString().split(",decoder_stall,", -1).length - 1);
    }

    @Test
    public void missingRepairAfterIdleDoesNotLeavePhantomQueueDepth() {
        playUntilStalled();
        // The interrupted stream is idle while the original inputs age out of diagnostics.
        long pausedAtNs = System.nanoTime();
        for (int tick = 0; tick < 6; tick++) {
            ShadowSystemClock.advanceBy(Duration.ofSeconds(1));
            renderer.recovery.onOutputProgressTick();
        }
        renderer.frameLatencyStats.expire(pausedAtNs + 6_000_000_000L);
        assertEquals(MoonBridge.DR_OK, submit(MoonBridge.FRAME_TYPE_IDR));
        assertEquals(MoonBridge.DR_OK, nextPicture());
        long resumed = renderer.decodeLoop.lastTimestampUs;
        assertEquals(MoonBridge.DR_OK, nextPicture());
        output(resumed);
        assertEquals("only the picture submitted after recovery is still queued", 1, depth());
        assertEquals("also retire the repair that the codec never returned", 16, renderer.decoderDepthBase);
        output(renderer.decodeLoop.lastTimestampUs);
        assertEquals(0, depth());
    }

    @Test
    public void aDelayedExactRepairCanStillUseItsOwnSubmissionCount() {
        playUntilStalled();
        assertEquals(MoonBridge.DR_OK, submit(MoonBridge.FRAME_TYPE_IDR));
        long repair = renderer.decodeLoop.lastTimestampUs;
        renderer.frameLatencyStats.expire(System.nanoTime() + FrameLatencyStats.CALLBACK_TIMEOUT_NS);
        assertEquals(MoonBridge.DR_OK, nextPicture());
        output(repair);
        assertEquals(15, renderer.decoderDepthBase);
        assertEquals(1, depth());
        output(renderer.decodeLoop.lastTimestampUs);
        assertEquals(0, depth());
    }

    private long queueTwoStallRepairs() {
        playUntilStalled();
        long olderPicture = renderer.decodeLoop.lastTimestampUs;
        assertEquals(MoonBridge.DR_OK, submit(MoonBridge.FRAME_TYPE_IDR));
        long first = renderer.decodeLoop.lastTimestampUs;
        output(olderPicture);
        feedStalledDecoder();
        assertEquals(MoonBridge.DR_NEED_IDR, nextPicture());
        assertEquals(MoonBridge.DR_OK, submit(MoonBridge.FRAME_TYPE_IDR));
        return first;
    }

    @Test
    public void secondRepairCanResumeAfterBothTimingRecordsExpired() {
        queueTwoStallRepairs();
        long second = renderer.decodeLoop.lastTimestampUs;
        renderer.frameLatencyStats.expire(System.nanoTime() + FrameLatencyStats.CALLBACK_TIMEOUT_NS);
        assertEquals(MoonBridge.DR_OK, nextPicture());
        renderer.recovery.noteOutput(second + 1);
        assertEquals("a fabricated timestamp cannot clear either request", 0, renderer.decoderDepthBase);
        output(second);
        assertEquals("only the picture after the second repair is queued", 1, depth());
        assertEquals(30, renderer.decoderDepthBase);
        output(renderer.decodeLoop.lastTimestampUs);
        assertEquals(0, depth());
    }

    @Test
    public void aLateRepairCannotCancelANewerStallRequest() {
        long first = queueTwoStallRepairs();
        long second = renderer.decodeLoop.lastTimestampUs;
        output(first);
        assertEquals(14, renderer.decoderDepthBase);
        assertEquals(16, depth());
        output(second);
        assertEquals(29, renderer.decoderDepthBase);
        assertEquals(0, depth());
    }

    @Test
    public void slowWatchdogRecoversAtStartupAfterHevcParameterSetsAndPicture() {
        assertEquals(MoonBridge.DR_OK, submit(MoonBridge.FRAME_TYPE_IDR));
        renderer.recovery.onOutputProgressTick();
        assertEquals(MoonBridge.DR_OK, nextPicture());
        renderer.recovery.onOutputProgressTick();
        assertEquals(MoonBridge.DR_NEED_IDR, nextPicture());
        frame += 3;
        for (int type : new int[]{MoonBridge.BUFFER_TYPE_VPS, MoonBridge.BUFFER_TYPE_SPS, MoonBridge.BUFFER_TYPE_PPS}) {
            assertEquals(MoonBridge.DR_OK, renderer.submitDecodeUnit(new byte[8], 8, type, frame + 1,
                    MoonBridge.FRAME_TYPE_IDR, (char) 0, 1000, 1000, 1_000_000, 1000));
            assertTrue(renderer.recovery.awaitingStallKeyframe());
            assertEquals(2, depth());
        }
        assertEquals(MoonBridge.DR_OK, submit(MoonBridge.FRAME_TYPE_IDR));
        output(renderer.decodeLoop.lastTimestampUs);
        assertEquals(0, renderer.activeWindowVideoStats.framesLost);
        assertEquals(2, renderer.decoderDepthBase);
        assertEquals(0, depth());
    }

    @Test
    public void failedPrefetchAfterAcceptedRepairDoesNotTurnItsRetryGapIntoNetworkLoss() {
        playUntilStalled();
        RefusingCodec.refuseNextPrefetch = true;
        assertEquals(MoonBridge.DR_NEED_IDR, submit(MoonBridge.FRAME_TYPE_IDR));
        assertEquals(16, depth());
        frame += 2;
        assertEquals(MoonBridge.DR_OK, submit(MoonBridge.FRAME_TYPE_IDR));
        output(renderer.decodeLoop.lastTimestampUs);
        assertEquals(0, depth());
        assertEquals(0, renderer.activeWindowVideoStats.framesLost);
        frame += 3;
        assertEquals(MoonBridge.DR_OK, submit(MoonBridge.FRAME_TYPE_IDR));
        assertEquals("a later gap still counts", 3, renderer.activeWindowVideoStats.framesLost);
    }

    @Test
    public void continuedInputAfterTheRequestDoesNotHideAnUnrelatedGap() {
        playUntilStalled();
        assertEquals(MoonBridge.DR_OK, nextPicture());
        frame += 3;
        assertEquals(MoonBridge.DR_OK, submit(MoonBridge.FRAME_TYPE_IDR));
        assertEquals(3, renderer.activeWindowVideoStats.framesLost);
    }

    @Test
    public void aStallOnTheSubmitWorkerRequestsOneRepairAndLeavesNoLossGap() throws Exception {
        assertEquals(MoonBridge.DR_OK, submit(MoonBridge.FRAME_TYPE_IDR));
        output(renderer.decodeLoop.lastTimestampUs);
        feedStalledDecoder();
        renderer.enableSubmitHandoff();
        SubmitHandoff<MediaCodecDecodeLoop.HandedUnit> handoff = renderer.submitHandoff;
        try {
            ShadowSystemClock.advanceBy(Duration.ofMillis(17));
            frame++;
            assertEquals(MoonBridge.DR_OK, renderer.decodeLoop.enqueueForHandoff(handoff,
                    new byte[64], 64, MoonBridge.BUFFER_TYPE_PICDATA, frame, MoonBridge.FRAME_TYPE_PFRAME,
                    (char) 0, frame * 16_000L, frame * 16_000L, frame * 16_000_000L, frame * 16_000L, 1, false));
            awaitWorker(handoff);
            assertTrue(handoff.takeKeyGapPeek());
            assertEquals(MoonBridge.DR_NEED_IDR, nextPicture());
            assertEquals(MoonBridge.DR_OK, nextPicture());
            frame += 2;
            assertEquals(MoonBridge.DR_OK, submit(MoonBridge.FRAME_TYPE_IDR));
            awaitWorker(handoff);
            output(renderer.decodeLoop.lastTimestampUs);
            assertFalse(handoff.takeKeyGapPeek());
            assertEquals(0, renderer.activeWindowVideoStats.framesLost);
            assertEquals(15, renderer.decoderDepthBase);
            assertEquals(0, depth());
        } finally {
            assertTrue(handoff.close(5000));
        }
    }

    private static void awaitWorker(SubmitHandoff<?> handoff) throws InterruptedException {
        long deadline = System.nanoTime() + 5_000_000_000L;
        while (handoff.busy() && System.nanoTime() < deadline) Thread.sleep(1);
        assertFalse(handoff.busy());
    }

    @Test
    public void neitherABurstNorAFewSlowFramesAloneAreEnough() {
        assertEquals(MoonBridge.DR_OK, submit(MoonBridge.FRAME_TYPE_IDR));
        output(renderer.decodeLoop.lastTimestampUs);
        for (int i = 0; i < 60; i++) assertEquals(MoonBridge.DR_OK, submit(MoonBridge.FRAME_TYPE_PFRAME));
        output(renderer.decodeLoop.lastTimestampUs);
        for (int i = 0; i < 12; i++) {
            ShadowSystemClock.advanceBy(Duration.ofMillis(50));
            renderer.recovery.onOutputPollTimeout();
            assertEquals(MoonBridge.DR_OK, submit(MoonBridge.FRAME_TYPE_PFRAME));
        }
        assertEquals("an arriving IDR is itself a repair", MoonBridge.DR_OK, submit(MoonBridge.FRAME_TYPE_IDR));
        assertEquals(MoonBridge.DR_OK, nextPicture());
        assertEquals(0, renderer.decoderDepthBase);
    }

    @Test
    public void outputThatBeatsAnArmedWatchdogCancelsTheRequest() {
        assertEquals(MoonBridge.DR_OK, submit(MoonBridge.FRAME_TYPE_IDR));
        renderer.recovery.onOutputProgressTick();
        assertEquals(MoonBridge.DR_OK, nextPicture());
        renderer.recovery.onOutputProgressTick();
        assertNotNull(renderer.recovery.pendingStallIdr.get());
        output(renderer.decodeLoop.lastTimestampUs);
        assertEquals(MoonBridge.DR_OK, nextPicture());
    }

    @Test
    public void aReconnectStartsWithAnEmptyQueueAndWaitsForItsOwnFirstOutput() {
        playUntilStalled();
        renderer.decodeLoop.resetForSetup();
        assertEquals(0, depth());
        assertEquals(MoonBridge.DR_OK, submit(MoonBridge.FRAME_TYPE_IDR));
        for (int i = 0; i < 20; i++) assertEquals(MoonBridge.DR_OK, nextPicture());
        assertEquals(21, depth());
    }

    @Test
    public void aPausedStreamAndBriefOutputDelaysDoNotRequestKeyframes() {
        assertEquals(MoonBridge.DR_OK, submit(MoonBridge.FRAME_TYPE_IDR));
        // The codec may need to fill its pipeline before its first output.
        for (int i = 0; i < 30; i++) assertEquals(MoonBridge.DR_OK, nextPicture());
        output(renderer.decodeLoop.lastTimestampUs);
        for (int i = 0; i < 3; i++) {
            renderer.recovery.onOutputPollTimeout();
            for (int j = 0; j < 10; j++) assertEquals(MoonBridge.DR_OK, nextPicture());
            ShadowSystemClock.advanceBy(Duration.ofSeconds(2));
            for (int j = 0; j < 10; j++) assertEquals(MoonBridge.DR_OK, nextPicture());
            output(renderer.decodeLoop.lastTimestampUs);
        }
        assertTrue("the test must have queued real inputs", RefusingCodec.queued > 60);
        assertEquals("ordinary outputs must not manufacture drops", 0, renderer.decoderDepthBase);
    }

    @Test
    public void aRefusedFrameIsNotCountedAsInTheDecoder() {
        assertEquals(MoonBridge.DR_OK, submit(MoonBridge.FRAME_TYPE_IDR));
        assertEquals(1, RefusingCodec.queued);
        assertEquals(1, depth());

        RefusingCodec.refuseNext = true;
        assertEquals(MoonBridge.DR_NEED_IDR, submit(MoonBridge.FRAME_TYPE_PFRAME));
        assertEquals(1, RefusingCodec.queued);
        // Before the fix the refused frame stayed counted until the next recovery.
        assertEquals("a refused frame is not in the decoder", 1, depth());
        assertEquals(1, (int) ReflectionHelpers.getField(renderer, "numFramesIn"));

        assertEquals(MoonBridge.DR_OK, submit(MoonBridge.FRAME_TYPE_IDR));
        assertEquals(2, RefusingCodec.queued);
        assertEquals(2, depth());
        // Each frame is counted before it is queued: the decoder may hand it back before
        // queueInputBuffer returns, and an output must never be counted before its input.
        assertEquals(Arrays.asList(1, 2, 2), RefusingCodec.countedAtQueue);
    }
}
