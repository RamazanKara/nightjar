package com.limelight.binding.audio;

import android.app.Application;

import org.junit.Test;
import org.junit.runner.RunWith;
import org.robolectric.RobolectricTestRunner;
import org.robolectric.annotation.Config;
import org.robolectric.util.ReflectionHelpers;

import static com.limelight.binding.audio.AndroidAudioRenderer.NATIVE_DIRECT_DONE;
import static com.limelight.binding.audio.AndroidAudioRenderer.NATIVE_DIRECT_DRIFT_TRIMMED;
import static com.limelight.binding.audio.AndroidAudioRenderer.NATIVE_DIRECT_FALLBACK;
import static com.limelight.binding.audio.AndroidAudioRenderer.NATIVE_DIRECT_LATE_DROPPED;
import static com.limelight.binding.audio.AndroidAudioRenderer.NATIVE_DIRECT_LATE_SKIPPED;
import static com.limelight.binding.audio.AndroidAudioRenderer.NATIVE_DIRECT_STALLED;
import static com.limelight.binding.audio.AndroidAudioRenderer.NATIVE_DIRECT_STOPPED;
import static org.junit.Assert.*;

/**
 * Unit tests for the stereo AAudio direct-pointer path: the consolidated single-JNI
 * {@code nativeAudioDirectSubmit} crossing (late skip, late drop, drift trim, fallback, echo ms,
 * and stall/reopen parity), plus the forwarded {@code pendingAudioMs} on the short[] path.
 */
@RunWith(RobolectricTestRunner.class)
@Config(sdk = 29, application = Application.class)
public class AndroidAudioDirectTest {

    static long pack(int status, int queuedFrames, int echoMs) {
        return (status & 0xFFL)
                | ((queuedFrames & 0xFFFFFFFFL) << 8)
                | ((echoMs & 0xFFFFFFL) << 40);
    }

    private static final class DirectHarness extends AndroidAudioRenderer {
        int aborts;
        @Override void abortNativeAudio() { aborts++; }
        int pendingMsCalls;
        int checkCalls;
        int directWriteCalls;
        int directFramesWritten;
        int shortWriteCalls;
        short[] lastRetrySamples;
        int copyHeadCalls;
        int submitCalls;
        int arraySubmitCalls;
        int reopenCalls;
        int fallbackCalls;
        int nativeGainCalls;
        long lastNativeGainHandle;
        float lastNativeGain = -1.0f;
        float lastSubmitGain = -1.0f;
        final java.util.List<Float> nativeGainHistory = new java.util.ArrayList<>();
        String reopenReason;
        String fallbackReason;
        boolean reopenSucceeds = true;
        boolean fallbackSucceeds = true;
        long packedResult = pack(NATIVE_DIRECT_DONE, 480, 0);
        long arrayPackedResult = pack(NATIVE_DIRECT_DONE, 480, 0);
        long lastHandle;
        long lastPcmPtr;
        int lastFrames;
        int lastPendingMs = -999;
        int lastReserveFrames;
        int lastLateBoundMs;
        int lastTrimAfterMs;
        boolean lastWantEchoMs;
        boolean lastNeedsFallback;
        long lastArrayHandle;
        short[] lastArraySamples;
        int lastArrayLength;
        int lastArrayPendingMs = -999;
        int lastArrayReserveFrames;
        int lastArrayLateBoundMs;
        int lastArrayTrimAfterMs;
        boolean lastArrayNeedsFallback;
        long nativeDriftAboveFrames;
        boolean simulateSharedNativePolicy;
        short[] directPcm;
        int queuedFrames = 480;
        boolean skipLate;
        int directWriteResult = NATIVE_WRITE_DONE;
        long now = 1000L;
        boolean headphonesActive;

        DirectHarness() {
            super(null, false, new HeadphoneSink() {
                @Override public boolean write(short[] pcm, int length, float volume) { return true; }
                @Override public boolean active() { return false; }
            });
        }

        DirectHarness(HeadphoneSink sink) {
            super(null, false, sink);
        }

        void configureAAudioStereo() {
            ReflectionHelpers.setField(this, "nativeAudio", 1L);
            ReflectionHelpers.setField(this, "channels", 2);
            ReflectionHelpers.setField(this, "sampleRate", 48000);
            ReflectionHelpers.setField(this, "reserveFrames", 960);
            ReflectionHelpers.setField(this, "bufferPolicy", new AudioBufferPolicy(192, 768, 384, 0, 0));
            ReflectionHelpers.setField(this, "lastBufferCheckMs", Long.MAX_VALUE);
            ReflectionHelpers.setField(this, "nextDropReportAt", Long.MAX_VALUE);
        }

        @Override int pendingAudioMs() {
            pendingMsCalls++;
            return 0;
        }

        @Override int outputQueuedFrames() {
            return queuedFrames;
        }

        @Override int checkLateAndQueuedNativeAudio(int frames, int pendingFrames) {
            checkCalls++;
            return skipLate ? -1 : queuedFrames;
        }

        @Override long submitDirectNativeAudio(long handle, long pcmPtr, int frames, int pendingMs,
                                               int reserveFrames, int lateBoundMs, int trimAfterMs,
                                               boolean wantEchoMs, boolean needsFallback, float gain) {
            submitCalls++;
            lastSubmitGain = gain;
            lastHandle = handle;
            lastPcmPtr = pcmPtr;
            lastFrames = frames;
            lastPendingMs = pendingMs;
            lastReserveFrames = reserveFrames;
            lastLateBoundMs = lateBoundMs;
            lastTrimAfterMs = trimAfterMs;
            lastWantEchoMs = wantEchoMs;
            lastNeedsFallback = needsFallback;
            if (simulateSharedNativePolicy) {
                return simulateSubmit(frames, pendingMs, reserveFrames, trimAfterMs);
            }
            return packedResult;
        }

        @Override long submitArrayNativeAudio(long handle, short[] samples, int length, int pendingMs,
                                              int reserveFrames, int lateBoundMs, int trimAfterMs,
                                              boolean needsFallback) {
            arraySubmitCalls++;
            lastArrayHandle = handle;
            lastArraySamples = samples;
            lastArrayLength = length;
            lastArrayPendingMs = pendingMs;
            lastArrayReserveFrames = reserveFrames;
            lastArrayLateBoundMs = lateBoundMs;
            lastArrayTrimAfterMs = trimAfterMs;
            lastArrayNeedsFallback = needsFallback;
            if (simulateSharedNativePolicy) {
                int frames = channels > 0 ? length / channels : 0;
                return simulateSubmit(frames, pendingMs, reserveFrames, trimAfterMs);
            }
            return arrayPackedResult;
        }

        private long simulateSubmit(int frames, int pendingMs, int reserveFrames, int trimAfterMs) {
            int pendingFrames = (int)((long)Math.max(0, pendingMs) * sampleRate / 1000);
            int queued = queuedFrames;
            int reserved = Math.max(0, reserveFrames);
            if (frames <= 0 || sampleRate <= 0) return pack(NATIVE_DIRECT_DONE, queued, 0);
            long excess = (long)Math.max(0, pendingFrames) + Math.max(0, queued) - reserved;
            if (excess <= frames) {
                nativeDriftAboveFrames = 0;
                return pack(NATIVE_DIRECT_DONE, queued, 0);
            }
            nativeDriftAboveFrames += frames;
            long threshold = (long)sampleRate * trimAfterMs / 1000;
            if (nativeDriftAboveFrames < threshold) return pack(NATIVE_DIRECT_DONE, queued, 0);
            nativeDriftAboveFrames = 0;
            return pack(NATIVE_DIRECT_DRIFT_TRIMMED, queued, 0);
        }

        @Override int writeNativeAudioDirect(long pcmPtr, int frames) {
            directWriteCalls++;
            directFramesWritten += frames;
            return directWriteResult;
        }

        @Override int writeNativeAudio(short[] audioData, int length) {
            shortWriteCalls++;
            lastRetrySamples = java.util.Arrays.copyOf(audioData, length);
            return NATIVE_WRITE_DONE;
        }

        @Override void copyNativeShorts(long pcmPtr, short[] dst, int count) {
            copyHeadCalls++;
            if (directPcm != null) {
                System.arraycopy(directPcm, 0, dst, 0, Math.min(count, directPcm.length));
            }
        }

        @Override boolean reopenAudio(String reason) {
            reopenCalls++;
            reopenReason = reason;
            if (!reopenSucceeds) return false;
            ReflectionHelpers.setField(this, "nativeAudio", 2L);
            return true;
        }

        @Override boolean fallbackToAudioTrack(String reason) {
            fallbackCalls++;
            fallbackReason = reason;
            if (fallbackSucceeds) {
                ReflectionHelpers.setField(this, "nativeAudio", 0L);
                ReflectionHelpers.setField(this, "bufferPolicy", null);
            }
            return fallbackSucceeds;
        }

        @Override long uptimeMillis() {
            return now;
        }

        @Override void setNativeLocalGain(long handle, float gain) {
            nativeGainCalls++;
            lastNativeGainHandle = handle;
            lastNativeGain = gain;
            nativeGainHistory.add(gain);
        }
    }

    @Test
    public void directPathSubmitsStereoAAudioInOneJniWithoutPendingJniOrShortArrayCopy() {
        DirectHarness renderer = new DirectHarness();
        renderer.configureAAudioStereo();
        assertEquals(1, renderer.playDecodedAudioDirect(0x1234L, 480, 5));
        assertEquals(0, renderer.pendingMsCalls);
        assertEquals(1, renderer.submitCalls);
        assertEquals(0, renderer.checkCalls);
        assertEquals(0, renderer.directWriteCalls);
        assertEquals(0, renderer.shortWriteCalls);
        assertEquals(1L, renderer.lastHandle);
        assertEquals(0x1234L, renderer.lastPcmPtr);
        assertEquals(240, renderer.lastFrames);
        assertEquals(5, renderer.lastPendingMs);
        assertEquals(960, renderer.lastReserveFrames);
        assertEquals(AudioBufferPolicy.LATE_BOUND_MS, renderer.lastLateBoundMs);
        assertEquals(AudioBufferPolicy.DriftTrim.TRIM_AFTER_MS, renderer.lastTrimAfterMs);
        assertFalse(renderer.lastWantEchoMs);
        assertFalse(renderer.lastNeedsFallback);
        ReflectionHelpers.setField(renderer, "nativeAudio", 0L);
    }

    @Test
    public void directPathReturnsNegativeOneWhenAAudioInactiveOrInvalidChannelsAndSubmitsSurround() {
        DirectHarness renderer = new DirectHarness();
        // nativeAudio == 0 -> -1 (caller stops trying direct).
        assertEquals(-1, renderer.playDecodedAudioDirect(0x1234L, 480, 0));
        renderer.configureAAudioStereo();
        // channels <= 0 -> -1 with zero native submissions.
        ReflectionHelpers.setField(renderer, "channels", 0);
        assertEquals(-1, renderer.playDecodedAudioDirect(0x1234L, 480, 0));
        ReflectionHelpers.setField(renderer, "channels", -1);
        assertEquals(-1, renderer.playDecodedAudioDirect(0x1234L, 480, 0));
        assertEquals(0, renderer.submitCalls);

        // 5.1 surround (6 channels) submits length / 6 frames directly via AAudio.
        ReflectionHelpers.setField(renderer, "channels", 6);
        assertEquals(1, renderer.playDecodedAudioDirect(0x2345L, 1440, 3));
        assertEquals(1, renderer.submitCalls);
        assertEquals(0x2345L, renderer.lastPcmPtr);
        assertEquals(240, renderer.lastFrames);
        assertEquals(3, renderer.lastPendingMs);

        // 7.1 surround (8 channels) submits length / 8 frames directly via AAudio.
        ReflectionHelpers.setField(renderer, "channels", 8);
        assertEquals(1, renderer.playDecodedAudioDirect(0x3456L, 1920, 4));
        assertEquals(2, renderer.submitCalls);
        assertEquals(0x3456L, renderer.lastPcmPtr);
        assertEquals(240, renderer.lastFrames);
        assertEquals(4, renderer.lastPendingMs);
        ReflectionHelpers.setField(renderer, "nativeAudio", 0L);
    }

    @Test
    public void localVolumeAndMuteUseDirectAtSteadyGainAndRampOnChanges() {
        DirectHarness renderer = new DirectHarness();
        renderer.configureAAudioStereo();

        // Default 100% unmuted stays on direct AAudio fast path with zero overhead.
        assertEquals(1.0f, renderer.getLocalVolume(), 0.0001f);
        assertFalse(renderer.isLocalMuted());
        assertEquals(1.0f, renderer.effectiveLocalGain(), 0.0001f);
        assertEquals(1, renderer.playDecodedAudioDirect(0x1234L, 480, 2));
        assertEquals(1, renderer.submitCalls);

        // Lowering local volume to 50% transiently falls back to short[] (0) and ramps smoothly.
        renderer.setLocalVolume(0.5f);
        assertEquals(0.5f, renderer.effectiveLocalGain(), 0.0001f);
        assertEquals(0, renderer.playDecodedAudioDirect(0x1234L, 480, 2));
        short[] pcm = new short[480];
        java.util.Arrays.fill(pcm, (short) 20000);
        renderer.playDecodedAudio(pcm, 480, 2);
        assertEquals(1, renderer.arraySubmitCalls);
        // First frame started near prior gain (1.0), final frame reached target gain (0.5).
        assertEquals(20000, renderer.lastArraySamples[0]);
        assertEquals(10000, renderer.lastArraySamples[478]);
        assertEquals(10000, renderer.lastArraySamples[479]);
        // Caller's input PCM buffer stays unmutated.
        assertEquals(20000, pcm[479]);
        assertEquals(1, renderer.playDecodedAudioDirect(0x1234L, 480, 2));
        assertEquals(0.5f, renderer.lastSubmitGain, 0.0f);

        // Muting ramps to silence (0), then sustained mute writes all zeros.
        renderer.setLocalMuted(true);
        assertEquals(0.0f, renderer.effectiveLocalGain(), 0.0001f);
        assertEquals(0, renderer.playDecodedAudioDirect(0x1234L, 480, 2));
        renderer.playDecodedAudio(pcm, 480, 2);
        assertEquals(0, renderer.lastArraySamples[478]);
        assertEquals(0, renderer.lastArraySamples[479]);
        renderer.playDecodedAudio(pcm, 480, 2);
        for (int i = 0; i < 480; i++) {
            assertEquals("Sustained mute must output silence", 0, renderer.lastArraySamples[i]);
        }

        assertEquals(1, renderer.playDecodedAudioDirect(0x1234L, 480, 2));
        assertEquals(0.0f, renderer.lastSubmitGain, 0.0f);

        // Restoring 100% unmuted ramps up over one packet, then returns immediately to direct AAudio.
        renderer.setLocalMuted(false);
        renderer.setLocalVolume(1.0f);
        assertEquals(0, renderer.playDecodedAudioDirect(0x1234L, 480, 2));
        renderer.playDecodedAudio(pcm, 480, 2);
        assertEquals(0, renderer.lastArraySamples[0]);
        assertEquals(20000, renderer.lastArraySamples[479]);
        assertEquals("Direct AAudio resumes once ramp reaches unity",
                1, renderer.playDecodedAudioDirect(0x1234L, 480, 2));
        assertEquals(1.0f, renderer.lastSubmitGain, 0.0f);
        assertEquals(4, renderer.submitCalls);
        ReflectionHelpers.setField(renderer, "nativeAudio", 0L);
    }

    @Test
    public void localVolumeScalesHeadphoneSinkAndClampsInvalidInputs() {
        float[] seenVolume = {-1f};
        DirectHarness renderer = new DirectHarness(new AndroidAudioRenderer.HeadphoneSink() {
            @Override public boolean write(short[] pcm, int length, float volume) {
                seenVolume[0] = volume;
                return true;
            }
            @Override public boolean active() { return true; }
        });
        renderer.configureAAudioStereo();
        ReflectionHelpers.setField(renderer, "streamVolume", 0.8f);
        ReflectionHelpers.setField(renderer, "volumeReadAt", 1000L);

        renderer.setLocalVolume(1.5f);
        assertEquals(1.0f, renderer.getLocalVolume(), 0.0001f);
        renderer.setLocalVolume(-0.25f);
        assertEquals(0.0f, renderer.getLocalVolume(), 0.0001f);
        renderer.setLocalVolume(Float.NaN);
        assertEquals(0.0f, renderer.getLocalVolume(), 0.0001f);
        renderer.setLocalVolume(0.5f);
        renderer.playDecodedAudio(new short[480], 480, 0);
        assertEquals(0.4f, seenVolume[0], 0.001f);

        renderer.setLocalMuted(true);
        renderer.playDecodedAudio(new short[480], 480, 0);
        assertEquals(0.0f, seenVolume[0], 0.001f);
        ReflectionHelpers.setField(renderer, "nativeAudio", 0L);
    }

    @Test
    public void directPathReturnsZeroTransientFallbackForHeadphonesOrPendingCrossfade() {
        boolean[] active = {true};
        DirectHarness renderer = new DirectHarness(new AndroidAudioRenderer.HeadphoneSink() {
            @Override public boolean write(short[] pcm, int length, float volume) { return true; }
            @Override public boolean active() { return active[0]; }
        });
        renderer.configureAAudioStereo();
        assertEquals(0, renderer.playDecodedAudioDirect(0x1234L, 480, 0));
        active[0] = false;
        ReflectionHelpers.setField(renderer, "trimHeadSamples", 480);
        assertEquals(0, renderer.playDecodedAudioDirect(0x1234L, 480, 0));
        assertEquals(0, renderer.submitCalls);
        assertEquals(0, renderer.directWriteCalls);
        ReflectionHelpers.setField(renderer, "nativeAudio", 0L);
    }

    @Test
    public void directPathHandlesLateSkipAndLateDropFromPackedStatusWithoutWriting() {
        DirectHarness renderer = new DirectHarness();
        renderer.configureAAudioStereo();
        renderer.packedResult = pack(NATIVE_DIRECT_LATE_SKIPPED, 480, 0);
        assertEquals(1, renderer.playDecodedAudioDirect(0x1234L, 480, 10));
        assertEquals(1, renderer.submitCalls);
        assertEquals(0, renderer.directWriteCalls);
        assertEquals(0, renderer.reopenCalls);
        assertEquals(Long.valueOf(0), ReflectionHelpers.<Long>getField(renderer, "lateDropped"));

        renderer.packedResult = pack(NATIVE_DIRECT_LATE_DROPPED, 1920, 0);
        // 100 ms pending with full reserve exceeds 40 ms bound -> late drop reported from packed status.
        assertEquals(1, renderer.playDecodedAudioDirect(0x1234L, 480, 100));
        assertEquals(2, renderer.submitCalls);
        assertEquals(0, renderer.directWriteCalls);
        assertEquals(Long.valueOf(1), ReflectionHelpers.<Long>getField(renderer, "lateDropped"));
        assertEquals(0, renderer.reopenCalls);
        ReflectionHelpers.setField(renderer, "nativeAudio", 0L);
    }

    @Test
    public void directPathDriftTrimCopiesCrossfadeHeadAndCountsTrim() {
        DirectHarness renderer = new DirectHarness();
        renderer.configureAAudioStereo();
        renderer.packedResult = pack(NATIVE_DIRECT_DRIFT_TRIMMED, 960, 0);
        assertEquals(1, renderer.playDecodedAudioDirect(0x1234L, 480, 5));
        assertEquals(1, renderer.submitCalls);
        assertEquals(1, renderer.copyHeadCalls);
        assertEquals(0, renderer.directWriteCalls);
        assertEquals(Long.valueOf(1), ReflectionHelpers.<Long>getField(renderer, "driftTrimmed"));
        assertEquals(Long.valueOf(0), ReflectionHelpers.<Long>getField(renderer, "lateDropped"));
        ReflectionHelpers.setField(renderer, "nativeAudio", 0L);
    }

    @Test
    public void directPathFallbackStatusRunsExistingAudioTrackFallback() {
        DirectHarness renderer = new DirectHarness();
        renderer.configureAAudioStereo();
        // Drive the buffer policy into needsFallback so the flag is passed to the native crossing.
        AudioBufferPolicy policy = new AudioBufferPolicy(192, 384, 384, 0, 0);
        for (int i = 1; i <= 3; i++) policy.sample(i, i * 1000L);
        assertTrue(policy.needsFallback());
        ReflectionHelpers.setField(renderer, "bufferPolicy", policy);
        renderer.packedResult = pack(NATIVE_DIRECT_FALLBACK, 480, 0);
        assertEquals(-1, renderer.playDecodedAudioDirect(0x1234L, 480, 5));
        assertEquals(1, renderer.submitCalls);
        assertTrue(renderer.lastNeedsFallback);
        assertEquals(1, renderer.fallbackCalls);
        assertEquals("AAudio hardware keeps underrunning at its largest device buffer",
                renderer.fallbackReason);
        assertEquals(0, renderer.directWriteCalls);

        DirectHarness failing = new DirectHarness();
        failing.configureAAudioStereo();
        failing.fallbackSucceeds = false;
        failing.packedResult = pack(NATIVE_DIRECT_FALLBACK, 480, 0);
        assertEquals(1, failing.playDecodedAudioDirect(0x1234L, 480, 5));
        assertEquals(1, failing.fallbackCalls);
        assertEquals(Long.valueOf(1), ReflectionHelpers.<Long>getField(failing, "droppedWrites"));
        ReflectionHelpers.setField(renderer, "nativeAudio", 0L);
        ReflectionHelpers.setField(failing, "nativeAudio", 0L);
    }

    @Test
    public void stalledAttenuatedDirectPacketRetriesAtTheSameGainAfterReopen() {
        DirectHarness renderer = new DirectHarness();
        renderer.configureAAudioStereo();
        renderer.setLocalVolume(0.5f);
        renderer.playDecodedAudio(new short[480], 480, 0); // Finish the volume ramp.
        renderer.directPcm = new short[]{5, -5, Short.MAX_VALUE, Short.MIN_VALUE};
        renderer.packedResult = pack(NATIVE_DIRECT_STALLED, 480, 0);
        for (int i = 0; i < 3; i++) {
            assertEquals(1, renderer.playDecodedAudioDirect(0x1234L, renderer.directPcm.length, 5));
        }
        assertEquals(0.5f, renderer.lastSubmitGain, 0.0f);
        assertEquals(1, renderer.reopenCalls);
        assertEquals(0, renderer.directWriteCalls);
        assertEquals(1, renderer.shortWriteCalls);
        assertArrayEquals(new short[]{3, -2, 16384, -16384}, renderer.lastRetrySamples);
        assertArrayEquals(new short[]{5, -5, Short.MAX_VALUE, Short.MIN_VALUE}, renderer.directPcm);
        ReflectionHelpers.setField(renderer, "nativeAudio", 0L);
    }

    @Test
    public void directPathStalledAndStoppedUseExistingReopenAndRetryLogic() {
        DirectHarness renderer = new DirectHarness();
        renderer.configureAAudioStereo();
        renderer.packedResult = pack(NATIVE_DIRECT_STALLED, 480, 0);
        // The first two short stalls drop their buffer without reopening.
        assertEquals(1, renderer.playDecodedAudioDirect(0x1234L, 480, 5));
        assertEquals(1, renderer.playDecodedAudioDirect(0x1234L, 480, 5));
        assertEquals(0, renderer.reopenCalls);
        assertEquals(Long.valueOf(2), ReflectionHelpers.<Long>getField(renderer, "droppedWrites"));
        // The third stall in a row reopens AAudio and retries the buffer on the new stream.
        assertEquals(1, renderer.playDecodedAudioDirect(0x1234L, 480, 5));
        assertEquals(1, renderer.reopenCalls);
        assertEquals("AAudio stopped taking audio", renderer.reopenReason);
        assertEquals(1, renderer.directWriteCalls);
        assertEquals(240, renderer.directFramesWritten);
        assertEquals(0, (int) ReflectionHelpers.getField(renderer, "nativeStalls"));
        assertEquals(Long.valueOf(2), ReflectionHelpers.<Long>getField(renderer, "droppedWrites"));

        // STOPPED reopens as a disconnect.
        DirectHarness disconnected = new DirectHarness();
        disconnected.configureAAudioStereo();
        disconnected.packedResult = pack(NATIVE_DIRECT_STOPPED, 480, 0);
        assertEquals(1, disconnected.playDecodedAudioDirect(0x1234L, 480, 5));
        assertEquals(1, disconnected.reopenCalls);
        assertEquals("AAudio disconnected", disconnected.reopenReason);
        assertEquals(1, disconnected.directWriteCalls);
        assertEquals(Long.valueOf(0), ReflectionHelpers.<Long>getField(disconnected, "droppedWrites"));

        // A write cut short by stop() drops its buffer without reopening.
        DirectHarness stopping = new DirectHarness();
        stopping.configureAAudioStereo();
        stopping.abortPlayback();
        assertEquals(1, stopping.aborts);
        stopping.packedResult = pack(NATIVE_DIRECT_STOPPED, 480, 0);
        assertEquals(1, stopping.playDecodedAudioDirect(0x1234L, 480, 5));
        assertEquals(0, stopping.reopenCalls);
        assertEquals(0, stopping.directWriteCalls);
        assertEquals(Long.valueOf(1), ReflectionHelpers.<Long>getField(stopping, "droppedWrites"));

        // A failed reopen drops the buffer and never retries.
        DirectHarness unreopenable = new DirectHarness();
        unreopenable.configureAAudioStereo();
        unreopenable.reopenSucceeds = false;
        unreopenable.packedResult = pack(NATIVE_DIRECT_STOPPED, 480, 0);
        assertEquals(1, unreopenable.playDecodedAudioDirect(0x1234L, 480, 5));
        assertEquals(1, unreopenable.reopenCalls);
        assertEquals(0, unreopenable.directWriteCalls);
        assertEquals(Long.valueOf(1), ReflectionHelpers.<Long>getField(unreopenable, "droppedWrites"));
        ReflectionHelpers.setField(renderer, "nativeAudio", 0L);
        ReflectionHelpers.setField(disconnected, "nativeAudio", 0L);
        ReflectionHelpers.setField(stopping, "nativeAudio", 0L);
        ReflectionHelpers.setField(unreopenable, "nativeAudio", 0L);
    }

    @Test
    public void shortArrayOverloadSubmitsThroughOneNativeArraySubmitWithForwardedPendingMs() {
        DirectHarness renderer = new DirectHarness();
        renderer.configureAAudioStereo();
        renderer.playDecodedAudio(new short[480], 480, 4);
        assertEquals(0, renderer.pendingMsCalls);
        assertEquals(0, renderer.submitCalls);
        assertEquals(0, renderer.checkCalls);
        assertEquals(0, renderer.shortWriteCalls);
        assertEquals(1, renderer.arraySubmitCalls);
        assertEquals(1L, renderer.lastArrayHandle);
        assertEquals(480, renderer.lastArrayLength);
        assertEquals(4, renderer.lastArrayPendingMs);
        assertEquals(960, renderer.lastArrayReserveFrames);
        assertEquals(AudioBufferPolicy.LATE_BOUND_MS, renderer.lastArrayLateBoundMs);
        assertEquals(AudioBufferPolicy.DriftTrim.TRIM_AFTER_MS, renderer.lastArrayTrimAfterMs);
        assertFalse(renderer.lastArrayNeedsFallback);
        ReflectionHelpers.setField(renderer, "nativeAudio", 0L);
    }

    @Test
    public void directCrossfadeArrayDirectSharesDriftHistoryAndTrimsExactlyAt400And800() {
        DirectHarness renderer = new DirectHarness();
        renderer.configureAAudioStereo();
        ReflectionHelpers.setField(renderer, "reserveFrames", 672);
        renderer.queuedFrames = 672;
        renderer.simulateSharedNativePolicy = true;
        renderer.directPcm = new short[480];
        java.util.Arrays.fill(renderer.directPcm, (short) 1000);

        for (int packet = 1; packet <= 399; packet++) {
            assertEquals(1, renderer.playDecodedAudioDirect(0x1234L, 480, 11));
        }
        assertEquals(399, renderer.submitCalls);
        assertEquals(0, renderer.arraySubmitCalls);
        assertEquals(399L * 240, renderer.nativeDriftAboveFrames);
        assertEquals(Long.valueOf(0), ReflectionHelpers.<Long>getField(renderer, "driftTrimmed"));

        // Packet 400 trims on the direct path and leaves a 5 ms crossfade head.
        assertEquals(1, renderer.playDecodedAudioDirect(0x1234L, 480, 11));
        assertEquals(Long.valueOf(1), ReflectionHelpers.<Long>getField(renderer, "driftTrimmed"));
        assertEquals(480, (int) ReflectionHelpers.getField(renderer, "trimHeadSamples"));
        assertEquals(0, renderer.nativeDriftAboveFrames);
        assertEquals(0, renderer.arraySubmitCalls);

        // Packet 401 cannot go direct (pending crossfade), so the array path crossfades and goes
        // through the same native submit counter instead of a separate Java DriftTrim.
        assertEquals(0, renderer.playDecodedAudioDirect(0x1234L, 480, 11));
        short[] crossfadePacket = new short[480];
        java.util.Arrays.fill(crossfadePacket, (short) -1000);
        renderer.playDecodedAudio(crossfadePacket, 480, 11);
        assertEquals(400, renderer.submitCalls);
        assertEquals(1, renderer.arraySubmitCalls);
        assertEquals(480, renderer.lastArrayLength);
        assertEquals(11, renderer.lastArrayPendingMs);
        assertEquals(1000, crossfadePacket[0]);
        assertEquals(0, crossfadePacket[240]);
        assertEquals(240L, renderer.nativeDriftAboveFrames);
        assertEquals(0, (int) ReflectionHelpers.getField(renderer, "trimHeadSamples"));
        assertEquals(Long.valueOf(1), ReflectionHelpers.<Long>getField(renderer, "driftTrimmed"));

        for (int packet = 402; packet <= 799; packet++) {
            assertEquals(1, renderer.playDecodedAudioDirect(0x1234L, 480, 11));
        }
        assertEquals(399L * 240, renderer.nativeDriftAboveFrames);
        assertEquals(Long.valueOf(1), ReflectionHelpers.<Long>getField(renderer, "driftTrimmed"));

        // Packet 800, the 400th above-line packet since the trim at 400, trims; not packet 801.
        assertEquals(1, renderer.playDecodedAudioDirect(0x1234L, 480, 11));
        assertEquals(Long.valueOf(2), ReflectionHelpers.<Long>getField(renderer, "driftTrimmed"));
        assertEquals(0, renderer.nativeDriftAboveFrames);
        assertEquals(1, renderer.arraySubmitCalls);
        Object javaDriftTrim = ReflectionHelpers.getField(renderer, "driftTrim");
        assertEquals("AAudio DriftTrim lives only in native memory",
                0L, (long) ReflectionHelpers.<Long>getField(javaDriftTrim, "aboveFrames"));
        ReflectionHelpers.setField(renderer, "nativeAudio", 0L);
    }

    @Test
    public void arrayPacketBelowThresholdResetsSharedDriftHistory() {
        DirectHarness renderer = new DirectHarness();
        renderer.configureAAudioStereo();
        ReflectionHelpers.setField(renderer, "reserveFrames", 672);
        renderer.queuedFrames = 672;
        renderer.simulateSharedNativePolicy = true;

        for (int packet = 1; packet <= 399; packet++) {
            assertEquals(1, renderer.playDecodedAudioDirect(0x1234L, 480, 11));
        }
        assertEquals(399L * 240, renderer.nativeDriftAboveFrames);

        // The array packet sees queued audio drop to the trim line: its shared counter resets.
        renderer.queuedFrames = 384;
        renderer.playDecodedAudio(new short[480], 480, 11);
        assertEquals(1, renderer.arraySubmitCalls);
        assertEquals(0, renderer.nativeDriftAboveFrames);
        assertEquals(Long.valueOf(0), ReflectionHelpers.<Long>getField(renderer, "driftTrimmed"));

        // The next direct packet starts the count over rather than trimming on stale 399 packets.
        renderer.queuedFrames = 672;
        assertEquals(1, renderer.playDecodedAudioDirect(0x1234L, 480, 11));
        assertEquals(240L, renderer.nativeDriftAboveFrames);
        assertEquals(Long.valueOf(0), ReflectionHelpers.<Long>getField(renderer, "driftTrimmed"));
        for (int packet = 2; packet <= 399; packet++) {
            assertEquals(1, renderer.playDecodedAudioDirect(0x1234L, 480, 11));
        }
        assertEquals(399L * 240, renderer.nativeDriftAboveFrames);
        assertEquals(1, renderer.playDecodedAudioDirect(0x1234L, 480, 11));
        assertEquals(Long.valueOf(1), ReflectionHelpers.<Long>getField(renderer, "driftTrimmed"));
        assertEquals(0, renderer.nativeDriftAboveFrames);
        Object javaDriftTrim = ReflectionHelpers.getField(renderer, "driftTrim");
        assertEquals(0L, (long) ReflectionHelpers.<Long>getField(javaDriftTrim, "aboveFrames"));
        ReflectionHelpers.setField(renderer, "nativeAudio", 0L);
    }

    @Test
    public void arraySubmitDecodesPackedStatusesAndRetriesRawWriteAfterReopen() {
        DirectHarness renderer = new DirectHarness();
        renderer.configureAAudioStereo();
        renderer.arrayPackedResult = pack(NATIVE_DIRECT_LATE_SKIPPED, 480, 0);
        renderer.playDecodedAudio(new short[480], 480, 5);
        assertEquals(1, renderer.arraySubmitCalls);
        assertEquals(0, renderer.shortWriteCalls);
        assertEquals(Long.valueOf(0), ReflectionHelpers.<Long>getField(renderer, "lateDropped"));

        renderer.arrayPackedResult = pack(NATIVE_DIRECT_LATE_DROPPED, 1920, 0);
        renderer.playDecodedAudio(new short[480], 480, 100);
        assertEquals(2, renderer.arraySubmitCalls);
        assertEquals(Long.valueOf(1), ReflectionHelpers.<Long>getField(renderer, "lateDropped"));

        renderer.arrayPackedResult = pack(NATIVE_DIRECT_STOPPED, 480, 0);
        renderer.playDecodedAudio(new short[480], 480, 5);
        assertEquals(3, renderer.arraySubmitCalls);
        assertEquals(1, renderer.reopenCalls);
        assertEquals("AAudio disconnected", renderer.reopenReason);
        assertEquals("reopen retries the raw write once without another policy decision",
                1, renderer.shortWriteCalls);
        assertEquals(0, renderer.checkCalls);
        assertEquals(Long.valueOf(0), ReflectionHelpers.<Long>getField(renderer, "droppedWrites"));
        ReflectionHelpers.setField(renderer, "nativeAudio", 0L);
    }

    @Test
    public void localGainAndMutePushToNativeAAudioConcealer() throws Exception {
        DirectHarness renderer = new DirectHarness();
        // Before AAudio is active (nativeAudio == 0), gain updates do not invoke native setter.
        renderer.setLocalVolume(0.5f);
        renderer.setLocalMuted(true);
        assertEquals(0, renderer.nativeGainCalls);

        renderer.configureAAudioStereo();
        renderer.setLocalMuted(false);
        assertEquals(1, renderer.nativeGainCalls);
        assertEquals(1L, renderer.lastNativeGainHandle);
        assertEquals(0.5f, renderer.lastNativeGain, 0.0001f);

        renderer.setLocalMuted(true);
        assertEquals(2, renderer.nativeGainCalls);
        assertEquals(0.0f, renderer.lastNativeGain, 0.0001f);

        // Changing volume while muted still keeps native gain at 0.0f.
        renderer.setLocalVolume(0.8f);
        assertEquals(3, renderer.nativeGainCalls);
        assertEquals(0.0f, renderer.lastNativeGain, 0.0001f);

        // Unmuting restores the 0.8f volume to native concealment immediately.
        renderer.setLocalMuted(false);
        assertEquals(4, renderer.nativeGainCalls);
        assertEquals(0.8f, renderer.lastNativeGain, 0.0001f);

        // Concurrent mute + volume updates are serialized by nativeLock so mute is never overwritten.
        for (int i = 0; i < 100; i++) {
            renderer.setLocalMuted(false);
            renderer.setLocalVolume(1.0f);
            java.util.concurrent.CountDownLatch start = new java.util.concurrent.CountDownLatch(1);
            Thread tVol = new Thread(() -> {
                try { start.await(); } catch (InterruptedException e) { Thread.currentThread().interrupt(); }
                renderer.setLocalVolume(0.75f);
            });
            Thread tMute = new Thread(() -> {
                try { start.await(); } catch (InterruptedException e) { Thread.currentThread().interrupt(); }
                renderer.setLocalMuted(true);
            });
            tVol.start();
            tMute.start();
            start.countDown();
            tVol.join(2000);
            tMute.join(2000);
            assertTrue(renderer.isLocalMuted());
            assertEquals("Final native gain must stay muted after concurrent volume+mute",
                    0.0f, renderer.lastNativeGain, 0.0001f);
        }
        ReflectionHelpers.setField(renderer, "nativeAudio", 0L);
    }
}
