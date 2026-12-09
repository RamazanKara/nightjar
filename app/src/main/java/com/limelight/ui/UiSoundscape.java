package com.limelight.ui;

import android.content.Context;
import android.media.AudioAttributes;
import android.media.AudioFormat;
import android.media.AudioTrack;
import android.os.Build;
import android.preference.PreferenceManager;

import com.limelight.preferences.PreferenceConfiguration;

import java.util.Collections;
import java.util.EnumMap;
import java.util.IdentityHashMap;
import java.util.Map;
import java.util.Set;
import java.util.concurrent.ExecutorService;
import java.util.concurrent.Executors;
import java.util.concurrent.atomic.AtomicBoolean;
import java.util.concurrent.atomic.AtomicReference;

/**
 * Subtle synthesized UI soundscape paired with {@link Haptics#feedback(android.view.View, Haptics.Event)}.
 * Generates warm short PCM chimes in memory (zero bundled audio assets) and plays them non-blocking via a
 * single-slot latest-wins worker on a low-priority daemon thread. Strictly silent whenever a stream is active
 * ({@link #suspendForStream()} or {@link Haptics#streamOnScreen}), respects
 * {@link PreferenceConfiguration#UI_SOUNDS_PREF_STRING} (default on), and safely no-ops in unit tests.
 */
public final class UiSoundscape {
    static final int SAMPLE_RATE = 44_100;

    private static final Map<Haptics.Event, short[]> CACHE = new EnumMap<>(Haptics.Event.class);
    private static final AtomicReference<Haptics.Event> PENDING = new AtomicReference<>();
    private static final AtomicBoolean DRAINING = new AtomicBoolean(false);
    private static final Object DEFAULT_STREAM_OWNER = new Object();
    private static final Set<Object> ACTIVE_STREAMS =
            Collections.synchronizedSet(Collections.newSetFromMap(new IdentityHashMap<>()));
    private static volatile AudioTrack activeTrack;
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
        AudioTrack running = activeTrack;
        if (running != null) {
            try {
                running.pause();
                running.flush();
            } catch (IllegalStateException ignored) { }
        }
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
        ACTIVE_STREAMS.clear();
    }

    /** Enqueues {@code event} into the single-slot latest-wins buffer (dropping stale rapid events). */
    static boolean enqueueLatest(Haptics.Event event) {
        if (event == null || isStreamSuspended()) return false;
        PENDING.set(event);
        if (isStreamSuspended()) {
            PENDING.set(null);
            return false;
        }
        return true;
    }

    /** Plays the synthesized chime for {@code event} unless streaming, opted out, or running in a unit test. */
    public static void play(Context context, Haptics.Event event) {
        if (context == null || event == null) return;
        if (!shouldPlay(context)) return;
        if (isTestEnvironment()) return;
        if (!enqueueLatest(event)) return;
        scheduleDrain();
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
                    return;
                }
                Haptics.Event next = PENDING.getAndSet(null);
                if (next == null) return;
                if (isStreamSuspended()) return;
                playPcm(pcmFor(next));
            }
        } finally {
            DRAINING.set(false);
            if (!isStreamSuspended() && PENDING.get() != null) {
                scheduleDrain();
            }
        }
    }

    /** Whether UI sounds are allowed for {@code context}: never while streaming, else follows {@code checkbox_ui_sounds}. */
    static boolean shouldPlay(Context context) {
        if (context == null) return false;
        if (isStreamSuspended() || Haptics.streamOnScreen(context)) return false;
        try {
            return PreferenceManager.getDefaultSharedPreferences(context)
                    .getBoolean(PreferenceConfiguration.UI_SOUNDS_PREF_STRING, true);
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

    private static void playPcm(short[] pcm) {
        if (pcm == null || pcm.length == 0 || isStreamSuspended()) return;
        AudioTrack track = null;
        try {
            int bytes = pcm.length * 2;
            AudioAttributes attrs = new AudioAttributes.Builder()
                    .setUsage(AudioAttributes.USAGE_ASSISTANCE_SONIFICATION)
                    .setContentType(AudioAttributes.CONTENT_TYPE_SONIFICATION)
                    .build();
            AudioFormat format = new AudioFormat.Builder()
                    .setSampleRate(SAMPLE_RATE)
                    .setEncoding(AudioFormat.ENCODING_PCM_16BIT)
                    .setChannelMask(AudioFormat.CHANNEL_OUT_MONO)
                    .build();
            if (isStreamSuspended()) return;
            track = new AudioTrack.Builder()
                    .setAudioAttributes(attrs)
                    .setAudioFormat(format)
                    .setBufferSizeInBytes(bytes)
                    .setTransferMode(AudioTrack.MODE_STATIC)
                    .build();
            if (track.getState() != AudioTrack.STATE_INITIALIZED || isStreamSuspended()) return;
            activeTrack = track;
            track.write(pcm, 0, pcm.length);
            if (isStreamSuspended()) return;
            track.play();
            long waitMs = Math.max(10L, (pcm.length * 1000L) / SAMPLE_RATE + 15L);
            Thread.sleep(waitMs);
        } catch (Throwable ignored) {
            // Audio device unavailable or interrupted; UI feedback must never crash.
        } finally {
            activeTrack = null;
            if (track != null) {
                try {
                    track.stop();
                } catch (IllegalStateException ignored) { }
                track.release();
            }
        }
    }
}
