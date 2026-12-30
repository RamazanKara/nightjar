package com.limelight.binding.audio;

import org.junit.Test;
import static org.junit.Assert.*;

public class AudioBufferPolicyTest {
    /** What a simulated stream did: drops by kind, and the audio waiting late in the run. */
    private static final class DriftRun {
        int trims, lateDrops, underruns;
        // The most and least audio waiting (network queue, writer, ring) over the last quarter of the run,
        // in frames: the least is the latency that stays.
        int lateMaxFrames, lateMinFrames = Integer.MAX_VALUE;
    }

    /**
     * An AAudio stream as aaudio_output.c plays it: 5 ms packets in pairs every 10 ms from the host, a
     * blocking writer into a ring capped at the reserve, a device taking 4 ms bursts on its own clock,
     * slower by ppm (negative: faster). heldMs(pair) holds a pair back (a jitter burst); the network
     * hands packets over in order, so those behind it wait too.
     */
    private static DriftRun simulate(int seconds, double ppm, java.util.function.IntUnaryOperator heldMs, boolean trim) {
        final int rate = 48000, packet = 240, burst = 192;
        int reserve = AudioBufferPolicy.reserveStartFrames(burst, rate);
        AudioBufferPolicy.DriftTrim drift = new AudioBufferPolicy.DriftTrim();
        DriftRun run = new DriftRun();
        java.util.ArrayDeque<Long> network = new java.util.ArrayDeque<>();
        long endUs = seconds * 1000000L;
        double burstUs = 4000 * (1 + ppm / 1e6), nextBurstUs = 0;
        long nextPairUs = 0, releasedUs = 0;
        int pair = 0, ring = 0, writing = 0;
        boolean primed = false;
        for (long now = 0; now < endUs; now += 100) {
            while (nextPairUs <= now) {
                releasedUs = Math.max(releasedUs, nextPairUs + heldMs.applyAsInt(pair++) * 1000L);
                network.add(releasedUs);
                network.add(releasedUs);
                nextPairUs += 10000;
            }
            while (writing == 0 && !network.isEmpty() && network.peek() <= now) {
                network.poll();
                int pendingMs = 0;
                for (long at : network) if (at <= now) pendingMs += 5;
                if (AudioBufferPolicy.dropLate(pendingMs, ring, reserve, rate)) run.lateDrops++;
                else if (trim && drift.trim(pendingMs * rate / 1000, ring, reserve, packet, rate)) run.trims++;
                else writing = packet;
            }
            int room = Math.min(writing, reserve - ring);
            ring += room;
            writing -= room;
            if (!primed && ring >= reserve) primed = true;
            if (now >= nextBurstUs) {
                nextBurstUs += burstUs;
                if (primed) {
                    if (ring < burst) {
                        run.underruns++;
                        primed = false;
                    }
                    ring -= Math.min(ring, burst);
                }
            }
            if (now >= endUs * 3 / 4) {
                int waiting = ring + writing;
                for (long at : network) if (at <= now) waiting += packet;
                run.lateMaxFrames = Math.max(run.lateMaxFrames, waiting);
                run.lateMinFrames = Math.min(run.lateMinFrames, waiting);
            }
        }
        return run;
    }

    @Test public void aSlowDeviceClockIsTrimmedAPacketAtATimeInsteadOfCreepingToTheLateBound() {
        // 35 ppm measured: 42 ms of surplus in 20 minutes. Without the trim it reaches the 40 ms late bound within 30.
        DriftRun untrimmed = simulate(1800, 35, pair -> 0, false);
        assertTrue("untrimmed: " + untrimmed.lateDrops + " late drops", untrimmed.lateDrops > 0);
        DriftRun steady = simulate(60, 0, pair -> 0, true);
        for (double ppm : new double[] {35, 300}) {
            DriftRun run = simulate(ppm > 100 ? 120 : 1200, ppm, pair -> 0, true);
            assertEquals(ppm + " ppm", 0, run.lateDrops);
            // 42 ms or 36 ms of surplus, 5 ms a trim, less what stays below the trim line.
            assertTrue(ppm + " ppm: " + run.trims + " trims", run.trims >= 4 && run.trims <= 10);
            // What stays is at most a packet or two over steady state, never the 40 ms the late bound allows.
            assertTrue(ppm + " ppm: at least " + run.lateMinFrames + " frames waiting, " + steady.lateMinFrames +
                    " steady", run.lateMinFrames <= steady.lateMinFrames + 2 * 240);
            assertTrue(ppm + " ppm: at most " + run.lateMaxFrames + " frames waiting, " + steady.lateMaxFrames +
                    " steady", run.lateMaxFrames <= steady.lateMaxFrames + 4 * 240);
        }
    }

    @Test public void steadyStateFastDevicesAndJitterBurstsAreNeverTrimmed() {
        // A 30 ms hold every 3 s, and every 0.5 s a 12 ms one: the burst after it refills, nothing is surplus.
        java.util.function.IntUnaryOperator jitter = pair -> pair % 300 == 7 ? 30 : pair % 50 == 3 ? 12 : 0;
        for (double ppm : new double[] {0, -35, -300}) {
            for (boolean bursts : new boolean[] {false, true}) {
                DriftRun run = simulate(300, ppm, bursts ? jitter : pair -> 0, true);
                assertEquals(ppm + " ppm, bursts " + bursts, 0, run.trims);
                assertEquals(ppm + " ppm, bursts " + bursts, 0, run.lateDrops);
            }
        }
        // Jitter on top of drift still trims only the drift.
        DriftRun run = simulate(1200, 35, jitter, true);
        assertEquals(0, run.lateDrops);
        assertTrue(run.trims + " trims", run.trims >= 6 && run.trims <= 10);
    }

    @Test public void theTrimNeedsTwoSecondsAboveTheLineInARow() {
        AudioBufferPolicy.DriftTrim trim = new AudioBufferPolicy.DriftTrim();
        // 400 packets of 5 ms are 2 s: the 400th trims, a dip on the way starts over.
        for (int i = 1; i < 400; i++) assertFalse(trim.trim(481, 672, 672, 240, 48000));
        assertFalse("one packet above the reserve is not surplus", trim.trim(240, 672, 672, 240, 48000));
        for (int i = 1; i < 400; i++) assertFalse(trim.trim(481, 672, 672, 240, 48000));
        assertTrue(trim.trim(481, 672, 672, 240, 48000));
        assertFalse("starts over after a trim", trim.trim(481, 672, 672, 240, 48000));
        trim.reset();
        assertFalse(trim.trim(481, 672, 672, 0, 48000));
        assertFalse(trim.trim(481, 672, 672, 240, 0));
    }

    @Test public void aaudioIsReopenedUntilItKeepsDyingRightAfterReopening() {
        assertTrue(AudioBufferPolicy.reopenAAudio(0));
        assertTrue(AudioBufferPolicy.reopenAAudio(AudioBufferPolicy.MAX_QUICK_REOPENS - 1));
        assertFalse(AudioBufferPolicy.reopenAAudio(AudioBufferPolicy.MAX_QUICK_REOPENS));
    }
    @Test public void underrunsGrowOneBurstAndCleanPlaybackRecoversSlowly() {
        AudioBufferPolicy policy = new AudioBufferPolicy(192, 1920, 384, 0, 0);
        assertEquals(384, policy.sample(10, 999));
        assertEquals(576, policy.sample(10, 1000));
        assertEquals(768, policy.sample(11, 2000));
        assertEquals(768, policy.sample(11, 31000));
        assertEquals(576, policy.sample(11, 32000));
        assertEquals(384, policy.sample(11, 62000));
        assertEquals(384, policy.sample(11, 92000));
    }

    @Test public void growthIsBoundedByCapacityAndEightBursts() {
        for (int capacity : new int[] {576, 1920}) {
            AudioBufferPolicy policy = new AudioBufferPolicy(192, capacity, 384, 0, 0);
            int frames = 0;
            for (int i = 1; i < 100; i++) frames = policy.sample(i, i * 1000L);
            assertEquals(Math.min(capacity, 1536), frames);
        }
    }

    @Test public void counterResetsAndMissingMeasurementsCannotTriggerShrink() {
        AudioBufferPolicy policy = new AudioBufferPolicy(240, 2400, 480, 10, 0);
        assertEquals(720, policy.sample(11, 1000));
        assertEquals(720, policy.sample(-1, 31000));
        assertEquals(720, policy.sample(0, 32000));
        policy.applied(960);
        assertEquals(960, policy.sample(0, 33000));
    }

    @Test public void platformMinimumAndRejectedSizeRequestsRemainSafe() {
        AudioBufferPolicy policy = new AudioBufferPolicy(120, 2400, 1440, 0, 0);
        assertEquals(1440, policy.sample(0, 30000));
        policy.applied(-1);
        assertEquals(1440, policy.sample(1, 31000));
    }

    @Test public void oldApiSurroundBeforeApi32EffectsAndResamplingUseAudioTrack() {
        assertTrue(AudioBufferPolicy.useAAudio(27, 2, false, 48000, 48000));
        assertFalse(AudioBufferPolicy.useAAudio(26, 2, false, 48000, 48000));
        assertFalse(AudioBufferPolicy.useAAudio(31, 4, false, 48000, 48000));
        assertFalse(AudioBufferPolicy.useAAudio(31, 6, false, 48000, 48000));
        assertFalse(AudioBufferPolicy.useAAudio(31, 8, false, 48000, 48000));
        assertFalse(AudioBufferPolicy.useAAudio(31, 12, false, 48000, 48000));
        assertTrue(AudioBufferPolicy.useAAudio(32, 4, false, 48000, 48000));
        assertTrue(AudioBufferPolicy.useAAudio(32, 6, false, 48000, 48000));
        assertTrue(AudioBufferPolicy.useAAudio(32, 8, false, 48000, 48000));
        assertTrue(AudioBufferPolicy.useAAudio(32, 12, false, 48000, 48000));
        assertFalse(AudioBufferPolicy.useAAudio(36, 0, false, 48000, 48000));
        assertFalse(AudioBufferPolicy.useAAudio(36, 1, false, 48000, 48000));
        assertFalse(AudioBufferPolicy.useAAudio(36, 2, true, 48000, 48000));
        assertFalse(AudioBufferPolicy.useAAudio(36, 6, true, 48000, 48000));
        assertFalse(AudioBufferPolicy.useAAudio(36, 2, false, 48000, 44100));
        assertFalse(AudioBufferPolicy.useAAudio(36, 6, false, 48000, 44100));
        // Amlogic HDMI HALs silently desync in AAudio low-latency mode (Rubylight #246).
        assertFalse(AudioBufferPolicy.useAAudio(34, 2, false, 48000, 48000, "amlogic"));
        assertFalse(AudioBufferPolicy.useAAudio(34, 6, false, 48000, 48000, "Amlogic"));
        assertTrue(AudioBufferPolicy.useAAudio(34, 2, false, 48000, 48000, "qcom"));
    }

    @Test public void repeatedStarvationAtTheLimitRequestsFallback() {
        AudioBufferPolicy policy = new AudioBufferPolicy(192, 576, 384, 0, 0);
        assertEquals(576, policy.sample(1, 1000));
        assertFalse(policy.needsFallback());
        for (int i = 2; i <= 4; i++) {
            policy.sample(i * 10, i * 5000L);
            assertEquals(i == 4, policy.needsFallback());
        }
    }

    // Odin 2 Portal in #15: packet 240, fast path denied. Its capacity 2886 = 3 * (960 + 2) is AOSP's
    // calculateMinFrameCount, so getMinBufferSize is taken as 2886 frames, with a granted capacity to match.
    private static final int ODIN_MIN_BUFFER = 2886;
    private static final int ODIN_CAPACITY = AudioBufferPolicy.trackCapacityFrames(240, ODIN_MIN_BUFFER, 192);

    private static AudioBufferPolicy deniedFastPath() {
        int floor = AudioBufferPolicy.trackFloorFrames(33, AudioBufferPolicy.PERF_NONE, true, 240, ODIN_MIN_BUFFER, 192);
        int step = AudioBufferPolicy.trackStepFrames(false, 240, 192);
        return AudioBufferPolicy.forTrack(step, ODIN_CAPACITY, floor, 480, 0, 0, AudioBufferPolicy.maxReserveFrames(48000));
    }

    @Test public void deniedFastPathFloorsAtTheFrameworkMinimum() {
        assertEquals(2886, AudioBufferPolicy.trackFloorFrames(33, AudioBufferPolicy.PERF_NONE, true, 240, 2886, 192));
        assertEquals(2886, AudioBufferPolicy.trackFloorFrames(33, AudioBufferPolicy.PERF_POWER_SAVING, false, 240, 2886, 192));
        // A tiny platform minimum never drops below two packets.
        assertEquals(480, AudioBufferPolicy.trackFloorFrames(33, AudioBufferPolicy.PERF_NONE, false, 240, 100, 192));
        // Android 7.x cannot report the mode: a plain track is a normal-mixer track.
        assertEquals(2886, AudioBufferPolicy.trackFloorFrames(25, -1, false, 240, 2886, 192));
    }

    @Test public void deniedFastPathNeverShrinksBelowTheFloor() {
        AudioBufferPolicy policy = deniedFastPath();
        // The 480 frames requested in #15 are far below the floor.
        assertEquals(2886, policy.sample(0, 1000));
        for (long t = 30000; t < 600000; t += 1000) assertEquals(2886, policy.sample(0, t));
    }

    @Test public void deniedFastPathStillGrowsOnUnderrunsAndShrinksBackToTheFloor() {
        AudioBufferPolicy policy = deniedFastPath();
        assertEquals(2886, policy.sample(0, 1000));
        assertEquals(3126, policy.sample(5, 2000));
        assertEquals(3366, policy.sample(9, 3000));
        // Growth up to six steps above the floor, as before: 40 ms is less than that.
        int frames = 0;
        for (int i = 1; i < 50; i++) frames = policy.sample(10 + i, 3000 + i * 1000L);
        assertEquals(2886 + 6 * 240, frames);
        assertTrue(frames <= ODIN_CAPACITY);
        policy.applied(3366);
        assertEquals(3366, policy.sample(59, 60000));
        assertEquals(3126, policy.sample(59, 83000));
        assertEquals(2886, policy.sample(59, 114000));
        assertEquals(2886, policy.sample(59, 145000));
    }

    @Test public void fastTrackKeepsTheSmallFloor() {
        // The two-packet floor stays whatever the output burst or the framework minimum.
        assertEquals(480, AudioBufferPolicy.trackFloorFrames(33, AudioBufferPolicy.PERF_LOW_LATENCY, true, 240, 2886, 192));
        assertEquals(480, AudioBufferPolicy.trackFloorFrames(33, AudioBufferPolicy.PERF_LOW_LATENCY, false, 240, 0, 192));
        // Android 7.x: a low latency request counts as granted.
        assertEquals(480, AudioBufferPolicy.trackFloorFrames(25, -1, true, 240, 1920, 192));

        AudioBufferPolicy policy = AudioBufferPolicy.forTrack(
                AudioBufferPolicy.trackStepFrames(true, 240, 192), 1920, 480, 480, 0, 0, AudioBufferPolicy.maxReserveFrames(48000));
        assertEquals(480, policy.sample(0, 1000));
        assertEquals(720, policy.sample(1, 2000));
        assertEquals(480, policy.sample(1, 32000));
        int frames = 0;
        for (int i = 2; i < 50; i++) frames = policy.sample(i, 32000 + i * 1000L);
        assertEquals("same eight-packet bound as before", 1920, frames);
    }

    // Retroid Pocket 6, 5.1 and 7.1: perfMode=none, framework minimum 3844 frames, capacity 5520 as measured.
    @Test public void surroundTrackOnTheNormalMixerNeverShrinksBelowItsMinimum() {
        assertEquals(3844, AudioBufferPolicy.trackFloorFrames(33, AudioBufferPolicy.PERF_NONE, true, 240, 3844, 192));
        assertEquals(5520, AudioBufferPolicy.trackCapacityFrames(240, 3844, 192));
        AudioBufferPolicy policy = AudioBufferPolicy.forTrack(
                AudioBufferPolicy.trackStepFrames(false, 240, 192), 5520, 3844, 3844, 0, 0, AudioBufferPolicy.maxReserveFrames(48000));
        assertEquals(3844, policy.sample(0, 1000));
        for (long t = 30000; t < 600000; t += 1000) assertEquals(3844, policy.sample(0, t));
        // Underruns still grow it, within the capacity.
        assertEquals(4084, policy.sample(3, 700000));
    }

    @Test public void growthStepFollowsTheOutputBurstOffTheFastPath() {
        assertEquals(240, AudioBufferPolicy.trackStepFrames(true, 240, 960));
        assertEquals(240, AudioBufferPolicy.trackStepFrames(false, 240, 0));
        assertEquals(480, AudioBufferPolicy.trackStepFrames(false, 240, 480));
    }

    @Test public void requestedCapacityHoldsTheFloorAndSixGrowthSteps() {
        assertEquals(1920, AudioBufferPolicy.trackCapacityFrames(240, 0, 0));
        assertEquals(1920, AudioBufferPolicy.trackCapacityFrames(240, 0, 192));
        assertEquals(2400, AudioBufferPolicy.trackCapacityFrames(240, 960, 192));
        assertEquals(4560, AudioBufferPolicy.trackCapacityFrames(240, 2886, 192));
        // A 960-frame burst still leaves six steps of 960 above the floor.
        int capacity = AudioBufferPolicy.trackCapacityFrames(240, 2886, 960);
        assertTrue(capacity >= 2886 + 6 * 960);
        assertEquals(0, capacity % 240);
    }

    @Test public void outputBurstPropertyIsParsedSafely() {
        assertEquals(192, AudioBufferPolicy.parseFrames("192"));
        assertEquals(192, AudioBufferPolicy.parseFrames(" 192 "));
        assertEquals(0, AudioBufferPolicy.parseFrames(null));
        assertEquals(0, AudioBufferPolicy.parseFrames(""));
        assertEquals(0, AudioBufferPolicy.parseFrames("abc"));
        assertEquals(0, AudioBufferPolicy.parseFrames("-5"));
    }

    @Test public void performanceModesHaveReportNames() {
        assertEquals("lowLatency", AudioBufferPolicy.perfModeName(AudioBufferPolicy.PERF_LOW_LATENCY));
        assertEquals("none", AudioBufferPolicy.perfModeName(AudioBufferPolicy.PERF_NONE));
        assertEquals("powerSaving", AudioBufferPolicy.perfModeName(AudioBufferPolicy.PERF_POWER_SAVING));
        assertEquals("unknown", AudioBufferPolicy.perfModeName(-1));
    }

    // TCL C6K TV (MediaTek MT9689, Android 14) on Wi-Fi: audio stalls for up to 130 ms every 1.2 s and then
    // arrives in one burst. Its AAudio stream gets the legacy path with an 864-frame (18 ms) burst.
    @Test public void aBurstAfterAStallRefillsTheReserveInsteadOfBeingDropped() {
        int tvReserve = 9 * 864;
        // 130 ms arrive at once and the 162 ms reserve has 30 ms left: all of it fits, nothing is late.
        assertFalse(AudioBufferPolicy.dropLate(130, 1440, tvReserve, 48000));
        // The old bound on the network queue alone dropped 90 ms of it at every stall.
        assertTrue(AudioBufferPolicy.dropLate(130, 0, 0, 48000));
        // Only what goes beyond the reserve plus 40 ms is late.
        assertFalse(AudioBufferPolicy.dropLate(170, 1440, tvReserve, 48000));
        assertTrue(AudioBufferPolicy.dropLate(175, 1440, tvReserve, 48000));
    }

    @Test public void aFullOutputKeepsTheOldFortyMillisecondBound() {
        // A phone's full 10 ms track or 4 ms ring: the network queue alone decides, as before.
        for (int reserve : new int[] {0, 192, 480, 7776}) {
            assertFalse(AudioBufferPolicy.dropLate(39, reserve, reserve, 48000));
            assertTrue(AudioBufferPolicy.dropLate(40, reserve, reserve, 48000));
        }
        // No output level at all, or no rate: the old bound.
        assertFalse(AudioBufferPolicy.dropLate(39, 0, 0, 0));
        assertTrue(AudioBufferPolicy.dropLate(40, 0, 0, 0));
        // An output holding more than its (just shrunk) reserve leaves less room for the network queue.
        assertTrue(AudioBufferPolicy.dropLate(30, 960, 480, 48000));
        assertFalse(AudioBufferPolicy.dropLate(29, 960, 480, 48000));
    }

    @Test public void aaudioReserveUsesWholeBurstsWithinFortyMillisecondsAndTheRing() {
        // TV: 18 ms bursts. Eight (144 ms) would hold its 130 ms stalls but add their latency to every
        // stream; it keeps the two it starts with (36 ms) and a stall is concealed instead.
        AudioBufferPolicy tv = AudioBufferPolicy.forReserve(864, 16384, 1728, 0, 0, 48000);
        assertEquals(2 * 864, tv.limit());
        assertEquals(1728, tv.sample(0, 1000));
        for (int i = 1; i < 30; i++) assertEquals(1728, tv.sample(i, 1000 + i * 1000L));

        // The same jitter budget on 2 and 4 ms callbacks. A clean stream never pays for it.
        assertEquals(1920, AudioBufferPolicy.forReserve(192, 3072, 384, 0, 0, 48000).limit());
        AudioBufferPolicy phone = AudioBufferPolicy.forReserve(96, 16384, 192, 0, 0, 48000);
        assertEquals(1920, phone.limit());
        assertEquals(192, phone.sample(0, 1000));
        for (long t = 2000; t < 600000; t += 1000) assertEquals(192, phone.sample(0, t));
        assertEquals(288, phone.sample(1, 601000));

        // The ring bounds it, in whole bursts; a burst over 20 ms still gets its two.
        assertEquals(5 * 192, AudioBufferPolicy.forReserve(192, 1000, 384, 0, 0, 48000).limit());
        assertEquals(2 * 2400, AudioBufferPolicy.forReserve(2400, 38400, 4800, 0, 0, 48000).limit());
        assertEquals(1920, AudioBufferPolicy.maxReserveFrames(48000));
    }

    @Test public void aaudioReserveStartsWithAHostPeriodAndABurstAndShrinksBackToTwoBursts() {
        // Retroid: 4 ms bursts. Two (8 ms) underran within a second of the first audio, as the host's
        // 5 ms packets come in pairs every 10 ms; it starts at 10 ms plus a burst and grows after a
        // starvation, then gives the growth back a burst every 30 s clean down to two bursts.
        int retroid = AudioBufferPolicy.reserveStartFrames(192, 48000);
        assertEquals(480 + 192, retroid);
        AudioBufferPolicy policy = AudioBufferPolicy.forReserve(192, 4096, retroid, 0, 0, 48000);
        assertEquals(672, policy.frames());
        assertEquals(1920, policy.limit());
        assertEquals(864, policy.sample(1, 1000));
        assertEquals(672, policy.sample(1, 31000));
        assertEquals(480, policy.sample(1, 62000));
        assertEquals(2 * 192, policy.sample(1, 93000));
        assertEquals(2 * 192, policy.sample(1, 120000));
        // A 2 ms burst gets the same 10 ms plus its burst; a TV's two 18 ms bursts already cover it.
        assertEquals(576, AudioBufferPolicy.reserveStartFrames(96, 48000));
        assertEquals(2 * 864, AudioBufferPolicy.reserveStartFrames(864, 48000));
        assertEquals(2 * 864, AudioBufferPolicy.forReserve(864, 16384,
                AudioBufferPolicy.reserveStartFrames(864, 48000), 0, 0, 48000).frames());
    }

    @Test public void aaudioReserveOfSmallBurstsGrowsAboveItsStart() {
        // 1 ms bursts start at 10 ms plus one: 528 frames, above eight bursts (384). Capped at eight, the
        // reserve could never grow and every jitter gap starved it at its limit.
        int start = AudioBufferPolicy.reserveStartFrames(48, 48000);
        assertEquals(528, start);
        AudioBufferPolicy policy = AudioBufferPolicy.forReserve(48, 4096, start, 0, 0, 48000);
        assertEquals(528, policy.frames());
        assertEquals(1920, policy.limit());
        assertEquals(576, policy.sample(1, 1000));
        assertEquals(624, policy.sample(2, 2000));
        assertEquals(672, policy.sample(3, 3000));
        assertFalse(policy.needsFallback());
        // Still within 40 ms: a 10 ms burst starts at 20 ms and grows to 40 ms, not to 80.
        assertEquals(1920, AudioBufferPolicy.forReserve(480, 16384,
                AudioBufferPolicy.reserveStartFrames(480, 48000), 0, 0, 48000).limit());
    }

    @Test public void repeatedJitterUsesTheMeasuredDeficitAndGivesTheReserveBack() {
        int start = AudioBufferPolicy.reserveStartFrames(96, 48000);
        AudioBufferPolicy phone = AudioBufferPolicy.forReserve(96, 8192, start, 0, 0, 48000);
        assertEquals(576, phone.sample(0, 1000, 0));
        // One isolated 30 ms gap still grows the 12 ms start by only one 2 ms callback.
        assertEquals(672, phone.sample(1, 2000, 1440));
        assertEquals(672, phone.sample(1, 3000, 1440));
        // A second gap needs 31 ms in total. Round to 32 ms, without adding the whole gap twice.
        assertEquals(1536, phone.sample(2, 4000, 1488));
        assertEquals(1536, phone.sample(2, 5000, 1488));
        assertEquals(1440, phone.sample(2, 34000, 1488));
        assertEquals(1536, phone.sample(3, 35000, 1920));
        // Counter resets on reopen must forget previous starvation.
        assertEquals(1536, phone.sample(0, 36000, 0));
        assertEquals(1632, phone.sample(1, 37000, 1920));
    }

    @Test public void aShortRefillDoesNotInflateAnAlreadySufficientTarget() {
        AudioBufferPolicy phone = AudioBufferPolicy.forReserve(96, 8192, 576, 0, 0, 48000);
        assertEquals(1440, phone.sample(2, 1000, 1440));
        assertEquals(1440, phone.sample(3, 2000, 1440));
        assertEquals(1440, phone.sample(4, 3000, 1200));
        assertEquals(1536, phone.sample(5, 4000, 1536));
    }

    @Test public void jitterBetweenSamplesCanGrowOnceButNeverBeyondCapacity() {
        AudioBufferPolicy phone = AudioBufferPolicy.forReserve(96, 1650, 576, 0, 0, 48000);
        assertEquals(576, phone.sample(2, 900, 1440));
        assertEquals(1440, phone.sample(2, 1000, 1440));
        assertEquals(1632, phone.sample(3, 2000, 1920));
        // A hardware buffer never follows the network target.
        AudioBufferPolicy device = new AudioBufferPolicy(96, 3072, 192, 0, 0);
        assertEquals(288, device.sample(3, 1000));
        assertEquals(384, device.sample(4, 2000));
    }

    @Test public void repeatingStallsAreReportedOnce() {
        // TCL C6K: a 130 ms stall every 1.2 s, read once a second: the third within a minute trips it.
        AudioBufferPolicy.StallWatch tv = new AudioBufferPolicy.StallWatch(0);
        assertFalse(tv.repeating(1, 1000));
        assertFalse(tv.repeating(2, 2000));
        assertTrue(tv.repeating(3, 3000));
        // Retroid: a Wi-Fi stall every 30 s or so is not a repeating problem.
        AudioBufferPolicy.StallWatch phone = new AudioBufferPolicy.StallWatch(4);
        assertFalse(phone.repeating(4, 1000));
        assertFalse(phone.repeating(5, 1000));
        assertFalse(phone.repeating(6, 31000));
        assertFalse(phone.repeating(7, 62000));
        assertFalse(phone.repeating(7, 63000));
        // Several between two samples count each.
        assertTrue(phone.repeating(9, 64000));
    }

    @Test public void fastTrackHoldsAtLeastOneOutputBurstAndAPacket() {
        // TV: the fast mixer takes 864 frames a cycle. A 480-frame buffer starved every cycle and the
        // stream lost 10% of its packets to the 40 ms bound.
        assertEquals(1104, AudioBufferPolicy.trackFloorFrames(34, AudioBufferPolicy.PERF_LOW_LATENCY, true, 240, 2928, 864));
        // Phones mix 192 or 240 frames: the two-packet floor stays.
        assertEquals(480, AudioBufferPolicy.trackFloorFrames(33, AudioBufferPolicy.PERF_LOW_LATENCY, true, 240, 2886, 240));
        assertEquals(480, AudioBufferPolicy.trackFloorFrames(33, AudioBufferPolicy.PERF_LOW_LATENCY, true, 240, 2886, 0));
        // The normal mixer's floor is the framework minimum, whatever the burst.
        assertEquals(2928, AudioBufferPolicy.trackFloorFrames(34, AudioBufferPolicy.PERF_NONE, true, 240, 2928, 864));
    }

    @Test public void trackBufferGrowsSixStepsAboveItsFloorOr40Milliseconds() {
        int max = AudioBufferPolicy.maxReserveFrames(48000);
        // TV: six steps above its 1104-frame floor (53 ms) are more than 40 ms.
        assertEquals(1104 + 6 * 240, AudioBufferPolicy.forTrack(240, 9840, 1104, 1104, 0, 0, max).limit());
        // A phone's 1920-frame fast track stays at its eight packets.
        assertEquals(1920, AudioBufferPolicy.forTrack(240, 1920, 480, 480, 0, 0, max).limit());
        // A small floor with room to spare may reach 40 ms.
        assertEquals(1920, AudioBufferPolicy.forTrack(120, 9840, 240, 240, 0, 0, max).limit());
        assertEquals(240 + 6 * 120, AudioBufferPolicy.forTrack(120, 9840, 240, 240, 0, 0, 0).limit());
    }

    @Test public void cleanPlaybackAndInvalidCountersClearTheFallbackHistory() {
        AudioBufferPolicy policy = new AudioBufferPolicy(192, 384, 384, 0, 0);
        policy.sample(20, 1000);
        assertFalse("A burst of underruns is one observation", policy.needsFallback());
        policy.sample(21, 2000);
        policy.sample(21, 32000);
        policy.sample(22, 33000);
        assertFalse(policy.needsFallback());
        policy.sample(-1, 34000);
        policy.sample(0, 35000);
        policy.sample(1, 36000);
        assertFalse(policy.needsFallback());
    }

    @Test public void multichannelTrackPolicyForbidsLowLatencyAndAllocatesFrameAlignedMinimum() {
        assertTrue(AudioBufferPolicy.allowTrackLowLatency(2));
        assertFalse(AudioBufferPolicy.allowTrackLowLatency(4));
        assertFalse(AudioBufferPolicy.allowTrackLowLatency(6));
        assertFalse(AudioBufferPolicy.allowTrackLowLatency(8));
        assertFalse(AudioBufferPolicy.allowTrackLowLatency(12));

        // 5.1 (6 ch, 12 bytes/frame): allocates at max(requested, minBufferBytes) aligned to frame size.
        int frameBytes = 6 * 2;
        assertEquals(3844 * frameBytes, AudioBufferPolicy.multichannelTrackBufferBytes(
                2 * 240 * frameBytes, 3844 * frameBytes, frameBytes));
        assertEquals(3845 * frameBytes, AudioBufferPolicy.multichannelTrackBufferBytes(
                2 * 240 * frameBytes, 3844 * frameBytes + 1, frameBytes));
        // Negative getMinBufferSize error falls back to requested bytes.
        assertEquals(2 * 240 * frameBytes, AudioBufferPolicy.multichannelTrackBufferBytes(
                2 * 240 * frameBytes, -2, frameBytes));
        // Larger packet-aligned fallback is preserved without shrinking.
        assertEquals(4080 * frameBytes, AudioBufferPolicy.multichannelTrackBufferBytes(
                4080 * frameBytes, 3844 * frameBytes, frameBytes));
    }

    @Test public void placedTrackStartsWithFortyMillisecondsWithinItsCapacity() {
        // Fold 7, 7.1: a framework minimum of 120 ms, all of which was heard as delay.
        assertEquals(1920, AudioBufferPolicy.placedTrackFrames(5760, 48000, 192));
        assertEquals("two bursts of a mixer with a long period", 2400, AudioBufferPolicy.placedTrackFrames(5760, 48000, 1200));
        assertEquals("never above what the track holds", 1000, AudioBufferPolicy.placedTrackFrames(1000, 48000, 192));
        assertEquals("an unknown burst is no reason for a shorter one", 1920, AudioBufferPolicy.placedTrackFrames(5760, 48000, 0));
    }

    @Test public void audioTrackDropLateNeverLatchesWhenQueuedExceedsReserveAndPendingIsSmall() {
        // Stalled/lagging getPlaybackHeadPosition() reporting 500 ms queued on an 80 ms 5.1 track must
        // not drop packets while pendingMs is below LATE_BOUND_MS.
        assertFalse(AudioBufferPolicy.dropLateForTrack(0, 24000, 3844, 48000));
        assertFalse(AudioBufferPolicy.dropLateForTrack(39, 24000, 3844, 48000));
        assertTrue(AudioBufferPolicy.dropLateForTrack(40, 24000, 3844, 48000));

        // Drained track after a network stall keeps its refill headroom.
        assertFalse(AudioBufferPolicy.dropLateForTrack(130, 1440, 9 * 864, 48000));
        assertTrue(AudioBufferPolicy.dropLateForTrack(175, 1440, 9 * 864, 48000));

        // Zero reserve still applies the 40 ms pending bound cleanly.
        assertFalse(AudioBufferPolicy.dropLateForTrack(0, 4800, 0, 48000));
        assertFalse(AudioBufferPolicy.dropLateForTrack(39, 4800, 0, 48000));
        assertTrue(AudioBufferPolicy.dropLateForTrack(40, 4800, 0, 48000));
    }

    private static AudioBufferPolicy reserve(int floorMs) {
        int burst = 192; // 4 ms at 48 kHz
        int start = AudioBufferPolicy.reserveStartFrames(burst, 48000);
        return AudioBufferPolicy.forReserve(burst, 16384, start, 0, 0, 48000, floorMs);
    }

    private static final int LONG_60_MS = 2880; // 60 ms at 48 kHz

    private static int pause(AudioBufferPolicy policy, long at, int frames) {
        return policy.sample(0, at, 0, frames, 0, 0, -1, 0);
    }

    private static int fill(AudioBufferPolicy policy, long at, int minimum) {
        return policy.sample(0, at, 0, 0, 0, 0, minimum, policy.frames());
    }

    /** One second of a ring that takes 4 ms at a time, with one pause in it. Returns the ms it lacked. */
    private static int second(AudioBufferPolicy policy, long at, int pauseMs) {
        int frames = policy.frames(), needed = 672 - 192 + pauseMs * 48;
        boolean dry = needed > frames;
        policy.sample(0, at, 0, dry && needed > 1920 ? needed : 0, 0, 0, dry ? 0 : frames - needed, frames);
        return dry ? (needed - frames) / 48 : 0;
    }

    /** Pauses of 60 ms, irregular and at most 15 s apart (nightjar#513). */
    private static int pauseAt(int s) {
        int in = s % 41;
        return in == 7 || in == 19 || in == 34 ? 60 : 0;
    }

    @Test public void aStreamThatKnowsItsLongPausesConcealsNone() {
        AudioBufferPolicy cold = reserve(0), known = reserve(0);
        known.startAt(75, 48000, 0);
        assertEquals(3648, known.frames());
        assertEquals(known.longMaximum, known.limit());
        int coldLacked = 0, knownLacked = 0;
        for (int s = 1; s <= 120; s++) {
            coldLacked += second(cold, s * 1000L, pauseAt(s));
            knownLacked += second(known, s * 1000L, pauseAt(s));
            if (s > 20) {
                assertEquals("what it needs, not what it holds", 672 - 192 + 60 * 48,
                        known.neededFrames(s * 1000L));
            }
        }
        assertEquals(0, knownLacked);
        assertTrue("cold: " + coldLacked, coldLacked > 100);
        assertEquals(3648, known.frames());
    }

    @Test public void aKnownLevelNobodyNeedsGoesBackToTheUsualStart() {
        AudioBufferPolicy policy = reserve(0);
        int start = policy.frames();
        policy.startAt(80, 48000, 0);
        for (int s = 1; s <= 40; s++) {
            second(policy, s * 1000L, 0);
            assertFalse(policy.sawLongPause());
        }
        assertEquals("held for forty seconds", 3840, policy.frames());
        int before = policy.frames();
        for (int s = 41; s <= 90; s++) {
            second(policy, s * 1000L, 0);
            assertTrue("a burst at a time", before - policy.frames() <= 192);
            before = policy.frames();
        }
        assertEquals("not only to the usual limit", start, policy.frames());
        assertEquals(1920, policy.limit());
        // Like any other stream: one pause is concealed, and costs no delay.
        second(policy, 91_000, 70);
        assertTrue(policy.sawLongPause());
        assertEquals(start, policy.frames());
    }

    @Test public void aKnownLevelGivenBackStopsAtWhatTheNetworkNeeds() {
        AudioBufferPolicy policy = reserve(0);
        policy.startAt(80, 48000, 0);
        int lacked = 0;
        for (int s = 1; s <= 100; s++) lacked += second(policy, s * 1000L, 20);
        assertEquals(0, lacked);
        assertEquals(672 - 192 + 20 * 48, policy.frames());
    }

    /** One quiet second of a ring that holds 14 ms, whatever its level says: a raise refills nothing. */
    private static void quietSecond(AudioBufferPolicy policy, long at) {
        policy.sample(0, at, 0, 0, 0, 0, 240, 672);
        assertFalse("at " + at, policy.sawLongPause());
    }

    @Test public void aLevelThePausesOfTheFirstSecondsRaisedIsNotWhatTheQuietNetworkNeeds() {
        AudioBufferPolicy policy = reserve(0);
        for (int s = 1; s <= 200; s++) {
            if (s == 3 || s == 9 || s == 15) {
                pause(policy, s * 1000L, LONG_60_MS);
                assertTrue(policy.sawLongPause());
                assertEquals("the third one counts", s == 15 ? LONG_60_MS : 1920, policy.neededFrames(s * 1000L));
            } else {
                quietSecond(policy, s * 1000L);
            }
            if (s > 35) assertEquals("at " + s, 672 - 240, policy.neededFrames(s * 1000L));
        }
    }

    @Test public void aLevelToldWhileTheSoundPlaysIsNotWhatTheQuietNetworkNeeds() {
        AudioBufferPolicy policy = reserve(0);
        quietSecond(policy, 1000);
        quietSecond(policy, 2000);
        policy.startAt(75, 48000, 2000);
        assertEquals(3648, policy.frames());
        for (int s = 3; s <= 200; s++) {
            quietSecond(policy, s * 1000L);
            assertEquals("at " + s, 672 - 240, policy.neededFrames(s * 1000L));
        }
    }

    @Test public void pausesInEverySecondStillNeedTheLevelThatCoversThem() {
        // The ring is full between them, but no second goes by without a low fill.
        AudioBufferPolicy policy = reserve(0);
        policy.startAt(75, 48000, 0);
        for (int s = 1; s <= 200; s++) {
            assertEquals(0, second(policy, s * 1000L, 60));
            assertTrue(policy.sawLongPause());
            assertEquals(672 - 192 + 60 * 48, policy.neededFrames(s * 1000L));
        }
    }

    @Test public void pausesTooRareToBufferForAreNotWhatTheNetworkNeeds() {
        AudioBufferPolicy policy = reserve(0);
        for (int s = 1; s <= 200; s++) {
            second(policy, s * 1000L, s % 15 == 7 ? 60 : 0);
            assertEquals(s % 15 == 7, policy.sawLongPause());
            assertTrue("at " + s, policy.neededFrames(s * 1000L) <= 1920);
            assertTrue("at " + s, policy.frames() <= 672);
        }
    }

    @Test public void aLevelToldTwiceGoesBackToWhereTheStreamWouldHaveStarted() {
        AudioBufferPolicy policy = reserve(0);
        int start = policy.frames();
        policy.startAt(60, 48000, 0);
        policy.startAt(75, 48000, 2000);
        assertEquals(3648, policy.frames());
        for (int s = 3; s <= 90; s++) second(policy, s * 1000L, 0);
        assertEquals(start, policy.frames());
    }

    @Test public void onlyALevelAboveTheUsualLimitIsTaken() {
        AudioBufferPolicy policy = reserve(0);
        policy.startAt(40, 48000, 0);
        policy.startAt(0, 48000, 0);
        assertEquals(672, policy.frames());
        policy.startAt(5000, 48000, 0);
        assertTrue(policy.frames() <= policy.longMaximum);
        AudioBufferPolicy track = AudioBufferPolicy.forTrack(240, 9840, 1104, 1104, 0, 0, 1920);
        track.startAt(75, 48000, 0);
        assertEquals(1104, track.frames());
    }

    @Test public void recurringLongPausesGrowPastFortyMillisecondsToEightyAndShrinkStepByStep() {
        AudioBufferPolicy policy = reserve(0);
        int initial = policy.frames();
        assertEquals(672, initial);
        assertEquals(1920, policy.limit());
        assertEquals(initial, pause(policy, 1000, LONG_60_MS));
        assertEquals(initial, pause(policy, 2000, LONG_60_MS));
        assertEquals("two long pauses cost today's reserve", initial, policy.frames());
        assertEquals(2880, pause(policy, 3000, LONG_60_MS));
        assertTrue(policy.frames() > 1920);
        assertTrue(policy.frames() <= AudioBufferPolicy.soundBufferFrames(48000, 80, 192));
        assertTrue(policy.limit() <= AudioBufferPolicy.soundBufferFrames(48000, 80, 192));
        // Still inside the 20 s window the raised reserve stays.
        assertEquals(2880, policy.sample(0, 22000));
        // Stopping: long mode ends after 20 s, then one burst every 2 s down to the usual limit.
        assertEquals(2688, policy.sample(0, 24000));
        assertEquals(2688, policy.sample(0, 25000));
        assertEquals(2496, policy.sample(0, 26000));
        for (long t = 28000; t <= 60000; t += 2000) policy.sample(0, t);
        assertEquals("back at the usual limit within 60 s", 1920, policy.frames());
        assertEquals(1920, policy.limit());
        // From the usual limit, today's 30 s pace goes back toward the minimum.
        assertEquals(1728, policy.sample(0, 92000));
        for (long t = 122000; t < 800000; t += 30000) policy.sample(0, t);
        assertEquals(384, policy.frames());
    }

    @Test public void longPausesEightSecondsApartKeepLongModeOn() {
        AudioBufferPolicy policy = reserve(0);
        pause(policy, 1000, LONG_60_MS);
        pause(policy, 9000, LONG_60_MS);
        assertEquals(2880, pause(policy, 17000, LONG_60_MS));
        // Another long pause 8 s later stays inside 20 s and keeps the raised reserve.
        assertEquals(2880, pause(policy, 25000, LONG_60_MS));
        assertTrue(policy.limit() > 1920);
        // More than 20 s without one ends long mode; one more pause within 10 min brings it back.
        policy.sample(0, 45001);
        assertEquals(1920, policy.limit());
        assertEquals(2880, pause(policy, 53001, LONG_60_MS));
        assertTrue(policy.limit() > 1920);
    }

    @Test public void coveredLongPausesKeepLongModeWhileLowestFillShowsTheExtraUsed() {
        AudioBufferPolicy policy = reserve(0);
        pause(policy, 1000, LONG_60_MS);
        pause(policy, 2000, LONG_60_MS);
        assertEquals(2880, pause(policy, 3000, LONG_60_MS));
        // Pauses every second for 5 min are covered by the raised reserve: no new gap is counted,
        // but each window's lowest fill (480 frames = 10 ms) is below frames - usual (960).
        for (long t = 4000; t <= 304000; t += 1000) {
            assertEquals(2880, fill(policy, t, 480));
            assertTrue("long mode stays on at " + t, policy.limit() > 1920);
        }
        assertEquals(2880, policy.frames());
        // Fill rises when they stop: the reserve is back at the usual limit within about 60 s.
        for (long t = 305000; t <= 360000; t += 1000) {
            fill(policy, t, 2000);
        }
        assertEquals(1920, policy.frames());
        assertEquals(1920, policy.limit());
        // Three minutes later, one more long pause raises it at once.
        assertEquals(2880, pause(policy, 540000, LONG_60_MS));
        assertTrue(policy.limit() > 1920);
        // Long mode ends again, and the reserve goes back at today's pace.
        for (long t = 541000; t <= 600000; t += 1000) {
            fill(policy, t, 2000);
        }
        assertEquals(1920, policy.limit());
        // 15 minutes after the pauses stopped, a single long pause no longer raises it (needs three).
        for (long t = 601000; t <= 1200000; t += 1000) {
            fill(policy, t, 2000);
        }
        int before = policy.frames();
        pause(policy, 1204000, LONG_60_MS);
        assertTrue(policy.frames() <= before);
        assertEquals(1920, policy.limit());
    }

    @Test public void giveBackStopsAtWhatTheLastTwentySecondsOfFillNeed() {
        AudioBufferPolicy policy = reserve(0);
        pause(policy, 1000, LONG_60_MS);
        pause(policy, 2000, LONG_60_MS);
        assertEquals(2880, pause(policy, 3000, LONG_60_MS));
        // Long mode ends; this window's fill (480) shows 2400 frames were needed.
        assertEquals(2688, fill(policy, 24000, 480));
        assertEquals(2496, policy.sample(0, 26000));
        assertEquals("never below what the lowest fill shows", 2400,
                policy.sample(0, 28000));
        assertEquals(2400, policy.sample(0, 30000));
    }

    @Test public void ordinaryQuietGiveBackIgnoresTheLowestFill() {
        AudioBufferPolicy withFill = reserve(0);
        AudioBufferPolicy withoutLongPauses = reserve(0);
        for (int i = 1; i <= 3; i++) {
            long at = i * 1000L;
            assertEquals(withFill.sample(1 + (i - 1), at, 0),
                    withoutLongPauses.sample(1 + (i - 1), at, 0));
        }
        int raised = withFill.frames();
        assertTrue(raised > 1000 && raised <= 1920);
        for (long t = 4000; t <= 190000; t += 1000) {
            int lowestFill = Math.max(0, withFill.frames() - 432);
            int with = fill(withFill, t, lowestFill);
            int plain = withoutLongPauses.sample(0, t);
            assertEquals("same give-back at " + t, plain, with);
        }
        assertEquals(384, withFill.frames());
        assertEquals(withoutLongPauses.frames(), withFill.frames());
    }

    @Test public void aSingleLongStallAndPausesMinutesApartCostWhatTheyDidToday() {
        AudioBufferPolicy policy = reserve(0);
        int initial = policy.frames();
        assertEquals(initial, pause(policy, 1000, 9600)); // one 200 ms stall
        assertEquals(initial, pause(policy, 2000, 9600));
        assertEquals(initial, pause(policy, 3000, 9600));
        assertEquals(initial, pause(policy, 4000, 9600));
        assertEquals(1920, policy.limit());

        policy = reserve(0);
        for (int i = 1; i <= 4; i++) {
            long at = i * 180_000L;
            int before = policy.frames();
            pause(policy, at, LONG_60_MS);
            assertTrue("pauses minutes apart do not grow the reserve", policy.frames() <= before);
            assertEquals(1920, policy.limit());
        }
        assertTrue(policy.frames() <= initial);
    }

    @Test public void fixedSoundBufferFloorsFromTheFirstPacketAndGrowsOnlyAboveTheFloor() {
        for (int ms : new int[] {20, 40, 60, 80, 120}) {
            AudioBufferPolicy policy = reserve(ms);
            int floor = AudioBufferPolicy.soundBufferFrames(48000, ms, 192);
            assertEquals("floor applies from the first packet: " + ms, Math.min(16384, floor), policy.frames());
            assertTrue(policy.limit() >= policy.frames());
            // A first pause shorter than the chosen value is covered by the initial reserve.
            int shorter = 48000 / 1000 * Math.max(0, ms - 5);
            assertTrue(ms == 20 || policy.frames() > shorter);
            // Clean time never shrinks below the fixed floor.
            for (long t = 30000; t < 600000; t += 30000) policy.sample(0, t);
            assertEquals(Math.min(16384, floor), policy.frames());
        }
        // A floor still grows when Automatic would, up to the long-pause limit.
        AudioBufferPolicy fixed60 = reserve(60);
        int floor60 = AudioBufferPolicy.soundBufferFrames(48000, 60, 192);
        assertEquals(floor60, fixed60.frames());
        for (int i = 1; i <= 3; i++) pause(fixed60, 1000L * i, LONG_60_MS + 480);
        assertTrue(fixed60.frames() > floor60);
        assertTrue(fixed60.frames() <= AudioBufferPolicy.soundBufferFrames(48000, 80, 192));
        // Pauses the floor covers by itself are no reason to keep what it grew by.
        for (int s = 4; s <= 60; s++) fill(fixed60, 1000L * s, fixed60.frames() - 2400);
        assertEquals(floor60, fixed60.frames());
        // A floor of 120 ms is already above the 80 ms long-pause cap: never cut below it.
        AudioBufferPolicy fixed120 = reserve(120);
        int floor120 = AudioBufferPolicy.soundBufferFrames(48000, 120, 192);
        for (int i = 1; i <= 4; i++) pause(fixed120, 1000L * i, 5760);
        assertTrue(fixed120.frames() >= floor120);
        assertTrue(fixed120.limit() >= floor120);
        // The late-packet bound is measured beyond the reserve, so the floor is not dropped.
        assertFalse(AudioBufferPolicy.dropLate(39, floor120, floor120, 48000));
        assertFalse(AudioBufferPolicy.dropLate(0, floor120, floor120, 48000));
    }

    @Test public void forReserveMaximumHoldsTheLargestBufferAndOneDevicePeriod() {
        int burst = 192;
        int floor = AudioBufferPolicy.soundBufferFrames(48000, 120, burst);
        AudioBufferPolicy policy = reserve(120);
        assertTrue(policy.frames() >= floor);
        assertTrue(policy.limit() >= floor);
        // A small-burst ring still reports the whole floor plus its period after clamps.
        assertEquals(floor, AudioBufferPolicy.forReserve(burst, 16384, 672, 0, 0, 48000, 120).frames());
        assertEquals(1920, AudioBufferPolicy.maxReserveFrames(48000));
    }

    @Test public void amlogicDetectionCoversHardwareBoardAndSocManufacturer() {
        assertTrue(AudioBufferPolicy.isAmlogicHardware("amlogic", null, null));
        assertTrue(AudioBufferPolicy.isAmlogicHardware("Amlogic", null, null));
        assertTrue(AudioBufferPolicy.isAmlogicHardware("meson", null, null));
        assertTrue(AudioBufferPolicy.isAmlogicHardware("meson-g12a", null, null));
        assertTrue(AudioBufferPolicy.isAmlogicHardware("sabrina", "meson-g12a", null));
        assertTrue(AudioBufferPolicy.isAmlogicHardware("sabrina", "MesonSC2", null));
        assertTrue(AudioBufferPolicy.isAmlogicHardware("sabrina", "amlogic", null));
        assertTrue(AudioBufferPolicy.isAmlogicHardware("sabrina", "yell", "Amlogic"));
        assertTrue(AudioBufferPolicy.isAmlogicHardware("sabrina", "yell", "Amlogic Inc."));

        assertFalse(AudioBufferPolicy.isAmlogicHardware(null, null, null));
        assertFalse(AudioBufferPolicy.isAmlogicHardware("qcom", "kalama", "Qualcomm"));
        assertFalse(AudioBufferPolicy.isAmlogicHardware("mt6893", "mediatek", "MediaTek"));
        assertFalse(AudioBufferPolicy.isAmlogicHardware("exynos2400", "s5e9945", "Samsung"));

        assertFalse(AudioBufferPolicy.useAAudio(34, 2, false, 48000, 48000, "meson-g12a", "sabrina", null));
        assertFalse(AudioBufferPolicy.useAAudio(34, 2, false, 48000, 48000, "sabrina", "mesong12b", null));
        assertFalse(AudioBufferPolicy.useAAudio(34, 2, false, 48000, 48000, "sabrina", "yell", "Amlogic"));
        assertTrue(AudioBufferPolicy.useAAudio(34, 2, false, 48000, 48000, "qcom", "kalama", "Qualcomm"));
    }
}
