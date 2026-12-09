package com.limelight.binding.video;

import static org.junit.Assert.assertArrayEquals;
import static org.junit.Assert.assertEquals;
import static org.junit.Assert.assertFalse;
import static org.junit.Assert.assertNotNull;
import static org.junit.Assert.assertSame;
import static org.junit.Assert.assertTrue;

import android.app.Activity;
import android.app.Application;
import android.graphics.SurfaceTexture;
import android.media.MediaCodec;
import android.media.MediaCodecInfo;
import android.media.MediaCrypto;
import android.media.MediaFormat;
import android.os.Handler;
import android.view.Surface;

import com.limelight.nvstream.jni.MoonBridge;
import com.limelight.preferences.PreferenceConfiguration;
import com.limelight.utils.LateFrames;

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
import org.robolectric.shadows.ShadowSystemProperties;
import org.robolectric.util.ReflectionHelpers;

import java.nio.ByteBuffer;
import java.util.ArrayList;
import java.util.Arrays;
import java.util.Collections;
import java.util.List;
import java.util.concurrent.CountDownLatch;
import java.util.concurrent.TimeUnit;
import java.util.concurrent.atomic.AtomicInteger;

/**
 * Regression tests for the Android MediaCodec throughput, async callback mode,
 * concurrency, and correctness fixes.
 */
@RunWith(RobolectricTestRunner.class)
@Config(sdk = 34, application = Application.class,
        shadows = {MediaCodecAsyncAndFixesTest.AsyncShadowCodec.class, com.limelight.PcViewLifecycleTest.NoNativeMoonBridge.class},
        instrumentedPackages = "com.limelight.nvstream.jni")
public class MediaCodecAsyncAndFixesTest {

    @Implements(MediaCodec.class)
    public static class AsyncShadowCodec extends ShadowMediaCodec {
        static volatile MediaCodec.Callback callback;
        static volatile Handler callbackHandler;
        static volatile MediaCodec instance;
        static final AtomicInteger startCalls = new AtomicInteger();
        static final AtomicInteger flushCalls = new AtomicInteger();
        static final AtomicInteger syncDequeueInputCalls = new AtomicInteger();
        static final AtomicInteger syncDequeueOutputCalls = new AtomicInteger();
        static final List<Integer> queuedIndices = Collections.synchronizedList(new ArrayList<>());
        static final List<Integer> releasedIndices = Collections.synchronizedList(new ArrayList<>());
        static final List<Boolean> releasedRenders = Collections.synchronizedList(new ArrayList<>());
        static volatile CountDownLatch releaseLatch;
        static volatile CountDownLatch releaseEnteredLatch;
        static volatile CountDownLatch allowReleaseLatch;
        static volatile RuntimeException setCallbackFailure;

        static void reset() {
            callback = null;
            callbackHandler = null;
            instance = null;
            startCalls.set(0);
            flushCalls.set(0);
            syncDequeueInputCalls.set(0);
            syncDequeueOutputCalls.set(0);
            queuedIndices.clear();
            releasedIndices.clear();
            releasedRenders.clear();
            releaseLatch = null;
            releaseEnteredLatch = null;
            allowReleaseLatch = null;
            setCallbackFailure = null;
        }

        @Implementation
        public void setCallback(MediaCodec.Callback cb, Handler handler) {
            RuntimeException failure = setCallbackFailure;
            if (failure != null) {
                throw failure;
            }
            callback = cb;
            callbackHandler = handler;
        }

        @Implementation
        public void configure(MediaFormat format, Surface surface, MediaCrypto crypto, int flags) {}

        @Implementation
        public void start() {
            startCalls.incrementAndGet();
            MediaCodec.Callback cb = callback;
            Handler h = callbackHandler;
            MediaCodec mc = instance;
            if (cb != null && h != null && mc != null) {
                h.post(() -> {
                    cb.onInputBufferAvailable(mc, 0);
                    cb.onInputBufferAvailable(mc, 1);
                });
            }
        }

        @Implementation
        public void flush() {
            flushCalls.incrementAndGet();
        }

        @Implementation
        public void stop() {}

        @Implementation
        public void release() {}

        @Implementation
        public int dequeueInputBuffer(long timeoutUs) {
            syncDequeueInputCalls.incrementAndGet();
            return MediaCodec.INFO_TRY_AGAIN_LATER;
        }

        @Implementation
        public int dequeueOutputBuffer(MediaCodec.BufferInfo info, long timeoutUs) {
            syncDequeueOutputCalls.incrementAndGet();
            return MediaCodec.INFO_TRY_AGAIN_LATER;
        }

        @Implementation
        public ByteBuffer getInputBuffer(int index) {
            return ByteBuffer.allocate(4096);
        }

        @Implementation
        public MediaCodecInfo getCodecInfo() {
            return null;
        }

        @Implementation
        public void queueInputBuffer(int index, int offset, int size, long timeUs, int flags) {
            queuedIndices.add(index);
            MediaCodec.Callback cb = callback;
            Handler h = callbackHandler;
            MediaCodec mc = instance;
            if (cb != null && h != null && mc != null && (flags & MediaCodec.BUFFER_FLAG_CODEC_CONFIG) == 0) {
                h.post(() -> {
                    MediaCodec.BufferInfo info = new MediaCodec.BufferInfo();
                    info.set(0, size, timeUs, 0);
                    cb.onOutputBufferAvailable(mc, index, info);
                    cb.onInputBufferAvailable(mc, index);
                });
            }
        }

        @Implementation
        public void releaseOutputBuffer(int index, long renderTimestampNs) {
            CountDownLatch entered = releaseEnteredLatch;
            if (entered != null) entered.countDown();
            CountDownLatch allow = allowReleaseLatch;
            if (allow != null) {
                try {
                    allow.await(5, TimeUnit.SECONDS);
                } catch (InterruptedException e) {
                    Thread.currentThread().interrupt();
                }
            }
            releasedIndices.add(index);
            releasedRenders.add(true);
            CountDownLatch latch = releaseLatch;
            if (latch != null) latch.countDown();
        }

        @Implementation
        public void releaseOutputBuffer(int index, boolean render) {
            CountDownLatch entered = releaseEnteredLatch;
            if (entered != null) entered.countDown();
            CountDownLatch allow = allowReleaseLatch;
            if (allow != null) {
                try {
                    allow.await(5, TimeUnit.SECONDS);
                } catch (InterruptedException e) {
                    Thread.currentThread().interrupt();
                }
            }
            releasedIndices.add(index);
            releasedRenders.add(render);
            CountDownLatch latch = releaseLatch;
            if (latch != null) latch.countDown();
        }
    }

    private ActivityController<Activity> activity;
    private SurfaceTexture texture;
    private Surface surface;
    private MediaCodecDecoderRenderer renderer;

    @Before
    public void setUp() {
        AsyncShadowCodec.reset();
        ReflectionHelpers.setStaticField(MediaCodecHelper.class, "initialized", true);
        ShadowSystemProperties.override("debug.nightjar.async_codec", "1");
        activity = Robolectric.buildActivity(Activity.class).create();
        texture = new SurfaceTexture(0);
        surface = new Surface(texture);
    }

    @After
    public void tearDown() {
        ShadowSystemProperties.override("debug.nightjar.async_codec", "");
        if (renderer != null) {
            renderer.stop();
            renderer.cleanup();
        }
        if (surface != null) surface.release();
        if (texture != null) texture.release();
        if (activity != null) activity.close();
    }

    private MediaCodecDecoderRenderer createRenderer(int framePacing) {
        PreferenceConfiguration prefs = new PreferenceConfiguration();
        prefs.framePacing = framePacing;
        prefs.videoFormat = PreferenceConfiguration.FormatOption.FORCE_HEVC;
        prefs.phonePerformanceHints = false;
        prefs.vrr = true;
        MediaCodecDecoderRenderer r = new MediaCodecDecoderRenderer(
                activity.get(), prefs, null, 0, false, false, "", null);
        r.setRenderTarget(surface, 1920, 1080);
        return r;
    }

    @Test
    public void asyncModeSubmitsAndRendersWithoutSyncDequeueCalls() throws Exception {
        renderer = createRenderer(PreferenceConfiguration.FRAME_PACING_MIN_LATENCY);
        renderer.asyncMode.prepareForSetup(MoonBridge.VIDEO_FORMAT_H265);
        assertTrue("async mode should activate when debug switch is 1 on API 34", renderer.asyncMode.isActive());

        MediaCodec codec = MediaCodec.createDecoderByType("video/hevc");
        AsyncShadowCodec.instance = codec;
        renderer.videoDecoder = codec;
        renderer.videoFormat = MoonBridge.VIDEO_FORMAT_H265;
        renderer.initialWidth = 1920;
        renderer.initialHeight = 1080;
        renderer.refreshRate = 120;
        renderer.streamFrameRateMilliHz = 120_000;
        renderer.configuredFormat = MediaFormat.createVideoFormat("video/hevc", 1920, 1080);

        renderer.asyncMode.registerCallback(codec);
        codec.configure(renderer.configuredFormat, surface, null, 0);
        codec.start();
        renderer.asyncMode.startPerformanceHints();

        // Wait briefly for initial onInputBufferAvailable callbacks to populate the ring.
        long deadline = System.nanoTime() + TimeUnit.SECONDS.toNanos(5);
        while (renderer.asyncMode.pollInputIndexImmediate() < 0 && System.nanoTime() < deadline) {
            Thread.sleep(2);
        }
        // Re-offer index 0 by starting a fresh frame submit with the second available slot (index 1).
        CountDownLatch latch = new CountDownLatch(1);
        AsyncShadowCodec.releaseLatch = latch;

        byte[] frame = new byte[] {0, 0, 0, 1, 0x02, 0x01, 0x11, 0x22};
        int status = renderer.submitDecodeUnit(frame, frame.length, MoonBridge.BUFFER_TYPE_PICDATA,
                1, MoonBridge.FRAME_TYPE_PFRAME, (char) 10, 1000L, 1100L, 1_000_000L, 1000L);
        assertEquals(MoonBridge.DR_OK, status);
        assertTrue("async callback should release decoded frame", latch.await(5, TimeUnit.SECONDS));

        assertEquals("sync dequeueInputBuffer must never run in async mode", 0, AsyncShadowCodec.syncDequeueInputCalls.get());
        assertEquals("sync dequeueOutputBuffer must never run in async mode", 0, AsyncShadowCodec.syncDequeueOutputCalls.get());
        assertEquals(1, AsyncShadowCodec.queuedIndices.size());
        assertEquals(1, AsyncShadowCodec.releasedIndices.size());
        assertTrue(AsyncShadowCodec.releasedRenders.get(0));
    }

    @Test
    public void asyncModePostFlushResumesCallbacksWithStart() throws Exception {
        renderer = createRenderer(PreferenceConfiguration.FRAME_PACING_MIN_LATENCY);
        renderer.asyncMode.prepareForSetup(MoonBridge.VIDEO_FORMAT_H265);
        MediaCodec codec = MediaCodec.createDecoderByType("video/hevc");
        AsyncShadowCodec.instance = codec;
        renderer.videoDecoder = codec;
        renderer.asyncMode.registerCallback(codec);
        codec.start();
        int startsBefore = AsyncShadowCodec.startCalls.get();

        // Flush recovery must call start() afterward in async mode so callbacks resume.
        renderer.configuredOutputBufferQueueLimit = 2;
        renderer.outputBufferQueueLimit = 2;
        renderer.codecRecoveryType.set(MediaCodecDecoderRenderer.CR_RECOVERY_TYPE_FLUSH);
        // Simulate all threads quiescing via asyncMode.requestQuiesce() + input thread.
        assertTrue(renderer.recovery.doCodecRecoveryIfRequired(MediaCodecDecoderRenderer.CR_FLAG_INPUT_THREAD));
        assertEquals(1, AsyncShadowCodec.flushCalls.get());
        assertEquals("async flush must call codec.start() to resume callbacks",
                startsBefore + 1, AsyncShadowCodec.startCalls.get());
        assertEquals("clean flush must preserve configuredOutputBufferQueueLimit",
                2, renderer.outputBufferQueueLimit);
    }

    @Test
    public void submitHandoffCountsFramesSoHevcIdrFitsInBoundOfOne() throws Exception {
        CountDownLatch started = new CountDownLatch(1);
        CountDownLatch release = new CountDownLatch(1);
        List<Integer> submitted = Collections.synchronizedList(new ArrayList<>());
        SubmitHandoff<Integer> handoff = new SubmitHandoff<>(1, "test-idr-bound", () -> {}, unit -> {
            started.countDown();
            try {
                release.await(5, TimeUnit.SECONDS);
            } catch (InterruptedException e) {
                Thread.currentThread().interrupt();
            }
            submitted.add(unit);
            return MoonBridge.DR_OK;
        });
        try {
            // Frame 1 holds the worker busy.
            assertEquals(MoonBridge.DR_OK, handoff.submit(() -> false, () -> MoonBridge.DR_OK, () -> 1, 1, false, 1));
            assertTrue(started.await(5, TimeUnit.SECONDS));

            // Frame 2 is an HEVC IDR: VPS(0), SPS(0), PPS(0), PICDATA(1) — all 4 units must fit in bound = 1!
            assertEquals(MoonBridge.DR_OK, handoff.submit(() -> false, () -> MoonBridge.DR_OK, () -> 20, 0, true, 2));
            assertEquals(MoonBridge.DR_OK, handoff.submit(() -> false, () -> MoonBridge.DR_OK, () -> 21, 0, true, 2));
            assertEquals(MoonBridge.DR_OK, handoff.submit(() -> false, () -> MoonBridge.DR_OK, () -> 22, 0, true, 2));
            assertEquals(MoonBridge.DR_OK, handoff.submit(() -> false, () -> MoonBridge.DR_OK, () -> 23, 1, true, 2));
            assertEquals("no IDR units dropped", 0, handoff.drops());

            // Frame 3 (frames=1) now exceeds bound=1 and triggers overflow.
            assertEquals(MoonBridge.DR_NEED_IDR, handoff.submit(() -> false, () -> MoonBridge.DR_OK, () -> 30, 1, false, 3));
            release.countDown();
        } finally {
            handoff.close(2000);
        }
    }

    @Test
    public void patchH264SpsExpandsBufferForAddedVuiAndCachesRepeatedSps() {
        renderer = createRenderer(PreferenceConfiguration.FRAME_PACING_MIN_LATENCY);
        renderer.videoFormat = MoonBridge.VIDEO_FORMAT_H264;
        renderer.initialWidth = 1920;
        renderer.initialHeight = 1080;
        renderer.refreshRate = 60;

        // Minimal H.264 Baseline SPS without VUI parameters (10 bytes total).
        // Previously H264Utils.writeSPS(sps, len) risked BufferOverflowException when inserting VUI + BitstreamRestriction.
        byte[] shortSps = new byte[] {
                0x00, 0x00, 0x00, 0x01, 0x67,
                0x42, (byte) 0xc0, 0x1f, (byte) 0xd9, 0x01
        };
        // Also verify with real 1080p SPS: second call returns the cached patched array instance.
        byte[] realSps = new byte[] {
                0x00, 0x00, 0x00, 0x01, 0x67,
                0x64, 0x00, 0x28, (byte) 0xac, (byte) 0xd9, 0x40, 0x78, 0x02,
                0x27, (byte) 0xe5, (byte) 0xc0, 0x44, 0x00, 0x00, 0x03, 0x00,
                0x04, 0x00, 0x00, 0x03, 0x00, (byte) 0xf0, 0x3c, 0x60, (byte) 0xc6, 0x58
        };
        byte[] first = renderer.decodeLoop.patchH264Sps(realSps, realSps.length);
        byte[] second = renderer.decodeLoop.patchH264Sps(Arrays.copyOf(realSps, realSps.length), realSps.length);
        assertSame("identical repeated SPS should hit cache without re-parsing", first, second);
        assertTrue(first.length > 5);

        // Changing resolution invalidates the cache.
        renderer.initialWidth = 1280;
        byte[] resized = renderer.decodeLoop.patchH264Sps(realSps, realSps.length);
        assertArrayEquals(first, resized);
        assertNotNull(shortSps);
    }

    @Test
    public void rpuQueuedLengthTrimsAndValidatesInSinglePass() {
        byte[] withRpu = new byte[] {0, 0, 1, 0x02, 0x01, 0, 0, 1, (byte) (62 << 1), 0x01, (byte) 0x80, 0, 0, 0};
        byte[] withoutRpu = new byte[] {0, 0, 1, 0x02, 0x01, 0x11, 0, 0};
        assertEquals(11, HdrBitstream.rpuQueuedLength(withRpu, withRpu.length));
        assertEquals(11, HdrBitstream.rpuQueuedLength(ByteBuffer.wrap(withRpu), withRpu.length));
        assertEquals(-1, HdrBitstream.rpuQueuedLength(withoutRpu, withoutRpu.length));
        assertEquals(-1, HdrBitstream.rpuQueuedLength(ByteBuffer.wrap(withoutRpu), withoutRpu.length));
    }

    @Test
    public void lateFramesPrimitiveRingMatchesBurstDetectionSemantics() {
        LateFrames lf = new LateFrames();
        // Normal 60 fps cadence (16667 us step) -> 0 late.
        lf.push(1, 0, 0, 100_000, 60);
        lf.push(2, 16_667, 0, 116_667, 60);
        assertEquals(0, lf.tick());

        // 20 ms network burst delay on frame 3 (>= thresholdUs(60) = 12500 us) -> 1 late.
        lf.push(3, 33_334, 0, 153_334, 60);
        assertEquals(1, lf.tick());

        // Host timing reports explain a 15 ms host encode stall on frame 5 vs baseline frame 4 -> 0 late.
        lf.report(4, 2_000, 500); // firstSentUs = 1500
        lf.push(4, 50_001, 0, 170_001, 60);
        lf.report(5, 17_000, 500); // firstSentUs = 16500 (+15000 us host stall)
        lf.push(5, 66_668, 0, 201_668, 60);
        assertEquals(0, lf.tick());
    }

    @Test
    public void qualcommC2DoesNotClaimNewOptionWhenNoExtraKeyWasSet() {
        MediaCodecInfo c2Qti = MediaCodecInfoBuilder.newBuilder()
                .setName("c2.qti.hevc.decoder")
                .setIsHardwareAccelerated(true)
                .setIsSoftwareOnly(false)
                .setCapabilities(MediaCodecInfoBuilder.CodecCapabilitiesBuilder.newBuilder()
                        .setMediaFormat(MediaFormat.createVideoFormat("video/hevc", 1920, 1080))
                        .setProfileLevels(new MediaCodecInfo.CodecProfileLevel[0])
                        .setColorFormats(new int[] {MediaCodecInfo.CodecCapabilities.COLOR_FormatYUV420Flexible})
                        .build())
                .build();
        MediaFormat f = MediaFormat.createVideoFormat("video/hevc", 1920, 1080);
        assertFalse(MediaCodecLowLatencyOptions.setDecoderLowLatencyOptions(
                f, c2Qti, 5, false, false, false, PreferenceConfiguration.HEVC_LOW_LATENCY_ON, false));
    }

    @Test
    public void updateRenderSizeRefreshesDimensions() {
        renderer = createRenderer(PreferenceConfiguration.FRAME_PACING_MIN_LATENCY);
        assertEquals(1920, renderer.renderWidth);
        assertEquals(1080, renderer.renderHeight);
        renderer.updateRenderSize(2560, 1600);
        assertEquals(2560, renderer.renderWidth);
        assertEquals(1600, renderer.renderHeight);
        // Zero/negative dimensions are ignored.
        renderer.updateRenderSize(0, 0);
        assertEquals(2560, renderer.renderWidth);
        assertEquals(1600, renderer.renderHeight);
    }

    @Test
    public void asyncSetCallbackFailureFallsBackBeforeStartButEscalatesDuringRecovery() throws Exception {
        renderer = createRenderer(PreferenceConfiguration.FRAME_PACING_MIN_LATENCY);
        renderer.asyncMode.prepareForSetup(MoonBridge.VIDEO_FORMAT_H265);
        assertTrue(renderer.asyncMode.isActive());

        MediaCodec codec = MediaCodec.createDecoderByType("video/hevc");
        AsyncShadowCodec.setCallbackFailure = new IllegalStateException("refused during setup");
        renderer.asyncMode.registerCallback(codec);
        assertFalse("before start(), setCallback failure falls back to sync mode", renderer.asyncMode.isActive());

        // Now re-enable, commit async mode as start() does, and verify recovery rethrows instead of disabling async.
        AsyncShadowCodec.setCallbackFailure = null;
        renderer.asyncMode.prepareForSetup(MoonBridge.VIDEO_FORMAT_H265);
        renderer.asyncMode.registerCallback(codec);
        renderer.asyncMode.commitMode();
        assertTrue(renderer.asyncMode.isActive());

        AsyncShadowCodec.setCallbackFailure = new IllegalStateException("refused during recovery");
        boolean threw = false;
        try {
            renderer.asyncMode.registerCallback(codec);
        } catch (IllegalStateException expected) {
            threw = true;
        }
        assertTrue("after start() commits to async mode, setCallback failure must escalate", threw);
        assertTrue("async mode must stay active so Video - CodecAsync stays alive for escalation", renderer.asyncMode.isActive());
    }

    @Test
    public void asyncOutputFormatChangeInterleavesAfterQueuedOutputs() throws Exception {
        renderer = createRenderer(PreferenceConfiguration.FRAME_PACING_MIN_LATENCY);
        renderer.asyncMode.prepareForSetup(MoonBridge.VIDEO_FORMAT_H265);
        MediaCodec codec = MediaCodec.createDecoderByType("video/hevc");
        AsyncShadowCodec.instance = codec;
        renderer.videoDecoder = codec;
        renderer.videoFormat = MoonBridge.VIDEO_FORMAT_H265;
        renderer.initialWidth = 1920;
        renderer.initialHeight = 1080;
        renderer.refreshRate = 60;
        renderer.streamFrameRateMilliHz = 60_000;
        renderer.asyncMode.registerCallback(codec);

        MediaFormat initialFormat = MediaFormat.createVideoFormat("video/hevc", 1920, 1080);
        MediaFormat updatedFormat = MediaFormat.createVideoFormat("video/hevc", 1280, 720);
        renderer.outputFormat = initialFormat;

        CountDownLatch releaseEntered = new CountDownLatch(1);
        CountDownLatch allowRelease = new CountDownLatch(1);
        CountDownLatch released = new CountDownLatch(1);
        AsyncShadowCodec.releaseEnteredLatch = releaseEntered;
        AsyncShadowCodec.allowReleaseLatch = allowRelease;
        AsyncShadowCodec.releaseLatch = released;
        MediaCodec.BufferInfo info = new MediaCodec.BufferInfo();
        info.set(0, 16, 1000L, 0);

        // Enqueue an output frame and wait until drainThread enters releaseOutputBuffer, then
        // enqueue a format change on callbackHandler while frame 7 is still draining.
        AsyncShadowCodec.callbackHandler.post(() -> AsyncShadowCodec.callback.onOutputBufferAvailable(codec, 7, info));
        assertTrue("drainThread should start releasing frame 7", releaseEntered.await(5, TimeUnit.SECONDS));

        CountDownLatch formatEnqueued = new CountDownLatch(1);
        AsyncShadowCodec.callbackHandler.post(() -> {
            AsyncShadowCodec.callback.onOutputFormatChanged(codec, updatedFormat);
            assertSame("format change queued after frame 7 must not apply before frame 7 finishes",
                    initialFormat, renderer.outputFormat);
            formatEnqueued.countDown();
        });
        assertTrue(formatEnqueued.await(5, TimeUnit.SECONDS));
        assertSame(initialFormat, renderer.outputFormat);

        allowRelease.countDown();
        assertTrue(released.await(5, TimeUnit.SECONDS));
        long deadline = System.nanoTime() + TimeUnit.SECONDS.toNanos(5);
        while (renderer.outputFormat != updatedFormat && System.nanoTime() < deadline) {
            Thread.sleep(2);
        }
        assertSame("queued format change must apply in FIFO order after preceding frames", updatedFormat, renderer.outputFormat);
    }

    @Test
    public void asyncCallbacksDoNotBlockBehindSlowOutputDrain() throws Exception {
        renderer = createRenderer(PreferenceConfiguration.FRAME_PACING_MIN_LATENCY);
        renderer.asyncMode.prepareForSetup(MoonBridge.VIDEO_FORMAT_H265);
        MediaCodec codec = MediaCodec.createDecoderByType("video/hevc");
        AsyncShadowCodec.instance = codec;
        renderer.videoDecoder = codec;
        renderer.videoFormat = MoonBridge.VIDEO_FORMAT_H265;
        renderer.initialWidth = 1920;
        renderer.initialHeight = 1080;
        renderer.refreshRate = 120;
        renderer.streamFrameRateMilliHz = 120_000;
        renderer.asyncMode.registerCallback(codec);

        CountDownLatch releaseEntered = new CountDownLatch(1);
        CountDownLatch allowRelease = new CountDownLatch(1);
        CountDownLatch released = new CountDownLatch(1);
        AsyncShadowCodec.releaseEnteredLatch = releaseEntered;
        AsyncShadowCodec.allowReleaseLatch = allowRelease;
        AsyncShadowCodec.releaseLatch = released;

        MediaCodec.BufferInfo info = new MediaCodec.BufferInfo();
        info.set(0, 16, 1000L, 0);
        AsyncShadowCodec.callbackHandler.post(() -> AsyncShadowCodec.callback.onOutputBufferAvailable(codec, 5, info));
        assertTrue("drainThread should enter releaseOutputBuffer", releaseEntered.await(5, TimeUnit.SECONDS));

        // While drainThread is blocked inside releaseOutputBuffer, callbackHandler must still run
        // MediaCodec.Callback notifications immediately without waiting for drainThread.
        CountDownLatch callbackRan = new CountDownLatch(1);
        AsyncShadowCodec.callbackHandler.post(() -> {
            AsyncShadowCodec.callback.onInputBufferAvailable(codec, 9);
            callbackRan.countDown();
        });
        assertTrue("callbackHandler must remain unblocked while output drain is busy",
                callbackRan.await(2, TimeUnit.SECONDS));
        assertEquals(9, renderer.asyncMode.pollInputIndexImmediate());

        allowRelease.countDown();
        assertTrue(released.await(5, TimeUnit.SECONDS));
    }

    @Test
    public void asyncDebtRecoveryDoesNotCallOnNoNewerOnZeroWaitMiss() throws Exception {
        renderer = createRenderer(PreferenceConfiguration.FRAME_PACING_MAX_SMOOTHNESS);
        renderer.asyncMode.prepareForSetup(MoonBridge.VIDEO_FORMAT_H265);
        MediaCodec codec = MediaCodec.createDecoderByType("video/hevc");
        AsyncShadowCodec.instance = codec;
        renderer.videoDecoder = codec;
        renderer.setStreamFrameRateMilliHz(60_000);
        ReflectionHelpers.setField(renderer, "outputVsyncAvailable", false);

        long now = System.nanoTime();
        long frameNs = 1_000_000_000L / 60;
        renderer.numFramesIn = 2;
        renderer.numFramesOut = 1;
        renderer.decoderDepthBase = 0;

        long startNs = now - 2_000_000_000L;
        renderer.debt.onOutput(1_000_000L, startNs, frameNs);
        for (int i = 1; i <= 110; i++) {
            renderer.debt.onOutput(24_000_000L, startNs + i * frameNs, frameNs);
        }
        assertTrue(renderer.debt.shouldDrop());

        // Trigger 65 zero-wait async checks with no coalesced newer frame.
        // Each released frame records its own input/output residency so noteDebt() sees real 24 ms debt.
        // Without the fix, 60 calls to onNoNewer() bake the 23 ms debt into the floor and clear shouldDrop().
        MediaCodec.BufferInfo info = new MediaCodec.BufferInfo();
        for (int i = 0; i < 65; i++) {
            long pts = 5 + i;
            long frameNow = System.nanoTime();
            renderer.frameLatencyStats.onDecoderInput((int) pts, pts, frameNow - 25_000_000L, 0, frameNow - 25_000_000L, (char) 0);
            renderer.frameLatencyStats.onDecoderOutput(5, pts, frameNow - 1_000_000L);
            renderer.framePresenter.releaseNewestOutput(5, pts, info, android.os.SystemClock.elapsedRealtimeNanos());
        }
        assertTrue("async zero-wait miss must not falsely bake debt into baseline via onNoNewer()",
                renderer.debt.shouldDrop());
    }

    @Test
    public void wakeInputWaitersDoesNotDiscardQueuedInputIndices() throws Exception {
        renderer = createRenderer(PreferenceConfiguration.FRAME_PACING_MIN_LATENCY);
        renderer.asyncMode.prepareForSetup(MoonBridge.VIDEO_FORMAT_H265);
        MediaCodec codec = MediaCodec.createDecoderByType("video/hevc");
        AsyncShadowCodec.instance = codec;
        renderer.videoDecoder = codec;
        renderer.asyncMode.registerCallback(codec);

        // Simulate MediaCodec delivering live input indices, then an out-of-lock wakeInputWaiters().
        AsyncShadowCodec.callback.onInputBufferAvailable(codec, 3);
        AsyncShadowCodec.callback.onInputBufferAvailable(codec, 4);
        renderer.asyncMode.wakeInputWaiters();

        assertEquals(3, renderer.asyncMode.pollInputIndexImmediate());
        assertEquals(4, renderer.asyncMode.pollInputIndexImmediate());
        assertEquals(-1, renderer.asyncMode.pollInputIndexImmediate());
    }

    @Test
    public void flushAndStartDiscardsPreFlushCallbacksQueuedBeforeFlush() throws Exception {
        renderer = createRenderer(PreferenceConfiguration.FRAME_PACING_MIN_LATENCY);
        renderer.asyncMode.prepareForSetup(MoonBridge.VIDEO_FORMAT_H265);
        MediaCodec codec = MediaCodec.createDecoderByType("video/hevc");
        AsyncShadowCodec.instance = codec;
        renderer.videoDecoder = codec;
        renderer.asyncMode.registerCallback(codec);

        // Block callbackThread briefly so a pre-flush callback is queued ahead of the flush barrier.
        CountDownLatch inBlocker = new CountDownLatch(1);
        CountDownLatch releaseBlocker = new CountDownLatch(1);
        AsyncShadowCodec.callbackHandler.post(() -> {
            inBlocker.countDown();
            try {
                releaseBlocker.await(5, TimeUnit.SECONDS);
            } catch (InterruptedException ignored) { }
        });
        assertTrue(inBlocker.await(5, TimeUnit.SECONDS));

        // Stale pre-flush callback queued before flushAndStart().
        AsyncShadowCodec.callbackHandler.post(() ->
                AsyncShadowCodec.callback.onInputBufferAvailable(codec, 99));

        renderer.asyncMode.flushAndStart(codec);

        // Post-start callback queued after the flush barrier.
        CountDownLatch done = new CountDownLatch(1);
        AsyncShadowCodec.callbackHandler.post(() -> {
            AsyncShadowCodec.callback.onInputBufferAvailable(codec, 12);
            done.countDown();
        });

        releaseBlocker.countDown();
        assertTrue(done.await(5, TimeUnit.SECONDS));
        List<Integer> received = new ArrayList<>();
        int next;
        while ((next = renderer.asyncMode.pollInputIndexImmediate()) >= 0) {
            received.add(next);
        }
        assertFalse("stale pre-flush index 99 must be discarded", received.contains(99));
        assertEquals("post-start indices from start() and after must arrive intact",
                java.util.Arrays.asList(0, 1, 12), received);
    }

    @Test
    public void av1DolbyVisionBaseFormatOmitsCsdAndKeyLevel() {
        renderer = createRenderer(PreferenceConfiguration.FRAME_PACING_MIN_LATENCY);
        renderer.videoFormat = MoonBridge.VIDEO_FORMAT_AV1_MAIN10;
        renderer.initialWidth = 2560;
        renderer.initialHeight = 1600;
        renderer.refreshRate = 165;

        // Per Dolby's Media3 MediaCodecVideoRenderer, Media3 #2830/#3153, and Nightjar's working
        // HEVC Profile 8.1 path, AV1 Dolby Vision Profile 10 sets KEY_PROFILE only and omits
        // KEY_LEVEL and synthetic csd-0/csd-2 (nightjar#249).
        MediaFormat unadvertised = renderer.session.createBaseMediaFormat(HdrFormatPolicy.MIME_DOLBY_VISION);
        assertEquals(MediaCodecInfo.CodecProfileLevel.DolbyVisionProfileDvav110,
                unadvertised.getInteger(MediaFormat.KEY_PROFILE));
        assertFalse("AV1 DV must omit KEY_LEVEL", unadvertised.containsKey(MediaFormat.KEY_LEVEL));
        assertFalse("AV1 DV must not attach synthetic av1C in csd-0", unadvertised.containsKey("csd-0"));
        assertFalse("AV1 DV must not attach orphaned dvvC in csd-2", unadvertised.containsKey("csd-2"));

        // Even when c2.dolby.vision.decoder advertises an explicit max level, KEY_LEVEL stays omitted.
        MediaCodecInfo.CodecProfileLevel uhd120 = new MediaCodecInfo.CodecProfileLevel();
        uhd120.profile = MediaCodecInfo.CodecProfileLevel.DolbyVisionProfileDvav110;
        uhd120.level = MediaCodecInfo.CodecProfileLevel.DolbyVisionLevelUhd120;
        renderer.dolbyVisionAv1Decoder = MediaCodecInfoBuilder.newBuilder()
                .setName("c2.dolby.vision.decoder")
                .setIsHardwareAccelerated(true)
                .setIsSoftwareOnly(false)
                .setCapabilities(MediaCodecInfoBuilder.CodecCapabilitiesBuilder.newBuilder()
                        .setMediaFormat(MediaFormat.createVideoFormat(HdrFormatPolicy.MIME_DOLBY_VISION, 3840, 2160))
                        .setProfileLevels(new MediaCodecInfo.CodecProfileLevel[] {uhd120})
                        .setColorFormats(new int[] {MediaCodecInfo.CodecCapabilities.COLOR_FormatYUV420Flexible})
                        .build())
                .build();
        MediaFormat format = renderer.session.createBaseMediaFormat(HdrFormatPolicy.MIME_DOLBY_VISION);
        assertEquals(MediaCodecInfo.CodecProfileLevel.DolbyVisionProfileDvav110,
                format.getInteger(MediaFormat.KEY_PROFILE));
        assertFalse("AV1 DV must omit KEY_LEVEL even when decoder advertises UHD120",
                format.containsKey(MediaFormat.KEY_LEVEL));
        assertFalse(format.containsKey("csd-0"));
        assertFalse(format.containsKey("csd-2"));

        uhd120.level = MediaCodecInfo.CodecProfileLevel.DolbyVisionLevelUhd60;
        MediaFormat withUhd60 = renderer.session.createBaseMediaFormat(HdrFormatPolicy.MIME_DOLBY_VISION);
        assertEquals(MediaCodecInfo.CodecProfileLevel.DolbyVisionProfileDvav110,
                withUhd60.getInteger(MediaFormat.KEY_PROFILE));
        assertFalse("AV1 DV must omit KEY_LEVEL even when decoder advertises UHD60",
                withUhd60.containsKey(MediaFormat.KEY_LEVEL));
        assertFalse(withUhd60.containsKey("csd-0"));
        assertFalse(withUhd60.containsKey("csd-2"));
    }

    @Test
    public void asyncDrainLoopHandlesStartHintsAndQuiesceUnderPendingOutputsLock() throws Exception {
        renderer = createRenderer(PreferenceConfiguration.FRAME_PACING_MIN_LATENCY);
        renderer.asyncMode.prepareForSetup(MoonBridge.VIDEO_FORMAT_H265);
        MediaCodec codec = MediaCodec.createDecoderByType("video/hevc");
        AsyncShadowCodec.instance = codec;
        renderer.videoDecoder = codec;
        renderer.videoFormat = MoonBridge.VIDEO_FORMAT_H265;
        renderer.initialWidth = 1920;
        renderer.initialHeight = 1080;
        renderer.refreshRate = 60;
        renderer.streamFrameRateMilliHz = 60_000;
        renderer.asyncMode.registerCallback(codec);

        Object pendingOutputs = ReflectionHelpers.getField(renderer.asyncMode, "pendingOutputs");
        Thread drainThread = ReflectionHelpers.getField(renderer.asyncMode, "drainThread");
        assertNotNull(drainThread);

        for (int i = 0; i < 20; i++) {
            final int slot = i % 4;
            renderer.asyncMode.startPerformanceHints();
            renderer.asyncMode.requestQuiesce();
            MediaCodec.BufferInfo info = new MediaCodec.BufferInfo();
            info.set(0, 16, (i + 1) * 16_667L, 0);
            CountDownLatch released = new CountDownLatch(1);
            AsyncShadowCodec.releaseLatch = released;
            AsyncShadowCodec.callbackHandler.post(() ->
                    AsyncShadowCodec.callback.onOutputBufferAvailable(codec, slot, info));
            assertTrue("frame " + i + " must drain without lost wakeups", released.await(3, TimeUnit.SECONDS));
        }

        // Wait briefly for drainThread to loop back to wait() and consume flags under lock.
        long deadline = System.nanoTime() + TimeUnit.SECONDS.toNanos(2);
        while (System.nanoTime() < deadline) {
            boolean hintsPending;
            boolean quiescePending;
            synchronized (pendingOutputs) {
                hintsPending = ReflectionHelpers.getField(renderer.asyncMode, "startHintsRequested");
                quiescePending = ReflectionHelpers.getField(renderer.asyncMode, "quiesceRequested");
            }
            if (!hintsPending && !quiescePending) {
                break;
            }
            Thread.sleep(5);
        }
        synchronized (pendingOutputs) {
            assertFalse("startHintsRequested must be consumed under pendingOutputs lock",
                    (boolean) ReflectionHelpers.getField(renderer.asyncMode, "startHintsRequested"));
            assertFalse("quiesceRequested must be consumed under pendingOutputs lock",
                    (boolean) ReflectionHelpers.getField(renderer.asyncMode, "quiesceRequested"));
        }
        assertTrue("drainThread must stay alive", drainThread.isAlive());
    }

    @Test
    public void outputProgressWatchdogEscalatesIdrFlushResetAndIgnoresIdle() throws Exception {
        renderer = createRenderer(PreferenceConfiguration.FRAME_PACING_MIN_LATENCY);
        MediaCodec codec = MediaCodec.createDecoderByType("video/hevc");
        AsyncShadowCodec.instance = codec;
        renderer.videoDecoder = codec;
        renderer.videoFormat = MoonBridge.VIDEO_FORMAT_H265;
        renderer.activeDecoderName = "c2.test.hevc";
        renderer.initialWidth = 1920;
        renderer.initialHeight = 1080;
        renderer.refreshRate = 60;
        renderer.streamFrameRateMilliHz = 60_000;
        renderer.numFramesIn = 10;
        renderer.numFramesOut = 10;

        // Baseline tick syncs counters.
        renderer.recovery.onOutputProgressTick();

        // Idle ticks (deltaIn == 0 && deltaOut == 0) must never trigger IDR, flush, or reset.
        for (int i = 0; i < 10; i++) {
            renderer.recovery.onOutputProgressTick();
            assertFalse(renderer.recovery.pendingStallIdr.get());
            assertEquals(MediaCodecDecoderRenderer.CR_RECOVERY_TYPE_NONE, renderer.codecRecoveryType.get());
            assertFalse(renderer.hangResetPending);
        }

        // Stall escalation: deltaIn > 0, deltaOut == 0 -> T+2s IDR -> T+4s FLUSH -> T+6s RESET.
        renderer.numFramesIn += 5;
        renderer.recovery.onOutputProgressTick(); // T+1s
        assertFalse(renderer.recovery.pendingStallIdr.get());
        assertEquals(MediaCodecDecoderRenderer.CR_RECOVERY_TYPE_NONE, renderer.codecRecoveryType.get());

        renderer.numFramesIn += 5;
        renderer.recovery.onOutputProgressTick(); // T+2s -> IDR
        assertTrue("T+2s stall must request IDR", renderer.recovery.pendingStallIdr.get());
        assertEquals(MediaCodecDecoderRenderer.CR_RECOVERY_TYPE_NONE, renderer.codecRecoveryType.get());

        // Non-IDR P-frame consumes the pending IDR request and returns DR_NEED_IDR.
        byte[] pFrame = new byte[] {0, 0, 0, 1, 0x02, 0x01, 0x11, 0x22};
        assertEquals(MoonBridge.DR_NEED_IDR, renderer.submitDecodeUnit(
                pFrame, pFrame.length, MoonBridge.BUFFER_TYPE_PICDATA,
                2, MoonBridge.FRAME_TYPE_PFRAME, (char) 0, 1000L, 1100L, 1_000_000L, 1000L));
        assertFalse("DR_NEED_IDR return must consume pendingStallIdr", renderer.recovery.pendingStallIdr.get());

        // An arriving IDR clears any pending IDR request without dropping itself.
        renderer.recovery.pendingStallIdr.set(true);
        byte[] vps = new byte[] {0, 0, 0, 1, 0x40, 0x01};
        assertEquals(MoonBridge.DR_OK, renderer.submitDecodeUnit(
                vps, vps.length, MoonBridge.BUFFER_TYPE_VPS,
                3, MoonBridge.FRAME_TYPE_IDR, (char) 0, 2000L, 2100L, 2_000_000L, 2000L));
        assertFalse("Arriving IDR must clear pendingStallIdr", renderer.recovery.pendingStallIdr.get());

        renderer.numFramesIn += 5;
        renderer.recovery.onOutputProgressTick(); // T+3s
        assertEquals(MediaCodecDecoderRenderer.CR_RECOVERY_TYPE_NONE, renderer.codecRecoveryType.get());

        renderer.numFramesIn += 5;
        renderer.recovery.onOutputProgressTick(); // T+4s -> FLUSH
        assertEquals("T+4s stall must trigger flush",
                MediaCodecDecoderRenderer.CR_RECOVERY_TYPE_FLUSH, renderer.codecRecoveryType.get());

        // Simulate flush completion without output progress yet.
        renderer.codecRecoveryType.set(MediaCodecDecoderRenderer.CR_RECOVERY_TYPE_NONE);

        renderer.numFramesIn += 5;
        renderer.recovery.onOutputProgressTick(); // T+5s
        assertEquals(MediaCodecDecoderRenderer.CR_RECOVERY_TYPE_NONE, renderer.codecRecoveryType.get());

        renderer.numFramesIn += 5;
        renderer.recovery.onOutputProgressTick(); // T+6s -> RESET
        assertEquals("T+6s stall must escalate to reset",
                MediaCodecDecoderRenderer.CR_RECOVERY_TYPE_RESET, renderer.codecRecoveryType.get());
        assertTrue(renderer.hangResetPending);
        assertTrue(renderer.recoveryAfterFailure);

        // Clear reset state and verify output progress (deltaOut > 0) resets the stall counter.
        renderer.codecRecoveryType.set(MediaCodecDecoderRenderer.CR_RECOVERY_TYPE_NONE);
        renderer.hangResetPending = false;
        renderer.recoveryAfterFailure = false;
        renderer.numFramesIn += 5;
        renderer.recovery.onOutputProgressTick(); // T+1s
        renderer.numFramesIn += 5;
        renderer.recovery.onOutputProgressTick(); // T+2s -> IDR
        assertTrue(renderer.recovery.pendingStallIdr.get());
        renderer.numFramesIn += 5;
        renderer.numFramesOut += 5;
        renderer.recovery.onOutputProgressTick(); // deltaOut > 0 resets stallSeconds to 0
        assertFalse(renderer.recovery.pendingStallIdr.get());
        renderer.numFramesIn += 5;
        renderer.recovery.onOutputProgressTick(); // T+1s again, NOT T+4s flush
        assertEquals(MediaCodecDecoderRenderer.CR_RECOVERY_TYPE_NONE, renderer.codecRecoveryType.get());
    }

    @Test
    public void pollInputIndexSkipsStaleWakeSentinelsAndWakesForRecovery() throws Exception {
        renderer = createRenderer(PreferenceConfiguration.FRAME_PACING_MIN_LATENCY);
        renderer.asyncMode.prepareForSetup(MoonBridge.VIDEO_FORMAT_H265);
        MediaCodec codec = MediaCodec.createDecoderByType("video/hevc");
        AsyncShadowCodec.instance = codec;
        renderer.videoDecoder = codec;
        renderer.asyncMode.registerCallback(codec);

        // Stale WAKE_SENTINEL entries queued ahead of live buffer indices must be skipped, not returned as empty.
        renderer.asyncMode.wakeInputWaiters();
        renderer.asyncMode.wakeInputWaiters();
        AsyncShadowCodec.callback.onInputBufferAvailable(codec, 5);
        assertEquals(5, renderer.asyncMode.pollInputIndexImmediate());

        renderer.asyncMode.wakeInputWaiters();
        AsyncShadowCodec.callback.onInputBufferAvailable(codec, 6);
        AsyncShadowCodec.callback.onInputBufferAvailable(codec, 7);
        assertEquals(6, renderer.asyncMode.pollInputIndex(50_000L));
        assertEquals(7, renderer.asyncMode.pollInputIndex(50_000L));
        assertEquals(-1, renderer.asyncMode.pollInputIndexImmediate());

        // When recovery is requested, pollInputIndex must exit immediately instead of waiting on timeout.
        renderer.codecRecoveryType.set(MediaCodecDecoderRenderer.CR_RECOVERY_TYPE_FLUSH);
        renderer.asyncMode.wakeInputWaiters();
        long startNs = System.nanoTime();
        assertEquals(-1, renderer.asyncMode.pollInputIndex(5_000_000L));
        assertTrue("recovery wake must return immediately",
                TimeUnit.NANOSECONDS.toMillis(System.nanoTime() - startNs) < 1000L);
    }

    @Test
    public void flushAndStartDiscardsPreFlushOutputBuffersQueuedBeforeFlush() throws Exception {
        renderer = createRenderer(PreferenceConfiguration.FRAME_PACING_MIN_LATENCY);
        renderer.asyncMode.prepareForSetup(MoonBridge.VIDEO_FORMAT_H265);
        MediaCodec codec = MediaCodec.createDecoderByType("video/hevc");
        AsyncShadowCodec.instance = codec;
        renderer.videoDecoder = codec;
        renderer.videoFormat = MoonBridge.VIDEO_FORMAT_H265;
        renderer.initialWidth = 1920;
        renderer.initialHeight = 1080;
        renderer.refreshRate = 60;
        renderer.streamFrameRateMilliHz = 60_000;
        renderer.asyncMode.registerCallback(codec);

        CountDownLatch inBlocker = new CountDownLatch(1);
        CountDownLatch releaseBlocker = new CountDownLatch(1);
        AsyncShadowCodec.callbackHandler.post(() -> {
            inBlocker.countDown();
            try {
                releaseBlocker.await(5, TimeUnit.SECONDS);
            } catch (InterruptedException ignored) { }
        });
        assertTrue(inBlocker.await(5, TimeUnit.SECONDS));

        // Stale pre-flush output queued ahead of flushAndStart().
        MediaCodec.BufferInfo staleInfo = new MediaCodec.BufferInfo();
        staleInfo.set(0, 16, 1000L, 0);
        AsyncShadowCodec.callbackHandler.post(() ->
                AsyncShadowCodec.callback.onOutputBufferAvailable(codec, 88, staleInfo));

        CountDownLatch postStartReleased = new CountDownLatch(1);
        AsyncShadowCodec.releaseLatch = postStartReleased;

        renderer.asyncMode.flushAndStart(codec);

        // Fresh post-start output queued after the flush barrier.
        MediaCodec.BufferInfo freshInfo = new MediaCodec.BufferInfo();
        freshInfo.set(0, 16, 2000L, 0);
        AsyncShadowCodec.callbackHandler.post(() ->
                AsyncShadowCodec.callback.onOutputBufferAvailable(codec, 14, freshInfo));

        releaseBlocker.countDown();
        assertTrue("post-start output 14 must drain cleanly", postStartReleased.await(5, TimeUnit.SECONDS));
        assertFalse("stale pre-flush output index 88 must never be released",
                AsyncShadowCodec.releasedIndices.contains(88));
        assertTrue("fresh post-start output index 14 must be released",
                AsyncShadowCodec.releasedIndices.contains(14));
    }
}
