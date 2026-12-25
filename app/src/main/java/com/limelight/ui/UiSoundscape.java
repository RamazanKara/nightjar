package com.limelight.ui;

import android.content.Context;
import android.media.AudioAttributes;
import android.media.AudioFormat;
import android.media.AudioManager;
import android.media.AudioTrack;
import android.os.Build;
import android.os.SystemClock;
import android.preference.PreferenceManager;

import com.limelight.preferences.PreferenceConfiguration;

import java.util.ArrayList;
import java.util.Collections;
import java.util.EnumMap;
import java.util.List;
import java.util.Map;
import java.util.Set;
import java.util.WeakHashMap;
import java.util.concurrent.ExecutorService;
import java.util.concurrent.Executors;
import java.util.concurrent.atomic.AtomicBoolean;
import java.util.concurrent.atomic.AtomicInteger;
import java.util.concurrent.atomic.AtomicLong;
import java.util.concurrent.atomic.AtomicReference;

/**
 * Subtle synthesized UI soundscape paired with {@link Haptics#feedback(android.view.View, Haptics.Event)}.
 * Generates warm short PCM chimes in memory (zero bundled audio assets) and plays them non-blocking via a
 * single-slot latest-wins worker on a low-priority daemon thread, caching one static {@link AudioTrack} per
 * {@link Haptics.Event}. Strictly silent whenever a stream is active ({@link #suspendForStream()} or
 * {@link Haptics#streamOnScreen}), respects {@link PreferenceConfiguration#UI_SOUNDS_PREF_STRING}
 * (default on), and safely no-ops in unit tests.
 */
public final class UiSoundscape {
    static final int SAMPLE_RATE = 44_100;
    /**
     * How long a sleeping output may take to start, a display's or a headset's longer than the device's own. Stopping a
     * chime earlier could cut it off unheard. The next one never waits for this.
     */
    private static final long OUTPUT_START_MS = 300;

    interface TrackHandle {
        /** False once Android could not make the track or gave up on it. A new one still waits for its sound. */
        boolean usable();
        void play();
        int write(short[] pcm, int offset, int length);
        int reloadStaticData();
        void stop();
        void release();
    }

    interface TrackFactory {
        TrackHandle create(int bufferBytes);
    }

    private static final Map<Haptics.Event, short[]> CACHE = new EnumMap<>(Haptics.Event.class);
    private static final Map<Haptics.Event, TrackHandle> TRACKS = new EnumMap<>(Haptics.Event.class);
    private static final AtomicReference<Haptics.Event> PENDING = new AtomicReference<>();
    private static final AtomicBoolean DRAINING = new AtomicBoolean(false);
    private static final AtomicLong SUSPEND_EPOCH = new AtomicLong();
    private static final Object DEFAULT_STREAM_OWNER = new Object();
    private static final Set<Object> ACTIVE_STREAMS =
            Collections.synchronizedSet(Collections.newSetFromMap(new WeakHashMap<>()));
    private static final Object TRACK_LOCK = new Object();
    private static final Object PLAY_WAIT = new Object();
    private static TrackHandle activePlayingTrack;
    private static long tracksEpoch;
    private static volatile TrackFactory trackFactoryForTest;
    /** How many sounds the interface asked for, so a general one can tell that a press already had its own. */
    private static final AtomicInteger ASKED = new AtomicInteger();
    /** When it last asked for one that was no focus tick, on {@link SystemClock#uptimeMillis}. */
    private static volatile long askedAt = Long.MIN_VALUE;
    private static final ExecutorService PLAYER = Executors.newSingleThreadExecutor(r -> {
        Thread t = new Thread(r, "nightjar-ui-sound");
        t.setDaemon(true);
        t.setPriority(Thread.MIN_PRIORITY);
        return t;
    });

    private UiSoundscape() { }

    /** Hard-gates UI sounds silent while a live game stream is active, clearing any pending chime immediately. */
    public static void suspendForStream() {
        suspendForStream(DEFAULT_STREAM_OWNER);
    }

    /**
     * Registers {@code owner} (typically a {@code Game} activity instance) as an active stream so
     * overlapping activity lifecycles cannot unmute UI sounds while another stream is active.
     */
    public static void suspendForStream(Object owner) {
        ACTIVE_STREAMS.add(owner != null ? owner : DEFAULT_STREAM_OWNER);
        PENDING.set(null);
        SUSPEND_EPOCH.incrementAndGet();
        synchronized (PLAY_WAIT) {
            PLAY_WAIT.notifyAll();
        }
        PLAYER.execute(UiSoundscape::releaseStaleTracks);
    }

    /** Re-enables UI sounds after the stream ends or finishes. */
    public static void resumeAfterStream() {
        resumeAfterStream(DEFAULT_STREAM_OWNER);
    }

    /** Unregisters {@code owner}; UI sounds only resume once every active stream owner has finished. */
    public static void resumeAfterStream(Object owner) {
        ACTIVE_STREAMS.remove(owner != null ? owner : DEFAULT_STREAM_OWNER);
    }

    /** True while UI sounds are hard-suspended by at least one active stream. */
    static boolean isStreamSuspended() {
        return !ACTIVE_STREAMS.isEmpty();
    }

    /** For tests: inspects the single-slot pending chime without draining it. */
    static Haptics.Event pendingForTest() {
        return PENDING.get();
    }

    /** For tests: clears any queued pending chime and resumes from stream suspension. */
    static void resetForTest() {
        PENDING.set(null);
        askedAt = Long.MIN_VALUE;
        ACTIVE_STREAMS.clear();
        SUSPEND_EPOCH.incrementAndGet();
        trackFactoryForTest = null;
        synchronized (PLAY_WAIT) {
            PLAY_WAIT.notifyAll();
        }
        releaseAllTracksNow();
    }

    static void setTrackFactoryForTest(TrackFactory factory) {
        SUSPEND_EPOCH.incrementAndGet();
        releaseAllTracksNow();
        trackFactoryForTest = factory;
    }

    /** Enqueues {@code event} into the single-slot latest-wins buffer (dropping stale rapid events). */
    static boolean enqueueLatest(Haptics.Event event) {
        if (event == null || isStreamSuspended()) return false;
        PENDING.set(event);
        synchronized (PLAY_WAIT) {
            PLAY_WAIT.notifyAll();
        }
        if (isStreamSuspended()) {
            PENDING.set(null);
            return false;
        }
        return true;
    }

    /** Plays the synthesized chime for {@code event} unless streaming, opted out, or running in a unit test. */
    public static void play(Context context, Haptics.Event event) {
        if (context == null || event == null) return;
        ASKED.incrementAndGet();
        if (event != Haptics.Event.FOCUS_TICK) askedAt = SystemClock.uptimeMillis();
        if (!shouldPlay(context)) return;
        if (trackFactoryForTest == null && isTestEnvironment()) return;
        if (!enqueueLatest(event)) return;
        scheduleDrain();
    }

    static int asked() {
        return ASKED.get();
    }

    /** Whether a press or Back has had its sound in the last {@code ms} milliseconds. */
    static boolean askedWithin(long ms) {
        return askedAt != Long.MIN_VALUE && SystemClock.uptimeMillis() - askedAt < ms;
    }

    private static void scheduleDrain() {
        if (!DRAINING.compareAndSet(false, true)) return;
        PLAYER.execute(UiSoundscape::drainLoop);
    }

    private static void drainLoop() {
        try {
            while (true) {
                if (isStreamSuspended()) {
                    PENDING.set(null);
                    releaseStaleTracks();
                    return;
                }
                releaseStaleTracks();
                Haptics.Event next = PENDING.getAndSet(null);
                if (next == null) {
                    stopIdleTrack();
                    return;
                }
                if (isStreamSuspended()) {
                    releaseStaleTracks();
                    return;
                }
                playEvent(next);
            }
        } finally {
            DRAINING.set(false);
            if (!isStreamSuspended() && PENDING.get() != null) {
                scheduleDrain();
            }
        }
    }

    /**
     * Whether UI sounds are allowed for {@code context}: never while streaming or on a device set to silent, else follows
     * {@code checkbox_ui_sounds}. A device set to vibrate still plays them, at the media volume.
     */
    static boolean shouldPlay(Context context) {
        if (context == null) return false;
        if (isStreamSuspended() || Haptics.streamOnScreen(context)) return false;
        try {
            if (!PreferenceManager.getDefaultSharedPreferences(context)
                    .getBoolean(PreferenceConfiguration.UI_SOUNDS_PREF_STRING, true)) return false;
            AudioManager audio = (AudioManager) context.getSystemService(Context.AUDIO_SERVICE);
            return audio == null || audio.getRingerMode() != AudioManager.RINGER_MODE_SILENT;
        } catch (RuntimeException ignored) {
            return false;
        }
    }

    /** True under Robolectric / local JVM unit tests where native audio playback is unavailable. */
    static boolean isTestEnvironment() {
        return "robolectric".equalsIgnoreCase(Build.FINGERPRINT) || Build.FINGERPRINT == null;
    }

    /** Returns the cached 16-bit mono PCM chime for {@code event}. */
    static short[] pcmFor(Haptics.Event event) {
        synchronized (CACHE) {
            short[] cached = CACHE.get(event);
            if (cached == null) {
                cached = synthesize(event);
                CACHE.put(event, cached);
            }
            return cached;
        }
    }

    /** Synthesizes a smooth, click-free warm PCM chime for {@code event}. */
    static short[] synthesize(Haptics.Event event) {
        switch (event) {
            case FOCUS_TICK:
                return tone(18, 860.0, 740.0, 0.14, 0.12);
            case SNAP_GRID:
                return tone(20, 1020.0, 880.0, 0.15, 0.10);
            case TOGGLE:
                return tone(28, 620.0, 820.0, 0.18, 0.18);
            case BACK:
                return tone(34, 560.0, 390.0, 0.17, 0.15);
            case CONFIRM:
                return twoTone(42, 620.0, 930.0, 0.19);
            case REJECT:
                return doubleThump(58, 250.0, 0.20);
            case LAUNCH_START:
            default:
                return launchSwell(96, 440.0, 660.0, 880.0, 0.20);
        }
    }

    private static short[] tone(int durationMs, double fStart, double fEnd, double gain, double harmonic) {
        int samples = (SAMPLE_RATE * durationMs) / 1000;
        short[] out = new short[samples];
        double phase = 0.0;
        double phase2 = 0.0;
        for (int i = 0; i < samples; i++) {
            double t = (double) i / samples;
            double freq = fStart + (fEnd - fStart) * t;
            phase += 2.0 * Math.PI * freq / SAMPLE_RATE;
            phase2 += 2.0 * Math.PI * (freq * 2.0) / SAMPLE_RATE;
            double env = envelope(t, 0.08, 4.8);
            double v = (Math.sin(phase) + harmonic * Math.sin(phase2)) * env * gain;
            out[i] = clampSample(v);
        }
        return out;
    }

    private static short[] twoTone(int durationMs, double f1, double f2, double gain) {
        int samples = (SAMPLE_RATE * durationMs) / 1000;
        short[] out = new short[samples];
        double p1 = 0.0;
        double p2 = 0.0;
        int offset = samples / 4;
        for (int i = 0; i < samples; i++) {
            double t1 = (double) i / samples;
            p1 += 2.0 * Math.PI * f1 / SAMPLE_RATE;
            double v = Math.sin(p1) * envelope(t1, 0.06, 5.0);
            if (i >= offset) {
                double t2 = (double) (i - offset) / (samples - offset);
                p2 += 2.0 * Math.PI * f2 / SAMPLE_RATE;
                v += 0.85 * Math.sin(p2) * envelope(t2, 0.07, 4.2);
            }
            out[i] = clampSample(v * gain * 0.65);
        }
        return out;
    }

    private static short[] doubleThump(int durationMs, double freq, double gain) {
        int samples = (SAMPLE_RATE * durationMs) / 1000;
        short[] out = new short[samples];
        int half = samples / 2;
        double phase = 0.0;
        for (int i = 0; i < samples; i++) {
            int local = i < half ? i : i - half;
            double t = (double) local / half;
            double f = i < half ? freq : freq * 0.86;
            phase += 2.0 * Math.PI * f / SAMPLE_RATE;
            double env = envelope(t, 0.08, 6.0);
            out[i] = clampSample(Math.sin(phase) * env * gain);
        }
        return out;
    }

    private static short[] launchSwell(int durationMs, double f1, double f2, double f3, double gain) {
        int samples = (SAMPLE_RATE * durationMs) / 1000;
        short[] out = new short[samples];
        double p1 = 0.0, p2 = 0.0, p3 = 0.0;
        for (int i = 0; i < samples; i++) {
            double t = (double) i / samples;
            p1 += 2.0 * Math.PI * f1 / SAMPLE_RATE;
            p2 += 2.0 * Math.PI * f2 / SAMPLE_RATE;
            p3 += 2.0 * Math.PI * f3 / SAMPLE_RATE;
            double env = envelope(t, 0.14, 3.4);
            double v = (0.55 * Math.sin(p1) + 0.30 * Math.sin(p2) + 0.15 * Math.sin(p3)) * env * gain;
            out[i] = clampSample(v);
        }
        return out;
    }

    private static double envelope(double t, double attackFrac, double decayRate) {
        double attack = t < attackFrac ? Math.sin((t / attackFrac) * (Math.PI * 0.5)) : 1.0;
        double decay = Math.exp(-decayRate * Math.max(0.0, t - attackFrac));
        double tail = t > 0.90 ? (1.0 - t) / 0.10 : 1.0;
        return attack * decay * Math.max(0.0, tail);
    }

    private static short clampSample(double v) {
        double clamped = Math.max(-1.0, Math.min(1.0, v));
        return (short) Math.round(clamped * Short.MAX_VALUE);
    }

    /**
     * The chimes follow the media volume, like a game's own menu. Android's usage for interface sounds follows the
     * ringer instead: a phone set to vibrate would play none of them (nightjar#468).
     */
    static AudioAttributes attributes() {
        return new AudioAttributes.Builder()
                .setUsage(AudioAttributes.USAGE_GAME)
                .setContentType(AudioAttributes.CONTENT_TYPE_SONIFICATION)
                .build();
    }

    static TrackHandle createTrack(int bufferBytes) {
        TrackFactory factory = trackFactoryForTest;
        if (factory != null) {
            return factory.create(bufferBytes);
        }
        AudioFormat format = new AudioFormat.Builder()
                .setSampleRate(SAMPLE_RATE)
                .setEncoding(AudioFormat.ENCODING_PCM_16BIT)
                .setChannelMask(AudioFormat.CHANNEL_OUT_MONO)
                .build();
        AudioTrack track = new AudioTrack.Builder()
                .setAudioAttributes(attributes())
                .setAudioFormat(format)
                .setBufferSizeInBytes(bufferBytes)
                .setTransferMode(AudioTrack.MODE_STATIC)
                .build();
        return new TrackHandle() {
            // A static track says STATE_NO_STATIC_DATA until its sound is written, not STATE_INITIALIZED.
            @Override public boolean usable() { return track.getState() != AudioTrack.STATE_UNINITIALIZED; }
            @Override public void play() { track.play(); }
            @Override public int write(short[] pcm, int offset, int length) { return track.write(pcm, offset, length); }
            @Override public int reloadStaticData() { return track.reloadStaticData(); }
            @Override public void stop() { track.stop(); }
            @Override public void release() { track.release(); }
        };
    }

    private static void safeDispose(TrackHandle track) {
        if (track == null) return;
        try {
            track.stop();
        } catch (IllegalStateException ignored) { }
        try {
            track.release();
        } catch (RuntimeException ignored) { }
    }

    private static void releaseStaleTracks() {
        List<TrackHandle> toRelease = null;
        synchronized (TRACK_LOCK) {
            long targetEpoch = SUSPEND_EPOCH.get();
            if (!isStreamSuspended() && tracksEpoch == targetEpoch) {
                return;
            }
            toRelease = drainTracksLocked(targetEpoch);
        }
        disposeAll(toRelease);
    }

    private static void releaseAllTracksNow() {
        List<TrackHandle> toRelease;
        synchronized (TRACK_LOCK) {
            toRelease = drainTracksLocked(SUSPEND_EPOCH.get());
        }
        disposeAll(toRelease);
    }

    private static List<TrackHandle> drainTracksLocked(long nextEpoch) {
        List<TrackHandle> toRelease = null;
        if (!TRACKS.isEmpty() || activePlayingTrack != null) {
            toRelease = new ArrayList<>(TRACKS.values());
            if (activePlayingTrack != null && !toRelease.contains(activePlayingTrack)) {
                toRelease.add(activePlayingTrack);
            }
            TRACKS.clear();
            activePlayingTrack = null;
        }
        tracksEpoch = nextEpoch;
        return toRelease;
    }

    private static void disposeAll(List<TrackHandle> tracks) {
        if (tracks == null) return;
        for (TrackHandle track : tracks) {
            safeDispose(track);
        }
    }

    private static void stopIdleTrack() {
        synchronized (TRACK_LOCK) {
            if (activePlayingTrack != null) {
                try {
                    activePlayingTrack.stop();
                } catch (IllegalStateException ignored) { }
                activePlayingTrack = null;
            }
        }
    }

    private static void playEvent(Haptics.Event event) {
        short[] pcm = pcmFor(event);
        if (pcm == null || pcm.length == 0 || isStreamSuspended()) return;
        TrackHandle toDispose = null;
        try {
            long playEpoch = SUSPEND_EPOCH.get();
            TrackHandle track;
            boolean needEpochReset = false;
            synchronized (TRACK_LOCK) {
                if (isStreamSuspended() || playEpoch != SUSPEND_EPOCH.get()) {
                    return;
                }
                if (tracksEpoch != playEpoch) {
                    needEpochReset = true;
                    track = null;
                } else {
                    track = TRACKS.get(event);
                }
                if (activePlayingTrack != null && activePlayingTrack != track) {
                    try {
                        activePlayingTrack.stop();
                    } catch (IllegalStateException ignored) { }
                    activePlayingTrack = null;
                }
                if (track != null) {
                    if (!track.usable()) {
                        TRACKS.remove(event);
                        toDispose = track;
                        track = null;
                    } else {
                        if (activePlayingTrack == track) {
                            try {
                                track.stop();
                            } catch (IllegalStateException ignored) { }
                            activePlayingTrack = null;
                        }
                        if (track.reloadStaticData() != AudioTrack.SUCCESS) {
                            TRACKS.remove(event);
                            toDispose = track;
                            track = null;
                        }
                    }
                }
            }
            if (needEpochReset) {
                releaseStaleTracks();
            }
            if (toDispose != null) {
                safeDispose(toDispose);
                toDispose = null;
            }
            if (track == null) {
                if (isStreamSuspended() || playEpoch != SUSPEND_EPOCH.get()) return;
                TrackHandle created = createTrack(pcm.length * 2);
                if (created == null || !created.usable() || isStreamSuspended() || playEpoch != SUSPEND_EPOCH.get()) {
                    safeDispose(created);
                    return;
                }
                // Static AudioTrack requires PCM to be loaded before play().
                int written = created.write(pcm, 0, pcm.length);
                if (written < pcm.length || isStreamSuspended() || playEpoch != SUSPEND_EPOCH.get()) {
                    safeDispose(created);
                    return;
                }
                synchronized (TRACK_LOCK) {
                    if (isStreamSuspended() || playEpoch != SUSPEND_EPOCH.get()) {
                        toDispose = created;
                    } else {
                        tracksEpoch = playEpoch;
                        TrackHandle existing = TRACKS.put(event, created);
                        if (existing != null && existing != created) {
                            toDispose = existing;
                        }
                        track = created;
                    }
                }
                if (toDispose != null) {
                    safeDispose(toDispose);
                    toDispose = null;
                }
                if (track == null) return;
            }
            synchronized (TRACK_LOCK) {
                if (TRACKS.get(event) != track || isStreamSuspended() || playEpoch != SUSPEND_EPOCH.get()
                        || !track.usable()) {
                    return;
                }
                if (activePlayingTrack != null && activePlayingTrack != track) {
                    try {
                        activePlayingTrack.stop();
                    } catch (IllegalStateException ignored) { }
                }
                track.play();
                activePlayingTrack = track;
            }
            long waitMs = (pcm.length * 1000L) / SAMPLE_RATE + OUTPUT_START_MS;
            long deadline = System.nanoTime() + waitMs * 1_000_000L;
            synchronized (PLAY_WAIT) {
                while (!isStreamSuspended() && PENDING.get() == null) {
                    long remainingMs = (deadline - System.nanoTime()) / 1_000_000L;
                    if (remainingMs <= 0L) break;
                    PLAY_WAIT.wait(remainingMs);
                }
            }
        } catch (Throwable ignored) {
            // Audio device unavailable or interrupted; UI feedback must never crash.
            releaseAllTracksNow();
        } finally {
            safeDispose(toDispose);
        }
    }
}
