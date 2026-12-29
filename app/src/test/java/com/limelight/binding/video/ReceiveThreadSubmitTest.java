package com.limelight.binding.video;

import static org.junit.Assert.assertEquals;
import static org.junit.Assert.assertFalse;
import static org.junit.Assert.assertNotNull;
import static org.junit.Assert.assertTrue;

import android.app.Activity;
import android.app.Application;
import android.graphics.SurfaceTexture;
import android.media.MediaCodec;
import android.media.MediaCodecInfo;
import android.media.MediaCrypto;
import android.media.MediaFormat;
import android.view.Surface;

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
import org.robolectric.shadows.ShadowBuild;
import org.robolectric.shadows.ShadowMediaCodec;
import org.robolectric.shadows.ShadowSystemClock;
import org.robolectric.util.ReflectionHelpers;
import org.robolectric.util.ReflectionHelpers.ClassParameter;

import java.nio.ByteBuffer;
import java.time.Duration;
import java.util.List;
import java.util.concurrent.CopyOnWriteArrayList;
import java.util.concurrent.atomic.AtomicInteger;
import java.util.concurrent.locks.LockSupport;

/**
 * With direct submit a frame is submitted on the thread that reads the video socket. A decoder with
 * no free input buffer must not hold it: the call returns within the receive bound, the worker
 * thread does the waiting, and the hang detection still ends a really hung decoder (there).
 */
@RunWith(RobolectricTestRunner.class)
@Config(sdk = 34, application = Application.class,
        shadows = {ReceiveThreadSubmitTest.StallingCodec.class, com.limelight.PcViewLifecycleTest.NoNativeMoonBridge.class},
        instrumentedPackages = "com.limelight.nvstream.jni")
public class ReceiveThreadSubmitTest {
    static final String WORKER = "InputSubmit";

    /** A decoder whose input buffers are busy until a test frees them. */
    @Implements(MediaCodec.class)
    public static class StallingCodec extends ShadowMediaCodec {
        static volatile boolean free;
        // Only charge the requested timeout up to the scripted release time. Excludes IPC and copy costs.
        static long remainingUs;
        static long occupiedUs;
        /** Each try of the worker takes a second of the simulated clock: the 5 s hang limit passes in a few. */
        static volatile boolean hung;
        static final AtomicInteger receiveThreadTries = new AtomicInteger();
        static final AtomicInteger workerTries = new AtomicInteger();
        static final List<Integer> queuedSizes = new CopyOnWriteArrayList<>();
        static final List<String> queueThreads = new CopyOnWriteArrayList<>();

        @Implementation public void configure(MediaFormat format, Surface surface, MediaCrypto crypto, int flags) {}
        @Implementation public void start() {}
        @Implementation public int dequeueInputBuffer(long timeoutUs) {
            if (free) return 0;
            if (Thread.currentThread().getName().equals(WORKER)) {
                workerTries.incrementAndGet();
                if (remainingUs <= timeoutUs) {
                    ShadowSystemClock.advanceBy(Duration.ofNanos(remainingUs * 1000));
                    free = true;
                    return 0;
                }
                // Unless a test wants the hang, the simulated clock stands still here: however late a
                // busy machine lets the test free a buffer, the hang limit has not passed.
                if (hung) ShadowSystemClock.advanceBy(Duration.ofMillis(1000));
                else LockSupport.parkNanos(1_000_000);
            } else {
                receiveThreadTries.incrementAndGet();
                long elapsed = Math.min(timeoutUs, remainingUs);
                occupiedUs += elapsed;
                remainingUs -= elapsed;
                ShadowSystemClock.advanceBy(Duration.ofNanos(elapsed * 1000));
                if (remainingUs == 0) {
                    free = true;
                    return 0;
                }
            }
            return MediaCodec.INFO_TRY_AGAIN_LATER;
        }
        @Implementation public ByteBuffer getInputBuffer(int index) {
            return ByteBuffer.allocate(4096);
        }
        @Implementation public MediaCodecInfo getCodecInfo() {
            return null;
        }
        @Implementation public void queueInputBuffer(int index, int offset, int size, long timeUs, int flags) {
            queuedSizes.add(size);
            queueThreads.add(Thread.currentThread().getName());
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
        StallingCodec.free = false;
        StallingCodec.remainingUs = Long.MAX_VALUE;
        StallingCodec.occupiedUs = 0;
        StallingCodec.hung = false;
        StallingCodec.receiveThreadTries.set(0);
        StallingCodec.workerTries.set(0);
        StallingCodec.queuedSizes.clear();
        StallingCodec.queueThreads.clear();
        activity = Robolectric.buildActivity(Activity.class).create();
        texture = new SurfaceTexture(0);
        surface = new Surface(texture);
        frame = 1;

        ShadowBuild.setModel("Pixel 8");
        PreferenceConfiguration prefs = new PreferenceConfiguration();
        prefs.videoFormat = PreferenceConfiguration.FormatOption.FORCE_HEVC;
        prefs.bitrate = 20_000;
        renderer = new MediaCodecDecoderRenderer(activity.get(), prefs, null, 0, false, false, "", null);
        ReflectionHelpers.setField(renderer, "streamFrameRateMilliHz", 60_000);
        ReflectionHelpers.setField(renderer, "renderTarget", surface);
        ReflectionHelpers.setField(renderer, "videoFormat", MoonBridge.VIDEO_FORMAT_H265);
        MediaFormat format = MediaFormat.createVideoFormat("video/hevc", 1920, 1080);
        MediaCodecInfo info = MediaCodecInfoBuilder.newBuilder().setName("c2.android.hevc.decoder").build();
        ReflectionHelpers.callInstanceMethod(renderer, "tryConfigureDecoder",
                ClassParameter.from(MediaCodecInfo.class, info),
                ClassParameter.from(MediaFormat.class, format),
                ClassParameter.from(boolean.class, true));
        ReflectionHelpers.setField(renderer, "inputSpacer", null);
        // A P-frame: the first one a stream sees needs no parameter sets here.
        ReflectionHelpers.setField(renderer, "lastFrameNumber", 1);
        renderer.enableSubmitHandoff();
    }

    @After
    public void tearDown() {
        StallingCodec.free = true;
        renderer.prepareForStop();
        renderer.cleanup();
        surface.release();
        texture.release();
        activity.close();
    }

    private int submitPFrame() {
        return submitPFrame(200);
    }

    private int submitPFrame(int size) {
        frame++;
        byte[] picture = new byte[size];
        picture[3] = 1;
        return renderer.submitDecodeUnit(picture, picture.length, MoonBridge.BUFFER_TYPE_PICDATA, frame,
                MoonBridge.FRAME_TYPE_PFRAME, (char) 0, frame * 16_000L, frame * 16_000L, frame * 16_000_000L,
                frame * 16_000L);
    }

    private int submitIdrPicture() {
        frame++;
        byte[] picture = new byte[200];
        picture[3] = 1;
        return renderer.submitDecodeUnit(picture, picture.length, MoonBridge.BUFFER_TYPE_PICDATA, frame,
                MoonBridge.FRAME_TYPE_IDR, (char) 0, frame * 16_000L, frame * 16_000L, frame * 16_000_000L,
                frame * 16_000L);
    }

    private static void await(java.util.function.BooleanSupplier condition, String what) throws InterruptedException {
        long deadline = System.nanoTime() + 20_000_000_000L;
        while (!condition.getAsBoolean() && System.nanoTime() < deadline) Thread.sleep(1);
        assertTrue(what, condition.getAsBoolean());
    }

    @Test
    public void shortDelayStaysInPlace() {
        StallingCodec.remainingUs = 500;
        assertEquals(MoonBridge.DR_OK, submitPFrame());
        assertEquals(500, StallingCodec.occupiedUs);
        assertEquals(0, renderer.telemetry.inputPressure.copies.get());
        assertEquals(List.of(Thread.currentThread().getName()), StallingCodec.queueThreads);
    }

    @Test
    public void delayedAdmission() throws Exception {
        StallingCodec.remainingUs = 2000;
        assertEquals(MoonBridge.DR_OK, submitPFrame());
        await(() -> !renderer.submitHandoff.busy(), "drain");
        assertEquals(1000, StallingCodec.occupiedUs);
        assertEquals(List.of(WORKER), StallingCodec.queueThreads);
        assertEquals(1, renderer.telemetry.inputPressure.copies.get());
        assertEquals(1, renderer.telemetry.inputPressure.misses.get());
        assertEquals(1, renderer.telemetry.inputPressure.missMs.get());
        assertEquals(1, renderer.telemetry.inputPressure.fetchMs.get());
    }

    @Test
    public void starvationAndRecovery() throws Exception {
        assertEquals(MoonBridge.DR_OK, submitPFrame());
        await(() -> StallingCodec.workerTries.get() > 0, "worker waiting");
        for (int i = 1; i <= 7; i++) assertEquals(MoonBridge.DR_OK, submitPFrame(200 + i));
        int depth = ReflectionHelpers.getField(renderer.submitHandoff, "queuedFrames");
        StallingCodec.free = true;
        await(() -> !renderer.submitHandoff.busy(), "drain");
        assertEquals(MoonBridge.DR_OK, submitPFrame());
        assertEquals(1000, StallingCodec.occupiedUs);
        assertEquals(7, depth);
        assertEquals(8, renderer.telemetry.inputPressure.copies.get());
        assertEquals(1, renderer.telemetry.inputPressure.misses.get());
        assertEquals(List.of(200, 201, 202, 203, 204, 205, 206, 207, 200), StallingCodec.queuedSizes);
        assertEquals(9, StallingCodec.queueThreads.size());
        for (int i = 0; i < 8; i++) assertEquals(WORKER, StallingCodec.queueThreads.get(i));
        assertEquals(Thread.currentThread().getName(), StallingCodec.queueThreads.get(8));
        assertEquals(0, drops());
    }

    @Test
    public void aDecoderWithoutAFreeBufferDoesNotHoldTheReceiveThread() throws Exception {
        long startNs = System.nanoTime();
        assertEquals(MoonBridge.DR_OK, submitPFrame());
        long tookMs = (System.nanoTime() - startNs) / 1_000_000;
        assertEquals(1, StallingCodec.receiveThreadTries.get());
        assertTrue("took " + tookMs + " ms", tookMs < 1000);
        assertTrue(StallingCodec.queuedSizes.isEmpty());

        // The worker goes on trying for as long as it takes this thread to come back.
        await(() -> StallingCodec.workerTries.get() > 10, "the worker keeps trying");
        // A second frame behind it returns at once too, and the buffer's coming frees both, in order.
        assertEquals(MoonBridge.DR_OK, submitPFrame());
        StallingCodec.free = true;
        await(() -> StallingCodec.queuedSizes.size() == 2, "both frames reach the decoder");
        assertEquals(0, drops());
    }

    @Test
    public void aDecoderWithABufferIsSubmittedInPlace() {
        StallingCodec.free = true;
        assertEquals(MoonBridge.DR_OK, submitPFrame());
        assertEquals(0, StallingCodec.occupiedUs);
        assertEquals(0, renderer.telemetry.inputPressure.copies.get());
        assertFalse(renderer.submitHandoff.busy());
        assertEquals(1, StallingCodec.queuedSizes.size());
        assertEquals(0, StallingCodec.receiveThreadTries.get());
    }

    @Test
    public void aKeyFrameNeedingTwoBuffersIsTakenByTheWorkerEvenWithAFreeDecoder() throws Exception {
        // The first key frame after a configure sends its parameter sets in a buffer of their own,
        // then the picture: a second wait that could not be handed over half way through.
        StallingCodec.free = true;
        assertEquals(MoonBridge.DR_OK, submitIdrPicture());
        await(() -> StallingCodec.queuedSizes.size() == 2, "the parameter sets and the picture reach the decoder");
        assertEquals(0, StallingCodec.receiveThreadTries.get());
        assertEquals(List.of(WORKER, WORKER), StallingCodec.queueThreads);
    }

    @Test
    public void aUnitWithoutItsDataIsDroppedWithAKeyFrameRequestNotSubmittedAsZeros() throws Exception {
        // The engine's call with neither an array nor a picture in place: nothing to copy for the worker.
        frame++;
        assertEquals(MoonBridge.DR_NEED_IDR, renderer.submitDecodeUnit(null, 200, MoonBridge.BUFFER_TYPE_PICDATA,
                frame, MoonBridge.FRAME_TYPE_PFRAME, (char) 0, 1, 1, 1, 1));
        assertEquals(1, drops());
        StallingCodec.free = true;
        Thread.sleep(50);
        assertTrue("no zeros reach the decoder", StallingCodec.queuedSizes.isEmpty());
    }

    @Test
    public void aReallyHungDecoderStillEndsInTheHangDetectionOnTheWorker() throws Exception {
        StallingCodec.hung = true;
        assertEquals(MoonBridge.DR_OK, submitPFrame());
        // The worker waits out the hang limit counted from the receive thread's first try: its reset
        // is requested as the detection did on the receive thread, which is back reading packets.
        AtomicInteger recovery = ReflectionHelpers.getField(renderer, "codecRecoveryType");
        await(() -> recovery.get() != 0, "the hang detection asks for the reset");
        assertEquals(3, recovery.get());
        SubmitHandoff<?> handoff = ReflectionHelpers.getField(renderer, "submitHandoff");
        await(handoff::takeKeyGapPeek, "the failed unit makes the hand-off wait for a key frame");
        // The frame that reached the decoder's path is no drop; the next one is, with the news.
        assertEquals(0, drops());
        assertEquals(MoonBridge.DR_NEED_IDR, submitPFrame());
        assertEquals(1, drops());
        assertFalse(StallingCodec.queuedSizes.contains(200));
        assertNotNull(ReflectionHelpers.getField(renderer, "submitHandoff"));
    }

    private long drops() {
        SubmitHandoff<?> handoff = ReflectionHelpers.getField(renderer, "submitHandoff");
        return handoff.drops();
    }
}
