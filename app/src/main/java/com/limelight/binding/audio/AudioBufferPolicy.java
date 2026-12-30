package com.limelight.binding.audio;

/**
 * Adaptive audio buffer sizing, underrun/drift control, late-packet dropping, and AAudio
 * eligibility rules for Android audio playback.
 */
final class AudioBufferPolicy {
    // Mirrors AudioTrack.PERFORMANCE_MODE_*; the constants only exist from Android 8.0.
    static final int PERF_NONE = 0, PERF_LOW_LATENCY = 1, PERF_POWER_SAVING = 2;
    // Growth room kept above the floor, in steps.
    private static final int HEADROOM_STEPS = 6;
    // Audio may wait this long beyond the output's reserve before a decoded packet is dropped.
    static final int LATE_BOUND_MS = 40;
    // The most the usual reserve grows for network jitter. A longer stall, such as the TCL C6K's Wi-Fi going quiet
    // for up to 130 ms every 1.2 s, is concealed (aaudio_output.c) rather than buffered for, unless long pauses keep
    // coming back.
    static final int MAX_RESERVE_MS = 40;
    // Mirrors nightjar_policy::audio_reserve::{LONG_COVER_US, LONG_WINDOW_US, LONG_GAPS}:
    // three pauses above the usual limit within 20 s let the reserve grow up to 80 ms; it
    // stays on while another long pause comes within 20 s, and shrinks a burst at a time once
    // they stop.
    static final int LONG_RESERVE_MS = 80;
    static final long LONG_WINDOW_MS = 20_000;
    static final int LONG_GAPS = 3;
    // One long pause this soon after long mode ended switches it on again; after ten quiet
    // minutes three are needed again.
    static final long REACTIVATE_WINDOW_MS = 600_000;
    // Mirrors nightjar_policy::audio_reserve::KNOWN_US: how long a stream holds the level the last ones
    // settled on. One long pause until then shows that it still takes it.
    static final long KNOWN_MS = 2 * LONG_WINDOW_MS;
    // Above the usual limit, give the extra reserve back one burst every 2 s instead of 30 s.
    static final long GIVEBACK_MS = 2_000;
    static final int FILL_HISTORY = 20;
    // The largest fixed Sound buffer (SoundBuffer::Fixed120 in audio_reserve.rs).
    static final int MAX_SOUND_BUFFER_MS = 120;
    private static final long CLEAN_MS = 30_000;
    // How often a host sends audio: Windows hands its loopback capture over every 10 ms, and the
    // packets of that period go out at once (Sunshine and Rubylight alike).
    static final int HOST_PERIOD_MS = 10;

    private final int burst;
    private final int minimum;
    final int maximum;
    private final boolean longPauses;
    final int longMaximum;
    private final int usualLimit;
    private int frames;
    private int lastUnderruns;
    private long lastSampleMs;
    private long cleanSinceMs;
    private long lastStarvationMs = -CLEAN_MS;
    private int limitUnderruns;
    // Reserve only: the long pauses seen across samples.
    private final long[] recentLong = new long[LONG_GAPS];
    private int recentLongCount;
    private boolean longActive;
    private long lastLongAtMs;
    private long reactivateUntilMs;
    private boolean sawLongPause;
    // Where the stream would have started, while nothing in it needed the level it started at instead; 0 otherwise.
    private int unprovenStart;
    // What the lowest fill left of the reserve, which is what giving it back stops at.
    private final Lately fills = new Lately();
    // What the pauses really took, for the next streams (neededFrames).
    private final Lately needs = new Lately();

    AudioBufferPolicy(int burst, int capacity, int initial, int underruns, long nowMs) {
        this(burst, Math.min(capacity, Math.max(burst * 2, initial)), initial, underruns, nowMs,
                Math.min(capacity / burst, 8) * burst);
    }

    private AudioBufferPolicy(int burst, int minimum, int initial, int underruns, long nowMs, int limit) {
        this(burst, minimum, initial, underruns, nowMs, limit, false, 0, 0);
    }

    private AudioBufferPolicy(int burst, int minimum, int initial, int underruns, long nowMs, int limit,
                              boolean longPauses, int longMaximum, int usualLimit) {
        this.burst = burst;
        this.minimum = minimum;
        this.maximum = Math.max(minimum, limit);
        this.longPauses = longPauses;
        this.longMaximum = Math.max(this.maximum, longMaximum);
        this.usualLimit = Math.max(0, usualLimit);
        frames = Math.max(minimum, Math.min(this.maximum, initial));
        lastUnderruns = underruns;
        lastSampleMs = cleanSinceMs = nowMs;
    }

    /**
     * AudioTrack policy: never below floor, grows by step up to HEADROOM_STEPS above it, or up to
     * maxReserveFrames where the granted capacity holds that much.
     */
    static AudioBufferPolicy forTrack(int step, int capacity, int floor, int initial, int underruns, long nowMs,
                                      int maxReserveFrames) {
        int minimum = Math.min(capacity, floor);
        return new AudioBufferPolicy(step, minimum, initial, underruns, nowMs,
                Math.min(capacity, Math.max(minimum + HEADROOM_STEPS * step, maxReserveFrames)));
    }

    /**
     * The network reserve is separate from the hardware buffer. Its growth budget is time based:
     * eight 2 ms callbacks allowed only 4 ms of growth beyond the 12 ms start. Count only gaps the
     * ring can cover within MAX_RESERVE_MS; three longer pauses within 20 s let it grow to
     * LONG_RESERVE_MS, and a fixed Sound buffer is a floor from the first packet.
     */
    static AudioBufferPolicy forReserve(int burst, int capacity, int initial, int underruns, long nowMs,
                                        int sampleRate) {
        return forReserve(burst, capacity, initial, underruns, nowMs, sampleRate, 0);
    }

    static AudioBufferPolicy forReserve(int burst, int capacity, int initial, int underruns, long nowMs,
                                        int sampleRate, int floorMs) {
        int start = Math.max(2 * burst, initial);
        int limit = Math.max(start, maxReserveFrames(sampleRate) / burst * burst);
        int baseMaximum = Math.min(capacity / burst * burst, limit);
        int floorFrames = Math.min(capacity, soundBufferFrames(sampleRate, floorMs, burst));
        int minimum = Math.min(capacity, Math.max(2 * burst, floorFrames));
        int maximum = Math.max(baseMaximum, floorFrames);
        int longMaximum = Math.min(capacity,
                Math.max(0, sampleRate) / 1000 * LONG_RESERVE_MS + Math.max(0, burst));
        return new AudioBufferPolicy(burst, minimum, start, underruns, nowMs,
                maximum, true, longMaximum, maxReserveFrames(sampleRate));
    }

    /**
     * The last streams settled on levelMs for this PC, output and network (HostSoundMemory): hold it
     * from now on for KNOWN_MS. Nothing below the usual limit is taken: a stream learns that in seconds.
     */
    void startAt(int levelMs, int sampleRate, long nowMs) {
        int known = Math.min(longMaximum, (Math.max(0, sampleRate) / 1000 * levelMs + burst - 1) / burst * burst);
        if (!longPauses || known <= maximum) return;
        // Told again, as when the output is known only later: the stream still started where it did.
        if (unprovenStart == 0) unprovenStart = frames;
        frames = Math.max(frames, known);
        longActive = true;
        lastLongAtMs = nowMs + KNOWN_MS - LONG_WINDOW_MS;
        cleanSinceMs = nowMs;
    }

    /**
     * The most the last 20 s needed, whatever the stream started with. Like nightjar_policy::audio_reserve,
     * no more than the reserve may hold now: pauses that come too rarely to buffer for are concealed.
     */
    int neededFrames(long nowMs) {
        return Math.min(needs.most(nowMs), allowedMaximum());
    }

    /** Whether the last sample had a pause above the usual limit, covered or not. */
    boolean sawLongPause() {
        return sawLongPause;
    }

    /**
     * Sound held for the fixed Sound buffer value in ms, plus one device period so the queue
     * always holds the chosen value even across a callback. Zero for Automatic.
     */
    static int soundBufferFrames(int sampleRate, int floorMs, int devicePeriodFrames) {
        if (floorMs <= 0) return 0;
        return Math.max(0, sampleRate) / 1000 * floorMs + Math.max(0, devicePeriodFrames);
    }

    /**
     * The AAudio reserve a stream starts with before clean playback can shrink it: one host delivery period
     * (HOST_PERIOD_MS) plus one burst, at least two bursts. Hosts send the packets of each capture
     * period together, so a 5 ms packet can come 5 ms after its pair, and the callback takes a whole
     * burst at once; two 4 ms bursts held 1 to 3 ms of jitter and underran within a second of the
     * first audio.
     */
    static int reserveStartFrames(int burst, int sampleRate) {
        return Math.max(2 * burst, Math.max(0, sampleRate) / 1000 * HOST_PERIOD_MS + burst);
    }

    static int maxReserveFrames(int sampleRate) {
        return Math.max(0, sampleRate) / 1000 * MAX_RESERVE_MS;
    }

    /**
     * Whether a decoded packet arrived too late to play. The bound is on all audio waiting to be heard:
     * the network queue plus what the output holds, LATE_BOUND_MS above the output's reserve. A reserve
     * that a network stall drained refills from the burst after it; only the excess above it is dropped.
     * With the output full this is the old 40 ms bound on the network queue alone.
     */
    static boolean dropLate(int pendingMs, int queuedFrames, int reserveFrames, int sampleRate) {
        if (sampleRate <= 0) return pendingMs >= LATE_BOUND_MS;
        long queuedMs = Math.max(0, queuedFrames) * 1000L / sampleRate;
        long reserveMs = Math.max(0, reserveFrames) * 1000L / sampleRate;
        return pendingMs + queuedMs >= reserveMs + LATE_BOUND_MS;
    }

    /**
     * Late-packet decision for PCM {@link android.media.AudioTrack}. Unlike AAudio's exact ring
     * counter, {@code AudioTrack.getPlaybackHeadPosition()} can stay at 0 or lag while an HDMI AVR
     * re-locks on reconnect, making {@code queuedFrames} exceed {@code reserveFrames}. Clamping
     * {@code queuedFrames} to {@code reserveFrames} preserves stall-refill headroom when drained
     * while preventing {@code queuedFrames} alone from permanently latching drops when
     * {@code pendingMs < LATE_BOUND_MS}.
     */
    static boolean dropLateForTrack(int pendingMs, int queuedFrames, int reserveFrames, int sampleRate) {
        int clampedQueued = Math.min(Math.max(0, queuedFrames), Math.max(0, reserveFrames));
        return dropLate(pendingMs, clampedQueued, reserveFrames, sampleRate);
    }

    /**
     * Whether a PCM {@link android.media.AudioTrack} may request {@code PERFORMANCE_MODE_LOW_LATENCY}.
     * Android's fast mixer is stereo-only; requesting low latency on multichannel tracks (e.g. Shield TV
     * Android 11 HDMI 5.1 {@code DirectOutputThread}) breaks direct surround playback.
     */
    static boolean allowTrackLowLatency(int channels) {
        return channels <= 2;
    }

    /**
     * Buffer size in bytes for a multichannel ({@code channels > 2}) PCM {@link android.media.AudioTrack}:
     * at least {@code minBufferBytes} aligned up to a whole audio frame, without inflating capacity
     * above the active buffer size (which deadlocks API < 31 {@code DirectOutputThread} startThreshold
     * if later shrunk via {@code setBufferSizeInFrames}).
     */
    static int multichannelTrackBufferBytes(int requestedBytes, int minBufferBytes, int frameBytes) {
        int bytes = Math.max(Math.max(0, requestedBytes), Math.max(0, minBufferBytes));
        if (frameBytes <= 1) return bytes;
        return ((bytes + frameBytes - 1) / frameBytes) * frameBytes;
    }

    /** What a track for Android's own spatial sound starts with: two of the normal mixer's 20 ms periods. */
    static final int PLACED_TRACK_MS = 40;

    /**
     * The buffer of a surround track Android places around the listener. Its framework minimum is far
     * above what the mixer takes at once (120 ms on a Fold 7, and every one of them is heard), and an
     * Android that has a Spatializer starts a track at a threshold of our choice. It grows on underruns.
     */
    static int placedTrackFrames(int capacityFrames, int sampleRate, int outputFramesPerBuffer) {
        return Math.min(capacityFrames,
                Math.max(Math.max(0, sampleRate) / 1000 * PLACED_TRACK_MS, 2 * Math.max(0, outputFramesPerBuffer)));
    }

    /**
     * Smallest buffer, in frames, the path an AudioTrack really got can run without underrunning.
     * A fast (low latency) track keeps the two-packet floor it always had, but holds at least one
     * output burst and a packet: a TV mixes 864 frames at a time, which a 480-frame buffer never has.
     * A track on the normal mixer needs the framework's own minimum, which the platform sizes to the
     * mixer period.
     */
    static int trackFloorFrames(int sdk, int perfMode, boolean lowLatencyRequested, int packetFrames,
                                int minBufferFrames, int outputFramesPerBuffer) {
        int floor = packetFrames * 2;
        return trackIsFast(sdk, perfMode, lowLatencyRequested) ?
                Math.max(floor, Math.max(0, outputFramesPerBuffer) + packetFrames) : Math.max(floor, minBufferFrames);
    }

    // Before Android 8.0 the granted mode cannot be read; a low latency request is taken as granted.
    static boolean trackIsFast(int sdk, int perfMode, boolean lowLatencyRequested) {
        return sdk >= 26 ? perfMode == PERF_LOW_LATENCY : lowLatencyRequested;
    }

    /** Growth step: a packet on a fast track, at least the output burst on the normal mixer. */
    static int trackStepFrames(boolean fast, int packetFrames, int outputFramesPerBuffer) {
        return fast ? packetFrames : Math.max(packetFrames, outputFramesPerBuffer);
    }

    /**
     * Capacity to request before the granted path is known: 8 packets as before, or enough for the
     * normal-mixer floor plus its growth steps, in whole packets.
     */
    static int trackCapacityFrames(int packetFrames, int minBufferFrames, int outputFramesPerBuffer) {
        int floor = Math.max(packetFrames * 2, minBufferFrames);
        int step = trackStepFrames(false, packetFrames, outputFramesPerBuffer);
        int wanted = Math.max(packetFrames * 8, floor + HEADROOM_STEPS * step);
        return (wanted + packetFrames - 1) / packetFrames * packetFrames;
    }

    /** AudioManager's frames-per-buffer property, 0 when missing or not a positive number. */
    static int parseFrames(String value) {
        if (value == null) return 0;
        try {
            return Math.max(0, Integer.parseInt(value.trim()));
        } catch (NumberFormatException e) {
            return 0;
        }
    }

    static String perfModeName(int perfMode) {
        switch (perfMode) {
            case PERF_LOW_LATENCY: return "lowLatency";
            case PERF_NONE: return "none";
            case PERF_POWER_SAVING: return "powerSaving";
            default: return "unknown";
        }
    }

    int sample(int underruns, long nowMs) {
        return sample(underruns, nowMs, 0);
    }

    /**
     * One isolated gap costs one burst. When jitter repeats before a clean interval has passed,
     * use the reserve that would have covered the latest gap, rounded up to a callback boundary.
     * Only the AAudio ring supplies this measurement. Hardware buffers keep their single step.
     */
    int sample(int underruns, long nowMs, int jitterTargetFrames) {
        return sample(underruns, nowMs, jitterTargetFrames, 0, 0, 0, -1, 0);
    }

    boolean sampleDue(long nowMs) {
        return nowMs - lastSampleMs >= 1000;
    }

    /**
     * The first two qualifying pauses in this window and the peak from the third on (see
     * audioRecordPause). A low fill also shows when the extra reserve covered a pause. The highest
     * fill is what the ring really held, which only the memory of the next streams asks for.
     */
    int sample(int underruns, long nowMs, int jitterTargetFrames, int firstPause, int secondPause,
               int laterPeak, int lowestFillFrames, int highestFillFrames) {
        if (!sampleDue(nowMs)) return frames;
        lastSampleMs = nowMs;
        sawLongPause = false;
        if (longPauses) expireLong(nowMs);
        boolean reset = underruns < 0 || lastUnderruns < 0 || underruns < lastUnderruns;
        if (reset) {
            limitUnderruns = 0;
            lastStarvationMs = -CLEAN_MS;
            cleanSinceMs = nowMs;
            if (longPauses) {
                longActive = false;
                recentLongCount = 0;
                lastLongAtMs = 0;
                reactivateUntilMs = 0;
                unprovenStart = 0;
                fills.clear();
                needs.clear();
            }
        }
        if (longPauses && lowestFillFrames >= 0) {
            fills.add(nowMs, Math.max(0, frames - lowestFillFrames));
            // What a fixed Sound buffer holds is no extra
            if (longActive && lowestFillFrames < Math.max(0, frames - Math.max(usualLimit, maximum))) {
                longPauseCame(nowMs);
            }
        }
        if (longPauses && !reset) {
            noteNeed(nowMs, Math.max(firstPause, Math.max(secondPause, laterPeak)), lowestFillFrames, highestFillFrames);
        }
        if (!reset) {
            if (underruns > lastUnderruns) {
                unprovenStart = 0;
                int allowed = allowedMaximum();
                if (frames >= allowed) limitUnderruns++;
                int next = frames + burst;
                boolean repeated = underruns - lastUnderruns > 1 || nowMs - lastStarvationMs < CLEAN_MS;
                if (jitterTargetFrames > 0 && jitterTargetFrames <= frames) {
                    // A short refill ran dry before reaching the target. Native playback now waits
                    // for the full reserve, which already covers this measured gap.
                    next = frames;
                } else if (repeated && jitterTargetFrames > next) {
                    next = (Math.min(jitterTargetFrames, allowed) + burst - 1) / burst * burst;
                }
                frames = Math.min(Math.max(allowed, frames), next);
                lastStarvationMs = cleanSinceMs = nowMs;
            } else if (longPauses && !longActive && frames > giveBackTo()
                    && nowMs - cleanSinceMs >= GIVEBACK_MS) {
                giveBack(nowMs);
            } else if ((!longPauses || !longActive) && nowMs - cleanSinceMs >= CLEAN_MS) {
                limitUnderruns = 0;
                frames = Math.max(minimum, frames - burst);
                cleanSinceMs = nowMs;
            }
        }
        if (longPauses && !reset && firstPause > 0) {
            noteLongPause(nowMs, firstPause);
            if (secondPause > 0) noteLongPause(nowMs, secondPause);
            if (laterPeak > 0) noteLongPause(nowMs, laterPeak);
        }
        lastUnderruns = underruns;
        return frames;
    }

    private int allowedMaximum() {
        return longPauses && longActive ? Math.max(maximum, longMaximum) : maximum;
    }

    private void expireLong(long nowMs) {
        if (longActive && nowMs - lastLongAtMs > LONG_WINDOW_MS) {
            longActive = false;
            recentLongCount = 0;
            // The network is fine today: like any other stream, it takes three.
            reactivateUntilMs = unprovenStart > 0 ? 0 : lastLongAtMs + LONG_WINDOW_MS + REACTIVATE_WINDOW_MS;
        }
    }

    private void longPauseCame(long nowMs) {
        // Not earlier than what a known level is held for.
        lastLongAtMs = Math.max(lastLongAtMs, nowMs);
        cleanSinceMs = nowMs;
        unprovenStart = 0;
    }

    /** What the extra reserve goes back to at once: all of it, where no pause of this stream needed any. */
    private int giveBackTo() {
        return unprovenStart > 0 ? unprovenStart : maximum;
    }

    /**
     * What this second's pauses took: the longest one heard, or what a covered one left the ring short of what
     * it held. Not short of its level: raising that does not refill a ring that is playing, so on a network
     * that has become quiet the missing part would look like a pause every second.
     */
    private void noteNeed(long nowMs, int heardFrames, int lowestFillFrames, int highestFillFrames) {
        int covered = lowestFillFrames < 0 ? 0 : Math.min(frames, highestFillFrames) - lowestFillFrames;
        int needed = Math.max(heardFrames <= longMaximum ? heardFrames : 0, covered);
        needs.add(nowMs, Math.max(0, needed));
        sawLongPause = needed > Math.max(usualLimit, maximum);
    }

    private void giveBack(long nowMs) {
        int stop = Math.max(giveBackTo(), fills.most(nowMs));
        if (stop > frames) stop = frames;
        frames = Math.max(frames - burst, stop);
        if (frames <= unprovenStart) unprovenStart = 0;
        cleanSinceMs = nowMs;
    }

    /**
     * A pause above the usual limit was concealed. Three within LONG_WINDOW_MS switch long-pause
     * mode on; while it is on, another long pause within LONG_WINDOW_MS keeps it on and grows the
     * reserve toward the needed target, capped at LONG_RESERVE_MS plus one device period. After
     * long mode ends, one long pause within REACTIVATE_WINDOW_MS turns it on again by itself.
     */
    private void noteLongPause(long nowMs, int neededFrames) {
        if (neededFrames <= maximum || neededFrames > longMaximum) return;
        if (longActive && nowMs - lastLongAtMs > LONG_WINDOW_MS) {
            longActive = false;
            recentLongCount = 0;
            reactivateUntilMs = lastLongAtMs + LONG_WINDOW_MS + REACTIVATE_WINDOW_MS;
        }
        if (!longActive) {
            boolean oneMore = reactivateUntilMs > 0 && nowMs <= reactivateUntilMs;
            if (reactivateUntilMs > 0 && nowMs > reactivateUntilMs) reactivateUntilMs = 0;
            if (oneMore) {
                longActive = true;
                recentLongCount = 0;
                reactivateUntilMs = 0;
            } else {
                if (recentLongCount == LONG_GAPS) {
                    System.arraycopy(recentLong, 1, recentLong, 0, LONG_GAPS - 1);
                    recentLongCount--;
                }
                recentLong[recentLongCount++] = nowMs;
                if (recentLongCount < LONG_GAPS || nowMs - recentLong[0] > LONG_WINDOW_MS) return;
                longActive = true;
                recentLongCount = 0;
                reactivateUntilMs = 0;
            }
        }
        longPauseCame(nowMs);
        int wanted = Math.max(frames, neededFrames);
        int rounded = (wanted + burst - 1) / burst * burst;
        int cap = allowedMaximum();
        if (rounded > cap) rounded = cap;
        if (rounded > frames) frames = Math.max(minimum, rounded);
    }

    void applied(int actualFrames) {
        if (actualFrames > 0) frames = actualFrames;
    }

    /** Starved in three samples at the limit: for a device buffer the output is broken. */
    boolean needsFallback() {
        return limitUnderruns >= 3;
    }

    int frames() {
        return frames;
    }

    int limit() {
        return allowedMaximum();
    }

    /** The most the samples of the last LONG_WINDOW_MS showed, one a second. */
    private static final class Lately {
        private final long[] atMs = new long[FILL_HISTORY];
        private final int[] frames = new int[FILL_HISTORY];
        private int count, next;

        void add(long nowMs, int needed) {
            atMs[next] = nowMs;
            frames[next] = needed;
            next = (next + 1) % FILL_HISTORY;
            if (count < FILL_HISTORY) count++;
        }

        int most(long nowMs) {
            int most = 0;
            for (int i = 0; i < count; i++) {
                if (atMs[i] <= nowMs && nowMs - atMs[i] <= LONG_WINDOW_MS) most = Math.max(most, frames[i]);
            }
            return most;
        }

        void clear() {
            count = next = 0;
        }
    }

    /**
     * Whether stalls keep repeating: STALL_WARN_COUNT of them, gaps no reserve within the limit covers,
     * within STALL_WARN_WINDOW_MS. They are concealed rather than buffered for, so the log has to say so.
     * The TCL C6K's 130 ms stalls every 1.2 s trip it within about 3 s.
     */
    static final class StallWatch {
        static final int STALL_WARN_COUNT = 3;
        static final long STALL_WARN_WINDOW_MS = 60000;
        // When the latest STALL_WARN_COUNT stalls were seen, oldest first.
        private final long[] seenMs = new long[STALL_WARN_COUNT];
        private int seen, lastStalls;

        StallWatch(int stalls) {
            lastStalls = stalls;
        }

        boolean repeating(int stalls, long nowMs) {
            for (int i = lastStalls; i < stalls; i++) {
                System.arraycopy(seenMs, 1, seenMs, 0, STALL_WARN_COUNT - 1);
                seenMs[STALL_WARN_COUNT - 1] = nowMs;
                seen = Math.min(STALL_WARN_COUNT, seen + 1);
            }
            lastStalls = stalls;
            return seen == STALL_WARN_COUNT && nowMs - seenMs[0] <= STALL_WARN_WINDOW_MS;
        }
    }

    /**
     * Slow trim for clock drift. A device clock slower than the host's (35 ppm measured) leaves a surplus
     * that grows by about 2 ms a minute until the late bound drops a whole packet unfaded, 40 ms of latency
     * later. When all waiting audio (the network queue and the output) stays more than one packet above
     * the reserve for TRIM_AFTER_MS of packets, one packet goes, faded out by the renderer. Steady state
     * never stays there: any packet within one packet of the reserve starts the count again.
     */
    static final class DriftTrim {
        static final int TRIM_AFTER_MS = 2000;
        // Audio in packets seen above the trim line in a row.
        private long aboveFrames;

        boolean trim(int pendingFrames, int queuedFrames, int reserveFrames, int packetFrames, int sampleRate) {
            if (packetFrames <= 0 || sampleRate <= 0) return false;
            long excess = (long)Math.max(0, pendingFrames) + Math.max(0, queuedFrames) - Math.max(0, reserveFrames);
            if (excess <= packetFrames) {
                aboveFrames = 0;
                return false;
            }
            aboveFrames += packetFrames;
            if (aboveFrames < (long)sampleRate * TRIM_AFTER_MS / 1000) return false;
            aboveFrames = 0;
            return true;
        }

        void reset() {
            aboveFrames = 0;
        }
    }

    /**
     * After a route change disconnected AAudio: reopen it on the new route, unless the last reopen came
     * less than REOPEN_SETTLE_MS before and MAX_QUICK_REOPENS of them did so in a row, an output that
     * keeps dying, which AudioTrack takes over.
     */
    static final long REOPEN_SETTLE_MS = 1000;
    static final int MAX_QUICK_REOPENS = 3;

    static boolean reopenAAudio(int quickReopens) {
        return quickReopens < MAX_QUICK_REOPENS;
    }

    static boolean useAAudio(int sdk, int channels, boolean effects, int sampleRate, int nativeRate) {
        return useAAudio(sdk, channels, effects, sampleRate, nativeRate, null, null, null);
    }

    static boolean useAAudio(int sdk, int channels, boolean effects, int sampleRate, int nativeRate, String hardware) {
        return useAAudio(sdk, channels, effects, sampleRate, nativeRate, hardware, null, null);
    }

    static boolean useAAudio(int sdk, int channels, boolean effects, int sampleRate, int nativeRate,
                             String hardware, String board, String socManufacturer) {
        // Amlogic HDMI HALs (e.g. Chromecast with Google TV 4K, Meson-based Android TV boxes)
        // silently desync into choppy/robotic output after 10-15 minutes in AAudio low-latency/
        // exclusive mode without reporting XRuns or disconnecting (Rubylight #246). Fall back to
        // AudioTrack on Amlogic hardware.
        if (isAmlogicHardware(hardware, board, socManufacturer)) return false;
        // Android 8.0's first AAudio implementation, surround before Android 12L (no positional
        // channel mask), and effects retain AudioTrack.
        return sdk >= (channels == 2 ? 27 : 32) && channels >= 2 && !effects && sampleRate == nativeRate;
    }

    static boolean isAmlogicHardware(String hardware) {
        return isAmlogicHardware(hardware, null, null);
    }

    static boolean isAmlogicHardware(String hardware, String board, String socManufacturer) {
        return hasAmlogicPrefix(hardware)
                || hasAmlogicPrefix(board)
                || (socManufacturer != null
                        && socManufacturer.toLowerCase(java.util.Locale.ROOT).contains("amlogic"));
    }

    private static boolean hasAmlogicPrefix(String value) {
        if (value == null) return false;
        String lower = value.toLowerCase(java.util.Locale.ROOT);
        return lower.startsWith("amlogic") || lower.startsWith("meson");
    }
}
