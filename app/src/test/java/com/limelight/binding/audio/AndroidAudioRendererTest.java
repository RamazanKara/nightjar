package com.limelight.binding.audio;

import android.app.Application;
import android.content.Context;
import android.content.ContextWrapper;
import android.media.AudioDeviceInfo;
import android.media.AudioFormat;
import android.media.AudioTrack;

import com.limelight.R;

import org.junit.Test;
import org.junit.runner.RunWith;
import org.robolectric.RobolectricTestRunner;
import org.robolectric.RuntimeEnvironment;
import org.robolectric.annotation.Config;
import org.robolectric.annotation.Implementation;
import org.robolectric.annotation.Implements;
import org.robolectric.util.ReflectionHelpers;

import java.util.ArrayList;
import java.util.List;
import java.util.concurrent.CountDownLatch;
import java.util.concurrent.TimeUnit;
import java.util.concurrent.atomic.AtomicInteger;

import static org.junit.Assert.*;

/**
 * Unit tests for {@link AndroidAudioRenderer} stereo downmix, AudioTrack write recovery,
 * headset volume gating, late-packet drops, and clock-drift trimming.
 */
@RunWith(RobolectricTestRunner.class)
@Config(sdk = 29, application = Application.class,
        shadows = com.limelight.PcViewLifecycleTest.NoNativeMoonBridge.class,
        instrumentedPackages = "com.limelight.nvstream.jni")
public class AndroidAudioRendererTest {
    @Test public void onlyJitterGapsGrowTheAAudioReserve() {
        // nativeAudioStats: 6 underruns, 2 of them jitter gaps, 4 stalls. Growing on every underrun took
        // the Retroid's reserve to its 32 ms limit on Wi-Fi stalls it never covered.
        int[] stats = new int[14];
        stats[6] = 6;
        stats[AndroidAudioRenderer.STAT_JITTER_GAPS] = 2;
        stats[AndroidAudioRenderer.STAT_STALLS] = 4;
        assertEquals(11, AndroidAudioRenderer.STAT_JITTER_GAPS);
        assertEquals(12, AndroidAudioRenderer.STAT_STALLS);
        assertEquals(13, AndroidAudioRenderer.STAT_JITTER_TARGET);
        assertEquals(2, AndroidAudioRenderer.reserveStarvations(stats));
    }

    @Test public void longPausesUseTheOrderedTargetsFromThisWindowNotTheDiagnosticCount() {
        AudioBufferPolicy policy = AudioBufferPolicy.forReserve(192, 8192, 672, 0, 0, 48000);
        int[] stats = new int[18];
        stats[15] = -1;
        // 6,240, 6,240, 2,880 frames. Only the last one would fit at the longer limit.
        stats[12] = 3;
        stats[14] = 2880;
        assertEquals(672, AndroidAudioRenderer.sampleReserve(policy, 1000, stats));
        assertEquals(1920, policy.limit());

        // One earlier pause means the second of these activates long mode. The larger first
        // target is still below the activation count and the final oversized stall is ignored.
        stats[12] = 7;
        stats[14] = 3840;
        stats[16] = 3264;
        stats[17] = 2688;
        assertEquals(3264, AndroidAudioRenderer.sampleReserve(policy, 2000, stats));
        assertEquals(4032, policy.limit());

        // Starting fresh, it is the third qualifying pause that activates the longer reserve.
        policy = AudioBufferPolicy.forReserve(192, 8192, 672, 0, 0, 48000);
        stats[12] = 4;
        assertEquals(2688, AndroidAudioRenderer.sampleReserve(policy, 1000, stats));
    }

    @Test public void whatTheNetworkNeedsComesFromWhatTheRingHeldNotFromItsLevel() {
        AudioBufferPolicy policy = AudioBufferPolicy.forReserve(192, 8192, 672, 0, 0, 48000);
        policy.startAt(75, 48000, 0);
        int[] stats = new int[19];
        stats[15] = 240;
        stats[18] = 672;
        assertEquals(3648, AndroidAudioRenderer.sampleReserve(policy, 1000, stats));
        assertEquals(432, policy.neededFrames(1000));
    }

    @Implements(value = AndroidAudioRenderer.class, isInAndroidSdk = false)
    public static class NativeStats {
        static int[] stats;
        static int samples;

        @Implementation protected static int[] nativeAudioStats(long handle, boolean sample) {
            int[] snapshot = stats.clone();
            if (sample) {
                samples++;
                stats[14] = stats[16] = stats[17] = 0;
                stats[15] = -1;
                stats[18] = 0;
            }
            return snapshot;
        }

        @Implementation protected static int nativeAudioReserve(long handle, int frames) {
            stats[2] = frames;
            return frames;
        }

        @Implementation protected static void nativeAudioReserveLimit(long handle, int frames, int normal, int ceiling) {
            assertEquals(1920, normal);
            assertEquals(4032, ceiling);
        }
    }

    @Test @Config(shadows = NativeStats.class)
    public void droppedPacketReportCannotConsumeTheTroughThatRenewsTheReserve() {
        ScriptedRenderer renderer = new ScriptedRenderer();
        ReflectionHelpers.setField(renderer, "nativeAudio", 1L);
        ReflectionHelpers.setField(renderer, "routeResolved", true);
        renderer.sampleRate = 48000;
        renderer.bufferPolicy = new AudioBufferPolicy(192, 384, 384, 0, 0);
        renderer.reservePolicy = AudioBufferPolicy.forReserve(192, 8192, 672, 0, 0, 48000);
        renderer.appliedReserveLimit = renderer.reservePolicy.limit();
        renderer.stallWatch = new AudioBufferPolicy.StallWatch(0);
        NativeStats.samples = 0;
        int[] stats = NativeStats.stats = new int[19];
        stats[2] = 672;
        stats[4] = 384;
        for (int s = 1; s <= 24; s++) {
            renderer.now = s * 1000L;
            stats[12] = Math.min(s, 3);
            stats[14] = s <= 3 ? 2880 : 0;
            stats[15] = s == 19 ? 480 : 2000;
            if (s == 19) ReflectionHelpers.callInstanceMethod(renderer, "reportDrops");
            ReflectionHelpers.callInstanceMethod(renderer, "tuneBuffer");
            assertEquals("one policy sample per second, including on resize", s, NativeStats.samples);
        }
        assertEquals(2880, renderer.reservePolicy.frames());
        assertEquals(4032, renderer.reservePolicy.limit());
    }

    @Test public void headsetMixKeepsEveryChannelInItsPlace() {
        for (int channels : new int[] {6, 8}) {
            short[][] expected = {{1000, 0}, {0, 1000}, {707, 707}, {354, 354},
                    {707, 0}, {0, 707}, {707, 0}, {0, 707}};
            for (int channel = 0; channel < channels; channel++) {
                short[] input = new short[channels];
                input[channel] = 1000;
                short[] stereo = new short[2];
                AndroidAudioRenderer.downmixStereo(input, input.length, channels, stereo);
                assertArrayEquals(expected[channel], stereo);
            }
        }
    }

    @Test public void surroundOnAnOutputKnownToBeStereoIsSaid() {
        assertTrue(AudioOutputSupport.stereoOnly(new int[] {2}));
        assertTrue(AudioOutputSupport.stereoOnly(new int[] {1, 2}));
        assertFalse("a receiver", AudioOutputSupport.stereoOnly(new int[] {6}));
        assertFalse("one of them doesn't say", AudioOutputSupport.stereoOnly(new int[] {2, 0}));
        assertFalse(AudioOutputSupport.stereoOnly(new int[0]));
        int pcm = AudioPassthrough.CODEC_PCM, ac3 = AudioPassthrough.CODEC_AC3, eac3 = AudioPassthrough.CODEC_EAC3;
        assertEquals(R.string.audio_output_stereo_only, AndroidAudioRenderer.stereoOnlyMessage(0, ac3 | eac3));
        assertEquals(R.string.audio_output_dolby_only, AndroidAudioRenderer.stereoOnlyMessage(ac3, ac3 | eac3));
        assertEquals("the PC can't send Dolby",
                R.string.audio_output_stereo_only, AndroidAudioRenderer.stereoOnlyMessage(ac3 | eac3, 0));
        assertEquals("the PC sends only the other one",
                R.string.audio_output_stereo_only, AndroidAudioRenderer.stereoOnlyMessage(ac3, eac3));
        assertEquals(R.string.audio_output_stereo_only, AndroidAudioRenderer.stereoOnlyMessage(pcm, ac3));
        // 5.1 PCM taken directly means surround, but not on a phone's speaker or on headphones.
        assertTrue(AudioOutputSupport.hasTwoSpeakers(AudioDeviceInfo.TYPE_BUILTIN_SPEAKER, false));
        assertTrue(AudioOutputSupport.hasTwoSpeakers(AudioDeviceInfo.TYPE_BLUETOOTH_A2DP, true));
        assertFalse(AudioOutputSupport.hasTwoSpeakers(AudioDeviceInfo.TYPE_BUILTIN_SPEAKER, true));
        assertFalse(AudioOutputSupport.hasTwoSpeakers(AudioDeviceInfo.TYPE_HDMI, false));
        assertFalse(AudioOutputSupport.hasTwoSpeakers(AudioDeviceInfo.TYPE_HDMI_ARC, true));
        for (int calls : new int[] {AudioDeviceInfo.TYPE_BUILTIN_EARPIECE, AudioDeviceInfo.TYPE_TELEPHONY}) {
            assertTrue(AudioOutputSupport.isForCalls(calls));
        }
        assertFalse(AudioOutputSupport.isForCalls(AudioDeviceInfo.TYPE_BUILTIN_SPEAKER));
    }

    @Test public void headsetMixKeepsBothRearChannelsOfAFourChannelStream() {
        // Quad is FL FR RL RR: the left rear belongs to the left ear and the right rear to the right one.
        short[] frontLeftRearLeft = {1000, 0, 1000, 0};
        short[] frontRightRearRight = {0, 1000, 0, 1000};
        short[] stereo = new short[2];
        AndroidAudioRenderer.downmixStereo(frontLeftRearLeft, 4, 4, stereo);
        assertArrayEquals(new short[] {1707, 0}, stereo);
        AndroidAudioRenderer.downmixStereo(frontRightRearRight, 4, 4, stereo);
        assertArrayEquals(new short[] {0, 1707}, stereo);
    }

    @Test public void headsetMixKeepsTheHeightsOfSevenOneFourOnTheirSides() {
        // TFL TFR TBL TBR follow the 7.1 bed.
        short[][] heights = {{707, 0}, {0, 707}, {707, 0}, {0, 707}};
        for (int height = 0; height < 4; height++) {
            short[] input = new short[12];
            input[8 + height] = 1000;
            short[] stereo = new short[2];
            AndroidAudioRenderer.downmixStereo(input, input.length, 12, stereo);
            assertArrayEquals(heights[height], stereo);
        }
    }

    static final class ScriptedRenderer extends AndroidAudioRenderer {
        final int[] results;
        int nextResult;
        boolean recreationSucceeds = true;
        boolean fallbackSucceeds = true;
        boolean nativeWriteSucceeds = true;
        int recreations;
        String fallbackReason;
        long now = 1000;
        final List<Integer> offsets = new ArrayList<>();
        final List<Integer> lengths = new ArrayList<>();
        final List<short[]> writtenData = new ArrayList<>();

        ScriptedRenderer(int... results) {
            this(null, null, results);
        }

        ScriptedRenderer(Context context, HeadphoneSink headphones, int... results) {
            super(context, false, headphones);
            this.results = results;
        }

        @Override int writeAudioTrack(short[] data, int offset, int length) {
            offsets.add(offset);
            lengths.add(length);
            if (offset == 0) writtenData.add(data.clone());
            assertTrue("Unexpected retry", nextResult < results.length);
            return results[nextResult++];
        }

        @Override boolean recreateAudioTrack() {
            recreations++;
            return recreationSucceeds;
        }

        @Override boolean fallbackToAudioTrack(String reason) {
            fallbackReason = reason;
            ReflectionHelpers.setField(this, "nativeAudio", 0L);
            ReflectionHelpers.setField(this, "bufferPolicy", null);
            return fallbackSucceeds;
        }

        // A native write that waits for room in a full output, as nativeWriteAudio does for up to 100 ms
        // (here 10 s), until abortNativeAudio() cuts it short.
        final CountDownLatch writeWaiting = new CountDownLatch(1), writeAborted = new CountDownLatch(1);
        boolean stallWrites;
        volatile boolean writeWasAborted;
        volatile int aborts;

        @Override void abortNativeAudio() {
            aborts++;
            writeAborted.countDown();
        }

        @Override int writeNativeAudio(short[] data, int length) {
            nativeWrites++;
            if (stallWrites) {
                writeWaiting.countDown();
                try {
                    writeWasAborted = writeAborted.await(10, TimeUnit.SECONDS);
                } catch (InterruptedException e) {
                    Thread.currentThread().interrupt();
                }
                return NATIVE_WRITE_STOPPED;
            }
            if (stallNextNativeWrites > 0) {
                stallNextNativeWrites--;
                return NATIVE_WRITE_STALLED;
            }
            if (failNextNativeWrites > 0) {
                failNextNativeWrites--;
                return NATIVE_WRITE_STOPPED;
            }
            return nativeWriteSucceeds ? NATIVE_WRITE_DONE : NATIVE_WRITE_STOPPED;
        }

        boolean reopenSucceeds;
        int reopens, closes, nativeWrites, failNextNativeWrites, stallNextNativeWrites;

        @Override boolean openNativeAudio() {
            reopens++;
            if (!reopenSucceeds) return false;
            ReflectionHelpers.setField(this, "nativeAudio", 2L);
            ReflectionHelpers.setField(this, "bufferPolicy", new AudioBufferPolicy(192, 384, 384, 0, 0));
            ReflectionHelpers.setField(this, "lastBufferCheckMs", Long.MAX_VALUE);
            return true;
        }

        @Override void closeNativeAudio() {
            closes++;
            ReflectionHelpers.setField(this, "nativeAudio", 0L);
        }

        @Override long uptimeMillis() {
            return now;
        }

        int pendingMs, queuedFrames;

        @Override int pendingAudioMs() { return pendingMs; }
        @Override int outputQueuedFrames() { return queuedFrames; }

        boolean late;
        final List<Integer> lateChecks = new ArrayList<>(), latePending = new ArrayList<>();

        @Override boolean skipLateNativeAudio(int frames, int pendingFrames) {
            lateChecks.add(frames);
            latePending.add(pendingFrames);
            return late;
        }

        @Override int checkLateAndQueuedNativeAudio(int frames, int pendingFrames) {
            return skipLateNativeAudio(frames, pendingFrames) ? -1 : outputQueuedFrames();
        }

        @Override long submitArrayNativeAudio(long handle, short[] samples, int length, int pendingMs,
                                             int reserveFrames, int lateBoundMs, int trimAfterMs,
                                             boolean needsFallback) {
            int frames = channels > 0 ? length / channels : 0;
            int pendingFrames = (int)((long)Math.max(0, pendingMs) * sampleRate / 1000);
            lateChecks.add(frames);
            latePending.add(pendingFrames);
            if (late) {
                return AndroidAudioDirectTest.pack(NATIVE_DIRECT_LATE_SKIPPED, outputQueuedFrames(), 0);
            }
            if (needsFallback) {
                return AndroidAudioDirectTest.pack(NATIVE_DIRECT_FALLBACK, outputQueuedFrames(), 0);
            }
            return AndroidAudioDirectTest.pack(writeNativeAudio(samples, length), outputQueuedFrames(), 0);
        }

        void play() { playDecodedAudio(new short[6], 6); }
    }

    // TCL C6K TV on Wi-Fi: a 130 ms stall drained the 162 ms reserve to 30 ms, then the stalled audio came at once.
    static ScriptedRenderer afterAStall(int... results) {
        ScriptedRenderer renderer = new ScriptedRenderer(results);
        ReflectionHelpers.setField(renderer, "sampleRate", 48000);
        ReflectionHelpers.setField(renderer, "channels", 2);
        ReflectionHelpers.setField(renderer, "reserveFrames", 9 * 864);
        renderer.queuedFrames = 1440;
        renderer.pendingMs = 130;
        return renderer;
    }

    static ScriptedRenderer disconnectedAAudio() {
        ScriptedRenderer renderer = new ScriptedRenderer(6);
        renderer.nativeWriteSucceeds = false;
        ReflectionHelpers.setField(renderer, "nativeAudio", 1L);
        ReflectionHelpers.setField(renderer, "bufferPolicy", new AudioBufferPolicy(192, 384, 384, 0, 0));
        ReflectionHelpers.setField(renderer, "lastBufferCheckMs", Long.MAX_VALUE);
        return renderer;
    }

    @Test public void onlyAnActiveAAudioOutputCanSkipAPreviouslyConcealedLoss() {
        ScriptedRenderer renderer = disconnectedAAudio();
        ReflectionHelpers.setField(renderer, "sampleRate", 48000);
        renderer.late = true;
        assertTrue(renderer.skipLostSample(240, 15));
        renderer.late = false;
        assertFalse(renderer.skipLostSample(240, 0));
        ReflectionHelpers.setField(renderer, "nativeAudio", 0L);
        renderer.late = true;
        assertFalse(renderer.skipLostSample(240, 15));
        assertEquals(List.of(240, 240), renderer.lateChecks);
        assertEquals(List.of(720, 0), renderer.latePending);
    }

    @Test public void partialWritesContinueAtTheUnwrittenSamples() {
        ScriptedRenderer renderer = new ScriptedRenderer(2, 1, 3);
        assertTrue(renderer.writeAudioTrackFully(new short[6], 6));
        assertEquals(List.of(0, 2, 3), renderer.offsets);
        assertEquals(List.of(6, 4, 3), renderer.lengths);
        assertEquals(0, renderer.recreations);
    }

    @Test public void theBurstAfterANetworkStallPlaysInsteadOfBeingDropped() {
        ScriptedRenderer renderer = afterAStall(6);
        renderer.play();
        assertEquals("written to the drained track", 1, renderer.nextResult);
        assertEquals(Long.valueOf(0), ReflectionHelpers.<Long>getField(renderer, "lateDropped"));

        // Audio beyond the reserve and 40 ms is still late.
        renderer = afterAStall();
        renderer.pendingMs = 175;
        renderer.play();
        assertEquals(0, renderer.nextResult);
        assertEquals(Long.valueOf(1), ReflectionHelpers.<Long>getField(renderer, "lateDropped"));
    }

    @Test public void theAudioTrackPathNeverAsksForLatePackets() {
        ScriptedRenderer renderer = afterAStall(6);
        renderer.late = true;
        renderer.play();
        assertTrue(renderer.lateChecks.isEmpty());
        assertEquals(1, renderer.nextResult);
    }

    @Test public void deadTrackIsRecreatedWithoutReplayingAcceptedSamples() {
        ScriptedRenderer renderer = new ScriptedRenderer(2, AudioTrack.ERROR_DEAD_OBJECT, 4);
        assertTrue(renderer.writeAudioTrackFully(new short[6], 6));
        assertEquals(List.of(0, 2, 2), renderer.offsets);
        assertEquals(List.of(6, 4, 4), renderer.lengths);
        assertEquals(1, renderer.recreations);
    }

    @Test public void repeatedDisconnectStopsAfterOneRecreation() {
        ScriptedRenderer renderer = new ScriptedRenderer(
                AudioTrack.ERROR_DEAD_OBJECT, AudioTrack.ERROR_DEAD_OBJECT);
        assertFalse(renderer.writeAudioTrackFully(new short[6], 6));
        assertEquals(2, renderer.nextResult);
        assertEquals(1, renderer.recreations);
    }

    @Test public void failedRecreationDoesNotRetryTheDeadTrack() {
        ScriptedRenderer renderer = new ScriptedRenderer(AudioTrack.ERROR_DEAD_OBJECT);
        renderer.recreationSucceeds = false;
        assertFalse(renderer.writeAudioTrackFully(new short[6], 6));
        assertEquals(1, renderer.nextResult);
        assertEquals(1, renderer.recreations);
    }

    @Test public void zeroAndUnrecoverableErrorsDropOnlyThatBuffer() {
        for (int result : new int[] {0, AudioTrack.ERROR, AudioTrack.ERROR_BAD_VALUE, AudioTrack.ERROR_INVALID_OPERATION}) {
            ScriptedRenderer renderer = new ScriptedRenderer(result, 6);
            // The failed buffer is not retried on this thread and the track is kept.
            renderer.play();
            assertEquals(1, renderer.nextResult);
            assertEquals(0, renderer.recreations);
            // The next decoded buffer still plays: one bad write must not silence the session.
            renderer.play();
            assertEquals(2, renderer.nextResult);
            assertEquals(List.of(0, 0), renderer.offsets);
            assertEquals(0, renderer.recreations);
        }
    }

    @Test public void bufferDropsAreCountedForTheProblemReport() {
        ScriptedRenderer renderer = new ScriptedRenderer(AudioTrack.ERROR, 6);
        // Over the 40 ms queue bound: dropped before any write, counted as late.
        renderer.pendingMs = 45;
        renderer.play();
        renderer.play();
        assertEquals(0, renderer.nextResult);
        assertEquals(Long.valueOf(2), ReflectionHelpers.<Long>getField(renderer, "lateDropped"));
        assertEquals(Long.valueOf(0), ReflectionHelpers.<Long>getField(renderer, "droppedWrites"));
        // A refused write is counted separately and the next buffer still plays.
        renderer.pendingMs = 10;
        renderer.play();
        renderer.play();
        assertEquals(2, renderer.nextResult);
        assertEquals(Long.valueOf(2), ReflectionHelpers.<Long>getField(renderer, "lateDropped"));
        assertEquals(Long.valueOf(1), ReflectionHelpers.<Long>getField(renderer, "droppedWrites"));
    }

    @Test public void deadTrackRecreationIsRateLimitedAndRecoversLaterBuffers() {
        int dead = AudioTrack.ERROR_DEAD_OBJECT;
        ScriptedRenderer renderer = new ScriptedRenderer(dead, dead, dead, dead, 6);
        renderer.play();
        assertEquals("One recreation, then the still-dead buffer is dropped", 1, renderer.recreations);
        assertEquals(2, renderer.nextResult);
        renderer.now += 500;
        renderer.play();
        assertEquals("No recreation storm while the output stays dead", 1, renderer.recreations);
        assertEquals(3, renderer.nextResult);
        renderer.now += 500;
        renderer.play();
        assertEquals(2, renderer.recreations);
        assertEquals("The recreated track plays the buffer", 5, renderer.nextResult);
    }

    @Test public void headsetVolumeIsReadOnlyForALiveRouteAndOffTheRendererLock() {
        AtomicInteger volumeReads = new AtomicInteger();
        AndroidAudioRenderer[] renderer = new AndroidAudioRenderer[1];
        Context context = new ContextWrapper(RuntimeEnvironment.getApplication()) {
            @Override public Object getSystemService(String name) {
                if (Context.AUDIO_SERVICE.equals(name)) {
                    volumeReads.incrementAndGet();
                    assertFalse("stop() and cleanup() must not wait for AudioService", Thread.holdsLock(renderer[0]));
                }
                return super.getSystemService(name);
            }
        };
        boolean[] headsetRoute = {false};
        List<Float> headset = new ArrayList<>();
        AndroidAudioRenderer.HeadphoneSink sink = new AndroidAudioRenderer.HeadphoneSink() {
            @Override public boolean write(short[] pcm, int length, float volume) {
                if (!headsetRoute[0]) return false;
                headset.add(volume);
                return true;
            }
            @Override public boolean active() { return headsetRoute[0]; }
        };
        ScriptedRenderer scripted = new ScriptedRenderer(context, sink, 6, 6);
        renderer[0] = scripted;
        // A 48 kHz stereo stream, as negotiated in setup().
        ReflectionHelpers.setField(scripted, "sampleRate", 48000);
        ReflectionHelpers.setField(scripted, "channels", 2);

        scripted.play();
        scripted.now += 1000;
        scripted.play();
        assertEquals("No DualSense headset: no AudioService calls", 0, volumeReads.get());
        assertEquals(2, scripted.nextResult);

        headsetRoute[0] = true;
        scripted.play();
        scripted.now += 100;
        scripted.play();
        assertEquals("The volume is read at most twice a second", 1, volumeReads.get());
        assertEquals(2, headset.size());
        assertEquals("The headset took the audio", 2, scripted.nextResult);
    }

    // Before Android 7.0 a dead track's write() returns the native status (DEAD_OBJECT is -32),
    // never ERROR_DEAD_OBJECT, so only the run of failed buffers shows that the track is gone.
    private static final class LegacyDeadTrack extends AndroidAudioRenderer {
        boolean dead = true, recreationRevives = true;
        int writes, recreations;
        long now = 1000;

        LegacyDeadTrack() {
            super(null, false, null);
        }

        @Override int writeAudioTrack(short[] data, int offset, int length) {
            writes++;
            return dead ? -32 : length;
        }

        @Override boolean recreateAudioTrack() {
            recreations++;
            dead = !recreationRevives;
            return true;
        }

        @Override long uptimeMillis() {
            return now;
        }

        void play() {
            playDecodedAudio(new short[6], 6);
        }
    }

    @Test public void aTrackThatOnlyFailsIsRecreatedAfterAShortRunOfDroppedBuffers() {
        LegacyDeadTrack renderer = new LegacyDeadTrack();
        for (int i = 0; i < 10 && renderer.recreations == 0; i++) renderer.play();
        assertEquals("A track failing every write must not stay silent for the session", 1, renderer.recreations);
        int writes = renderer.writes;
        renderer.play();
        assertEquals("The recreated track plays the next buffer", writes + 1, renderer.writes);
        assertEquals(1, renderer.recreations);
    }

    @Test public void recreatingATrackThatOnlyFailsIsRateLimited() {
        LegacyDeadTrack renderer = new LegacyDeadTrack();
        renderer.recreationRevives = false;
        for (int i = 0; i < 50; i++) renderer.play();
        assertEquals("No recreation storm while the output stays broken", 1, renderer.recreations);
        renderer.now += 1000;
        renderer.recreationRevives = true;
        for (int i = 0; i < 10 && renderer.recreations == 1; i++) renderer.play();
        assertEquals(2, renderer.recreations);
        assertFalse(renderer.dead);
    }

    @Test public void clockDriftSurplusTrimsOnePacketAndTheNextFadesInFromIt() {
        // 5 ms stereo packets with 15 ms waiting beyond a full output: surplus a slow device clock built up.
        int[] results = new int[400];
        java.util.Arrays.fill(results, 480);
        ScriptedRenderer renderer = new ScriptedRenderer(results);
        ReflectionHelpers.setField(renderer, "sampleRate", 48000);
        ReflectionHelpers.setField(renderer, "channels", 2);
        ReflectionHelpers.setField(renderer, "reserveFrames", 672);
        renderer.queuedFrames = 672;
        renderer.pendingMs = 15;
        for (int i = 0; i < 401; i++) {
            short[] pcm = new short[480];
            java.util.Arrays.fill(pcm, (short)(i == 399 ? 1000 : i == 400 ? -1000 : 0));
            renderer.playDecodedAudio(pcm, 480);
        }
        // 2 s of packets above the line: the 400th goes, faded into the 401st, which starts where it would have.
        assertEquals(400, renderer.writtenData.size());
        assertEquals(Long.valueOf(1), ReflectionHelpers.<Long>getField(renderer, "driftTrimmed"));
        assertEquals(Long.valueOf(0), ReflectionHelpers.<Long>getField(renderer, "lateDropped"));
        short[] faded = renderer.writtenData.get(399);
        assertEquals(1000, faded[0]);
        assertEquals(1000, faded[1]);
        assertEquals((-1000 * 120 + 1000 * 120) / 240, faded[240]);
        assertEquals((-1000 * 239 + 1000) / 240, faded[479]);
        assertEquals(0, renderer.writtenData.get(398)[0]);
    }

    /** What the renderer logs while {@code packets} runs, lines starting with {@code prefix} only. */
    private static List<String> logged(String prefix, Runnable packets) {
        List<String> lines = new ArrayList<>();
        java.util.logging.Logger logger = java.util.logging.Logger.getLogger(com.limelight.LimeLog.class.getName());
        java.util.logging.Handler handler = new java.util.logging.Handler() {
            @Override public void publish(java.util.logging.LogRecord record) {
                if (record.getMessage().startsWith(prefix)) lines.add(record.getMessage());
            }
            @Override public void flush() { }
            @Override public void close() { }
        };
        logger.addHandler(handler);
        try {
            packets.run();
        } finally {
            logger.removeHandler(handler);
        }
        return lines;
    }

    @Test public void aRunOfLatePacketsIsDroppedOneByOneAndLoggedOnceASecond() {
        // Audio beyond the reserve and 40 ms, as after a long stall: every packet of the burst is late.
        ScriptedRenderer renderer = afterAStall();
        renderer.pendingMs = 175;
        List<String> lines = logged("Too much pending audio data", () -> {
            for (int i = 0; i < 50; i++) renderer.play();
            renderer.now += 999;
            renderer.play();
            renderer.now += 1;
            renderer.play();
            renderer.play();
        });
        // Each packet is still dropped and counted; only the lines are fewer.
        assertEquals(0, renderer.nextResult);
        assertEquals(Long.valueOf(53), ReflectionHelpers.<Long>getField(renderer, "lateDropped"));
        assertEquals(List.of(
                "Too much pending audio data: 175 ms, output 30 of 162 ms (1 dropped since the last line)",
                "Too much pending audio data: 175 ms, output 30 of 162 ms (51 dropped since the last line)"), lines);
    }

    @Test public void aRunOfDriftTrimsIsLoggedOnceASecondWithItsCount() {
        int[] results = new int[2400];
        java.util.Arrays.fill(results, 480);
        ScriptedRenderer renderer = new ScriptedRenderer(results);
        ReflectionHelpers.setField(renderer, "sampleRate", 48000);
        ReflectionHelpers.setField(renderer, "channels", 2);
        ReflectionHelpers.setField(renderer, "reserveFrames", 672);
        renderer.queuedFrames = 672;
        renderer.pendingMs = 15;
        // 5 ms packets above the line for 8 s, all inside one second of the renderer's clock.
        List<String> lines = logged("Audio clock drift: trimmed", () -> {
            for (int i = 0; i < 1600; i++) renderer.playDecodedAudio(new short[480], 480);
        });
        long trimmed = ReflectionHelpers.<Long>getField(renderer, "driftTrimmed");
        assertTrue("several packets go in 8 s: " + trimmed, trimmed > 1);
        assertEquals(1600 - trimmed, renderer.writtenData.size());
        assertEquals(List.of(
                "Audio clock drift: trimmed a packet, pending 15 ms, output 14 of 14 ms (1 trimmed, 1 since the last line)"),
                lines);

        renderer.now += 1000;
        lines = logged("Audio clock drift: trimmed", () -> {
            for (int i = 0; i < 800; i++) renderer.playDecodedAudio(new short[480], 480);
        });
        long later = ReflectionHelpers.<Long>getField(renderer, "driftTrimmed");
        assertTrue(later > trimmed);
        assertEquals(List.of("Audio clock drift: trimmed a packet, pending 15 ms, output 14 of 14 ms (" + (trimmed + 1)
                + " trimmed, " + trimmed + " since the last line)"), lines);
    }

    @Test public void aSteadyOutputIsNeverTrimmed() {
        int[] results = new int[2000];
        java.util.Arrays.fill(results, 480);
        ScriptedRenderer renderer = new ScriptedRenderer(results);
        ReflectionHelpers.setField(renderer, "sampleRate", 48000);
        ReflectionHelpers.setField(renderer, "channels", 2);
        ReflectionHelpers.setField(renderer, "reserveFrames", 672);
        // Pairs of packets: the first sees its partner waiting, the second only the output.
        for (int i = 0; i < 2000; i++) {
            renderer.queuedFrames = 672 - 240 * (i % 2);
            renderer.pendingMs = i % 2 == 0 ? 5 : 0;
            renderer.playDecodedAudio(new short[480], 480);
        }
        assertEquals(2000, renderer.writtenData.size());
        assertEquals(Long.valueOf(0), ReflectionHelpers.<Long>getField(renderer, "driftTrimmed"));
    }

    @Test public void audioTrackDropLateDoesNotLatchWhenQueuedExceedsReserveWithLowPending() {
        ScriptedRenderer renderer = new ScriptedRenderer(1440, 1440, 1440);
        ReflectionHelpers.setField(renderer, "sampleRate", 48000);
        ReflectionHelpers.setField(renderer, "channels", 6);
        ReflectionHelpers.setField(renderer, "reserveFrames", 3844);
        // Simulate a lagging playback head reporting 500 ms queued on an 80 ms track.
        renderer.queuedFrames = 24000;
        renderer.pendingMs = 0;
        renderer.playDecodedAudio(new short[1440], 1440);
        assertEquals(1, renderer.nextResult);
        assertEquals(Long.valueOf(0), ReflectionHelpers.<Long>getField(renderer, "lateDropped"));

        renderer.pendingMs = 35;
        renderer.playDecodedAudio(new short[1440], 1440);
        assertEquals(2, renderer.nextResult);
        assertEquals(Long.valueOf(0), ReflectionHelpers.<Long>getField(renderer, "lateDropped"));

        // Genuine network backlog >= 40 ms still drops, then recovers once pendingMs falls.
        renderer.pendingMs = 40;
        renderer.playDecodedAudio(new short[1440], 1440);
        assertEquals(2, renderer.nextResult);
        assertEquals(Long.valueOf(1), ReflectionHelpers.<Long>getField(renderer, "lateDropped"));

        renderer.pendingMs = 10;
        renderer.playDecodedAudio(new short[1440], 1440);
        assertEquals(3, renderer.nextResult);
        assertEquals(Long.valueOf(1), ReflectionHelpers.<Long>getField(renderer, "lateDropped"));
    }

    @Test public void failedRecreationIsRetriedByALaterBuffer() {
        int dead = AudioTrack.ERROR_DEAD_OBJECT;
        ScriptedRenderer renderer = new ScriptedRenderer(dead, dead, 6);
        renderer.recreationSucceeds = false;
        renderer.play();
        assertEquals(1, renderer.recreations);
        renderer.now += 1000;
        renderer.recreationSucceeds = true;
        renderer.play();
        assertEquals(2, renderer.recreations);
        assertEquals(3, renderer.nextResult);
    }

    private static final class RecordingEncodedRenderer extends AndroidAudioRenderer {
        final List<String> events = java.util.Collections.synchronizedList(new ArrayList<>());
        int[] created;
        Runnable onCreate;
        Runnable onWrite;
        Runnable onPauseAndFlush;
        Runnable onResume;
        boolean takesSpdif = true;
        Boolean routeTakes;
        int leastBuffer = 1024;
        AudioTrack track;
        long now = 1000;

        RecordingEncodedRenderer() {
            super(null, false, null);
        }

        @Override boolean outputTakesSpdif() { return takesSpdif; }
        @Override Boolean routeTakesSpdif(AudioTrack track) { return routeTakes; }
        @Override int minEncodedBuffer(int channelMask, int encoding) { return leastBuffer; }
        @Override long uptimeMillis() { return now; }

        @Override AudioTrack createEncodedTrack(int encoding, int channelMask, int bufferBytes) {
            events.add("create");
            created = new int[] {encoding, channelMask, bufferBytes};
            if (onCreate != null) {
                onCreate.run();
            }
            return track;
        }

        @Override int writeEncoded(byte[] frame, int length) {
            if (track != null) return super.writeEncoded(frame, length);
            if (onWrite != null) {
                onWrite.run();
            }
            events.add("write:" + length);
            return length;
        }

        @Override void pauseAndFlushEncodedTrack(AudioTrack track) {
            events.add("pause+flush");
            if (onPauseAndFlush != null) {
                onPauseAndFlush.run();
            }
        }

        @Override void resumeEncodedTrack(AudioTrack track) {
            events.add("resume");
            if (onResume != null) {
                onResume.run();
            }
        }

        @Override int pendingAudioMs() {
            return 0;
        }
    }

    /** Surround for an optical receiver leaves the device as stereo, in whole bursts. */
    @Test public void opticalPassthroughOpensAStereoCarrierForSurround() {
        com.limelight.nvstream.jni.MoonBridge.AudioConfiguration surround =
                new com.limelight.nvstream.jni.MoonBridge.AudioConfiguration(6, 0x3F);
        for (boolean spdif : new boolean[] {true, false}) {
            RecordingEncodedRenderer renderer = new RecordingEncodedRenderer();
            renderer.setSpdif(spdif);
            assertEquals(0, renderer.setupEncoded(surround, com.limelight.nvstream.jni.MoonBridge.AUDIO_CODEC_AC3));
            assertEquals(spdif ? AudioFormat.ENCODING_IEC61937 : AudioFormat.ENCODING_AC3, renderer.created[0]);
            assertEquals(spdif ? AudioFormat.CHANNEL_OUT_STEREO : AudioFormat.CHANNEL_OUT_5POINT1, renderer.created[1]);
            if (spdif) {
                assertEquals(0, renderer.created[2] % Spdif.BURST_BYTES);
                assertTrue(renderer.created[2] >= 4 * Spdif.BURST_BYTES);
            }
            renderer.cleanup();
        }
    }

    /** A track that takes so many shorts a write, and keeps what it was given. */
    private static final class ShortTrack extends AudioTrack {
        final java.util.ArrayDeque<Integer> takes = new java.util.ArrayDeque<>();
        final List<Integer> written = new ArrayList<>();
        boolean released;

        ShortTrack(Integer... takes) {
            super(android.media.AudioManager.STREAM_MUSIC, 48000, AudioFormat.CHANNEL_OUT_STEREO,
                    AudioFormat.ENCODING_PCM_16BIT, 48000, MODE_STREAM);
            this.takes.addAll(List.of(takes));
        }

        @Override public int write(short[] data, int offset, int size, int mode) {
            int n = takes.isEmpty() ? size : Math.min(size, takes.remove());
            if (n > 0) written.add(n);
            return n;
        }

        @Override public void release() {
            released = true;
            super.release();
        }
    }

    private static final com.limelight.nvstream.jni.MoonBridge.AudioConfiguration SURROUND =
            new com.limelight.nvstream.jni.MoonBridge.AudioConfiguration(6, 0x3F);

    private static byte[] ac3Frame() {
        byte[] frame = new byte[1792];  // 448 kbit/s at 48 kHz.
        frame[0] = 0x0B;
        frame[1] = 0x77;
        frame[4] = 30;
        frame[5] = 8 << 3;
        return frame;
    }

    private static RecordingEncodedRenderer optical(AudioTrack track, int[] refused) {
        RecordingEncodedRenderer renderer = new RecordingEncodedRenderer();
        renderer.setSpdif(true);
        renderer.track = track;
        renderer.setSpdifRefusedListener(() -> refused[0]++);
        return renderer;
    }

    /** On an output that takes no bursts they are loud noise: none may be sent there, however the stream got to it. */
    @Test public void noBurstGoesToAnOutputWithoutOpticalSound() {
        byte[] frame = ac3Frame();
        for (String way : new String[] {"at the start", "no buffer", "made again", "picked", "moved by Android"}) {
            ShortTrack track = new ShortTrack();
            int[] refused = {0};
            RecordingEncodedRenderer renderer = optical(track, refused);
            renderer.takesSpdif = !way.equals("at the start");
            if (way.equals("no buffer")) renderer.leastBuffer = AudioTrack.ERROR_BAD_VALUE;
            assertEquals("the stream starts all the same", 0,
                    renderer.setupEncoded(SURROUND, com.limelight.nvstream.jni.MoonBridge.AUDIO_CODEC_AC3));
            renderer.routeTakes = renderer.created == null ? null : Boolean.TRUE;
            renderer.playEncodedAudio(frame, frame.length);
            int before = track.written.size();
            assertEquals(way, renderer.created == null ? 0 : 1, before);
            switch (way) {
                case "made again":
                    renderer.takesSpdif = false;
                    track.takes.add(AudioTrack.ERROR_DEAD_OBJECT);
                    break;
                case "picked":
                    renderer.takesSpdif = false;
                    renderer.setOutputPreference(AudioOutputSupport.OUTPUT_SPEAKER);
                    break;
                case "moved by Android":
                    renderer.routeTakes = false;
                    break;
                default:
            }
            for (int i = 0; i < 6; i++) {
                renderer.playEncodedAudio(frame, frame.length);
                renderer.now += 1000;
            }
            assertEquals(way, before, track.written.size());
            assertEquals(way + ": Opus instead, said once", 1, refused[0]);
            renderer.cleanup();
        }
    }

    /** A TV that switches its mode has no such output for a moment. */
    @Test public void opticalSoundComesBackAfterAShortGap() {
        byte[] frame = ac3Frame();
        ShortTrack track = new ShortTrack(Spdif.BURST_WORDS, AudioTrack.ERROR_DEAD_OBJECT);
        int[] refused = {0};
        RecordingEncodedRenderer renderer = optical(track, refused);
        renderer.setupEncoded(SURROUND, com.limelight.nvstream.jni.MoonBridge.AUDIO_CODEC_AC3);
        renderer.routeTakes = true;
        renderer.playEncodedAudio(frame, frame.length);
        renderer.takesSpdif = false;
        renderer.playEncodedAudio(frame, frame.length);
        renderer.now += 1000;
        renderer.playEncodedAudio(frame, frame.length);
        renderer.takesSpdif = true;
        renderer.now += 1000;
        renderer.playEncodedAudio(frame, frame.length);
        renderer.playEncodedAudio(frame, frame.length);
        assertEquals(List.of(Spdif.BURST_WORDS, Spdif.BURST_WORDS), track.written);
        assertEquals(0, refused[0]);
        renderer.cleanup();
    }

    @Test public void aNewOpticalTrackWaitsForAndroidToSayWhereItPlays() {
        byte[] frame = ac3Frame();
        ShortTrack track = new ShortTrack();
        RecordingEncodedRenderer renderer = optical(track, new int[1]);
        renderer.setupEncoded(SURROUND, com.limelight.nvstream.jni.MoonBridge.AUDIO_CODEC_AC3);
        renderer.playEncodedAudio(frame, frame.length);
        assertTrue(track.written.isEmpty());
        renderer.now += 500;
        renderer.playEncodedAudio(frame, frame.length);
        assertEquals("it never says", List.of(Spdif.BURST_WORDS), track.written);
        renderer.cleanup();
    }

    /** The receiver finds a burst by its first words: half of one left in the track would shift all that follow. */
    @Test public void onlyWholeBurstsReachTheReceiver() {
        byte[] frame = ac3Frame();
        ShortTrack track = new ShortTrack(1001, 2071, 1000, 0);
        RecordingEncodedRenderer renderer = optical(track, new int[1]);
        renderer.setupEncoded(SURROUND, com.limelight.nvstream.jni.MoonBridge.AUDIO_CODEC_AC3);
        renderer.routeTakes = true;
        renderer.playEncodedAudio(frame, frame.length);
        assertEquals("written on to its end", List.of(1001, 2071), track.written);
        assertEquals(List.of("create"), renderer.events);
        renderer.playEncodedAudio(frame, frame.length);
        assertEquals("cut short: out with it", List.of("create", "pause+flush", "resume"), renderer.events);
        renderer.cleanup();
    }

    @Test public void passthroughLocalMutePausesFlushesDiscardsFramesAndResumesCleanly() {
        RecordingEncodedRenderer renderer = new RecordingEncodedRenderer();

        // Before passthrough setup, linear local gain is supported.
        assertTrue(renderer.supportsLocalGain());

        // Set up AC-3 5.1 passthrough.
        com.limelight.nvstream.jni.MoonBridge.AudioConfiguration config =
                new com.limelight.nvstream.jni.MoonBridge.AudioConfiguration(6, 0x3F);
        assertEquals(0, renderer.setupEncoded(config, com.limelight.nvstream.jni.MoonBridge.AUDIO_CODEC_AC3));
        assertFalse("Compressed passthrough does not support linear local gain",
                renderer.supportsLocalGain());

        byte[] frame = new byte[256];
        renderer.playEncodedAudio(frame, frame.length);
        assertEquals(List.of("create", "write:256"), renderer.events);

        // Local mute pauses & flushes immediately and discards complete compressed frames while muted.
        renderer.setLocalMuted(true);
        renderer.playEncodedAudio(frame, frame.length);
        renderer.playEncodedAudio(frame, frame.length);
        assertEquals(List.of("create", "write:256", "pause+flush"), renderer.events);

        // Unmuting resumes cleanly on the next complete compressed frame.
        renderer.setLocalMuted(false);
        renderer.playEncodedAudio(frame, frame.length);
        assertEquals(List.of("create", "write:256", "pause+flush", "resume", "write:256"), renderer.events);

        // Setting local volume to 0 also mutes & discards encoded frames cleanly.
        renderer.events.clear();
        renderer.setLocalVolume(0.0f);
        renderer.playEncodedAudio(frame, frame.length);
        assertEquals(List.of("pause+flush"), renderer.events);
        renderer.setLocalVolume(1.0f);
        renderer.playEncodedAudio(frame, frame.length);
        assertEquals(List.of("pause+flush", "resume", "write:256"), renderer.events);

        renderer.cleanup();
        assertTrue("After cleanup passthrough is inactive", renderer.supportsLocalGain());
    }

    @Test public void passthroughMuteToggleNeverRacesToResumeWhileMuted() throws Exception {
        AtomicInteger resumedWhileMuted = new AtomicInteger();
        CountDownLatch insidePause = new CountDownLatch(1);
        CountDownLatch allowPauseFinish = new CountDownLatch(1);
        RecordingEncodedRenderer renderer = new RecordingEncodedRenderer();
        renderer.onPauseAndFlush = () -> {
            insidePause.countDown();
            try {
                allowPauseFinish.await(2, TimeUnit.SECONDS);
            } catch (InterruptedException e) {
                Thread.currentThread().interrupt();
            }
        };
        renderer.onResume = () -> {
            if (renderer.isEffectivelyMuted()) {
                resumedWhileMuted.incrementAndGet();
            }
        };

        com.limelight.nvstream.jni.MoonBridge.AudioConfiguration config =
                new com.limelight.nvstream.jni.MoonBridge.AudioConfiguration(6, 0x3F);
        assertEquals(0, renderer.setupEncoded(config, com.limelight.nvstream.jni.MoonBridge.AUDIO_CODEC_AC3));

        Thread muter = new Thread(() -> renderer.setLocalMuted(true));
        muter.start();
        assertTrue(insidePause.await(2, TimeUnit.SECONDS));

        // playEncodedAudio waits on muteLock until pauseAndFlushEncodedTrack completes, then sees muted state.
        byte[] frame = new byte[256];
        Thread player = new Thread(() -> renderer.playEncodedAudio(frame, frame.length));
        player.start();
        allowPauseFinish.countDown();
        muter.join(2000);
        player.join(2000);

        assertEquals("Encoded track must never resume while muted", 0, resumedWhileMuted.get());
        renderer.cleanup();
    }

    @Test public void passthroughBuildTrackSynchronizesMuteStateWhenTrackPublishes() {
        boolean[] leaveMuted = {false};
        RecordingEncodedRenderer renderer = new RecordingEncodedRenderer();
        renderer.onCreate = () -> {
            // Simulate concurrent UI mute toggle arriving while AudioTrack is being built.
            renderer.setLocalMuted(true);
            if (!leaveMuted[0]) {
                renderer.setLocalMuted(false);
            }
        };

        com.limelight.nvstream.jni.MoonBridge.AudioConfiguration config =
                new com.limelight.nvstream.jni.MoonBridge.AudioConfiguration(6, 0x3F);
        assertEquals(0, renderer.setupEncoded(config, com.limelight.nvstream.jni.MoonBridge.AUDIO_CODEC_AC3));
        byte[] frame = new byte[128];
        renderer.playEncodedAudio(frame, frame.length);
        assertEquals("Transient mute+unmute during createEncodedTrack must leave track playing",
                List.of("create", "write:128"), renderer.events);
        renderer.cleanup();

        // When muted state remains active at track publication, buildTrack pauses immediately inside muteLock.
        renderer.events.clear();
        leaveMuted[0] = true;
        assertEquals(0, renderer.setupEncoded(config, com.limelight.nvstream.jni.MoonBridge.AUDIO_CODEC_AC3));
        renderer.playEncodedAudio(frame, frame.length);
        assertEquals(List.of("create", "pause+flush"), renderer.events);
        renderer.setLocalMuted(false);
        renderer.playEncodedAudio(frame, frame.length);
        assertEquals(List.of("create", "pause+flush", "resume", "write:128"), renderer.events);
        renderer.cleanup();
    }

    @Test public void passthroughMuteDuringBlockingWriteFlushesAdmittedStaleFrame() throws Exception {
        CountDownLatch insideWrite = new CountDownLatch(1);
        CountDownLatch muteDone = new CountDownLatch(1);
        boolean[] interceptWrite = {true};
        RecordingEncodedRenderer renderer = new RecordingEncodedRenderer();
        renderer.onWrite = () -> {
            if (interceptWrite[0]) {
                interceptWrite[0] = false;
                insideWrite.countDown();
                try {
                    assertTrue(muteDone.await(2, TimeUnit.SECONDS));
                } catch (InterruptedException e) {
                    Thread.currentThread().interrupt();
                }
            }
        };

        com.limelight.nvstream.jni.MoonBridge.AudioConfiguration config =
                new com.limelight.nvstream.jni.MoonBridge.AudioConfiguration(6, 0x3F);
        assertEquals(0, renderer.setupEncoded(config, com.limelight.nvstream.jni.MoonBridge.AUDIO_CODEC_AC3));

        byte[] frame = new byte[256];
        Thread player = new Thread(() -> renderer.playEncodedAudio(frame, frame.length));
        player.start();
        assertTrue(insideWrite.await(2, TimeUnit.SECONDS));

        // UI mutes and flushes while the audio thread is between releasing muteLock and finishing writeEncoded.
        renderer.setLocalMuted(true);
        muteDone.countDown();
        player.join(2000);

        // Post-write generation check must immediately flush the stale admitted frame!
        assertEquals(List.of("create", "pause+flush", "write:256", "pause+flush"), renderer.events);
        assertEquals(Long.valueOf(0), ReflectionHelpers.<Long>getField(renderer, "droppedWrites"));

        // Subsequent unmute + fresh frame resumes cleanly onto an empty track.
        renderer.setLocalMuted(false);
        renderer.playEncodedAudio(frame, frame.length);
        assertEquals(List.of("create", "pause+flush", "write:256", "pause+flush", "resume", "write:256"), renderer.events);
        renderer.cleanup();
    }

    @Test public void passthroughRapidMuteAndUnmuteDuringWriteStillFlushesStaleFrame() throws Exception {
        CountDownLatch insideWrite = new CountDownLatch(1);
        CountDownLatch toggleDone = new CountDownLatch(1);
        boolean[] interceptWrite = {true};
        RecordingEncodedRenderer renderer = new RecordingEncodedRenderer();
        renderer.onWrite = () -> {
            if (interceptWrite[0]) {
                interceptWrite[0] = false;
                insideWrite.countDown();
                try {
                    assertTrue(toggleDone.await(2, TimeUnit.SECONDS));
                } catch (InterruptedException e) {
                    Thread.currentThread().interrupt();
                }
            }
        };

        com.limelight.nvstream.jni.MoonBridge.AudioConfiguration config =
                new com.limelight.nvstream.jni.MoonBridge.AudioConfiguration(6, 0x3F);
        assertEquals(0, renderer.setupEncoded(config, com.limelight.nvstream.jni.MoonBridge.AUDIO_CODEC_AC3));

        byte[] frame = new byte[256];
        Thread player = new Thread(() -> renderer.playEncodedAudio(frame, frame.length));
        player.start();
        assertTrue(insideWrite.await(2, TimeUnit.SECONDS));

        // Rapid mute followed immediately by unmute while writeEncoded is still running.
        renderer.setLocalMuted(true);
        renderer.setLocalMuted(false);
        toggleDone.countDown();
        player.join(2000);

        // muteGeneration changed, so the admitted frame must still be flushed and track left paused until fresh resume.
        assertEquals(List.of("create", "pause+flush", "write:256", "pause+flush"), renderer.events);

        // Next fresh frame resumes cleanly.
        renderer.playEncodedAudio(frame, frame.length);
        assertEquals(List.of("create", "pause+flush", "write:256", "pause+flush", "resume", "write:256"), renderer.events);
        renderer.cleanup();
    }

    @Test public void pcmAudioTrackRecreationSerializesConcurrentMuteWithoutStaleGain() throws Exception {
        final List<Float> recordedVolumes = java.util.Collections.synchronizedList(new ArrayList<>());
        final boolean[] muteDuringCreate = {false};
        final boolean[] muteDuringPreferredDevice = {false};

        class VolumeTrackingTrack extends AudioTrack {
            VolumeTrackingTrack(int channelConfig, int sampleRate, int bufferSize) {
                super(new android.media.AudioAttributes.Builder()
                                .setUsage(android.media.AudioAttributes.USAGE_GAME)
                                .setContentType(android.media.AudioAttributes.CONTENT_TYPE_MUSIC)
                                .build(),
                        new android.media.AudioFormat.Builder()
                                .setEncoding(android.media.AudioFormat.ENCODING_PCM_16BIT)
                                .setSampleRate(sampleRate)
                                .setChannelMask(channelConfig)
                                .build(),
                        bufferSize,
                        AudioTrack.MODE_STREAM,
                        android.media.AudioManager.AUDIO_SESSION_ID_GENERATE);
            }

            @Override public int setVolume(float gain) {
                recordedVolumes.add(gain);
                return super.setVolume(gain);
            }
        }

        AndroidAudioRenderer renderer = new AndroidAudioRenderer(RuntimeEnvironment.getApplication(), true, null) {
            @Override AudioTrack createAudioTrack(int channelConfig, int sampleRate, int bufferSize, boolean lowLatency) {
                if (muteDuringCreate[0]) {
                    setLocalMuted(true);
                }
                return new VolumeTrackingTrack(channelConfig, sampleRate, bufferSize);
            }

            @Override android.media.AudioDeviceInfo preferredOutputDevice() {
                if (muteDuringPreferredDevice[0]) {
                    setLocalMuted(true);
                }
                return null;
            }
        };

        com.limelight.nvstream.jni.MoonBridge.AudioConfiguration stereo =
                new com.limelight.nvstream.jni.MoonBridge.AudioConfiguration(2, 0x3);
        assertEquals(0, renderer.setup(stereo, 48000, 240));

        // 1) Mute arrives during createAudioTrack (before track is published): build() must apply 0.0f under gainLock.
        recordedVolumes.clear();
        renderer.setLocalVolume(0.75f);
        renderer.setLocalMuted(false);
        recordedVolumes.clear();
        muteDuringCreate[0] = true;
        assertTrue(renderer.recreateAudioTrack());
        muteDuringCreate[0] = false;
        assertFalse("Recreated track must receive muted gain", recordedVolumes.isEmpty());
        assertEquals(0.0f, recordedVolumes.get(recordedVolumes.size() - 1), 0.0001f);

        // 2) Mute arrives after track is published (during preferredOutputDevice before play()):
        // build() must NOT overwrite 0.0f with a stale pre-mute snapshot.
        renderer.setLocalMuted(false);
        renderer.setLocalVolume(0.8f);
        recordedVolumes.clear();
        muteDuringPreferredDevice[0] = true;
        assertTrue(renderer.recreateAudioTrack());
        muteDuringPreferredDevice[0] = false;
        assertEquals(List.of(0.8f, 0.0f), recordedVolumes);

        // 3) Multi-threaded race: mute + volume changes concurrently with AudioTrack recreation never end with stale non-zero gain.
        for (int round = 0; round < 30; round++) {
            renderer.setLocalMuted(false);
            renderer.setLocalVolume(0.9f);
            recordedVolumes.clear();
            CountDownLatch start = new CountDownLatch(1);
            Thread recreator = new Thread(() -> {
                try { start.await(); } catch (InterruptedException e) { Thread.currentThread().interrupt(); }
                renderer.recreateAudioTrack();
            });
            Thread muter = new Thread(() -> {
                try { start.await(); } catch (InterruptedException e) { Thread.currentThread().interrupt(); }
                renderer.setLocalVolume(0.6f);
                renderer.setLocalMuted(true);
            });
            recreator.start();
            muter.start();
            start.countDown();
            recreator.join(2000);
            muter.join(2000);
            assertTrue(renderer.isLocalMuted());
            assertFalse("Muted track must have had 0.0f applied", recordedVolumes.isEmpty());
            assertEquals("Concurrent recreation must never overwrite mute with stale gain (round " + round + ")",
                    0.0f, recordedVolumes.get(recordedVolumes.size() - 1), 0.0001f);
        }
        renderer.cleanup();
    }
}
