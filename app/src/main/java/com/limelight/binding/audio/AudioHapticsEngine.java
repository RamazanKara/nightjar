package com.limelight.binding.audio;

import android.content.Context;
import android.media.AudioAttributes;
import android.os.Build;
import android.os.VibrationAttributes;
import android.os.VibrationEffect;
import android.os.Vibrator;
import android.os.VibratorManager;

import com.limelight.binding.input.ControllerHandler;
import com.limelight.nvstream.jni.NightjarInputJni;

import java.util.Objects;
import java.util.concurrent.locks.LockSupport;
import java.util.function.Consumer;

/**
 * Client-side real-time audio-to-haptics engine driving Android device vibration motors and/or
 * connected gamepad rumble motors from decoded stream audio.
 *
 * <p>Audio PCM is tapped without blocking or allocating inside Rust's audio decode/render path
 * into a lock-free SPSC ring ({@code client/protocol/android/src/audio_haptics.rs}). When disabled
 * (the default), no analyzer thread is created and the native tap performs a single relaxed atomic
 * load, incurring zero CPU/battery overhead.
 *
 * <p>Scene-mode UX and output-target routing draw inspiration from {@code AlkaidLab/moonlight-audio-haptics}
 * (Apache-2.0) and {@code qiin2333/moonlight-vplus} ({@code AudioVibrationService.kt}, GPL-3.0); the
 * underlying multi-band DSP, SPSC ring, and rumble-priority mixer are independent Rust implementations.
 */
public final class AudioHapticsEngine {
    public static final String SCENE_AUTO = "auto";
    public static final String SCENE_GAME = "game";
    public static final String SCENE_MUSIC = "music";

    public static final String TARGET_DEVICE = "device";
    public static final String TARGET_CONTROLLER = "controller";
    public static final String TARGET_BOTH = "both";

    public static final int DEFAULT_INTENSITY_PCT = 100;
    public static final int MIN_INTENSITY_PCT = 10;
    public static final int MAX_INTENSITY_PCT = 200;

    public static final int DEFAULT_NOISE_GATE_PCT = 15;
    public static final int MIN_NOISE_GATE_PCT = 0;
    public static final int MAX_NOISE_GATE_PCT = 100;

    private static final long TICK_NANOS = 10_000_000L; // 10 ms cadence (100 Hz)
    private static final int IDLE_CANCEL_TICKS = 6; // 60 ms without audio cancels motor output
    private static final long SUSTAINED_PULSE_MS = 80L;
    private static final long JOIN_TIMEOUT_MS = 250L;

    /** Immutable live configuration for the audio-to-haptics engine. */
    public static final class Config {
        public final boolean enabled;
        public final String scene;
        public final String target;
        public final int intensityPct;
        public final int noiseGatePct;

        public Config(boolean enabled, String scene, String target, int intensityPct, int noiseGatePct) {
            this.enabled = enabled;
            this.scene = normalizeScene(scene);
            this.target = normalizeTarget(target);
            this.intensityPct = clamp(intensityPct, MIN_INTENSITY_PCT, MAX_INTENSITY_PCT);
            this.noiseGatePct = clamp(noiseGatePct, MIN_NOISE_GATE_PCT, MAX_NOISE_GATE_PCT);
        }

        public static Config disabled() {
            return new Config(false, SCENE_AUTO, TARGET_DEVICE, DEFAULT_INTENSITY_PCT, DEFAULT_NOISE_GATE_PCT);
        }

        public int sceneOrdinal() {
            return sceneToOrdinal(scene);
        }

        public int targetOrdinal() {
            return targetToOrdinal(target);
        }

        public boolean drivesDevice() {
            return TARGET_DEVICE.equals(target) || TARGET_BOTH.equals(target);
        }

        public boolean drivesController() {
            return TARGET_CONTROLLER.equals(target) || TARGET_BOTH.equals(target);
        }

        @Override
        public boolean equals(Object o) {
            if (this == o) return true;
            if (!(o instanceof Config)) return false;
            Config other = (Config) o;
            return enabled == other.enabled
                    && intensityPct == other.intensityPct
                    && noiseGatePct == other.noiseGatePct
                    && scene.equals(other.scene)
                    && target.equals(other.target);
        }

        @Override
        public int hashCode() {
            return Objects.hash(enabled, scene, target, intensityPct, noiseGatePct);
        }
    }

    /** Bridge to the native lock-free tap and Rust DSP analyzer (injectable for tests). */
    public interface NativeBridge {
        void configure(boolean enabled, int sceneOrdinal, int targetOrdinal, int intensityPct, int noiseGatePct);
        void reset();
        int pushPcm(short[] pcm, int length, int channels, int sampleRate);
        int step(int[] outInts);
        long droppedFrames();
    }

    /** Output motor abstraction for device vibrator + controller rumble (injectable for tests). */
    public interface OutputSink {
        boolean hasDeviceVibrator();
        boolean isDeviceHostRumbleActive();
        void vibrateDevice(int amplitude, boolean transientPulse, int transientDurationMs);
        void cancelDevice();
        void submitControllerRumble(short low, short high);
        void clearControllerRumble();
    }

    private static final NativeBridge DEFAULT_NATIVE_BRIDGE = new NativeBridge() {
        @Override
        public void configure(boolean enabled, int sceneOrdinal, int targetOrdinal, int intensityPct, int noiseGatePct) {
            NightjarInputJni.audioHapticsConfigure(enabled, sceneOrdinal, targetOrdinal, intensityPct, noiseGatePct);
        }

        @Override
        public void reset() {
            NightjarInputJni.audioHapticsReset();
        }

        @Override
        public int pushPcm(short[] pcm, int length, int channels, int sampleRate) {
            return NightjarInputJni.audioHapticsPushPcm(pcm, length, channels, sampleRate);
        }

        @Override
        public int step(int[] outInts) {
            return NightjarInputJni.audioHapticsStep(outInts);
        }

        @Override
        public long droppedFrames() {
            return NightjarInputJni.audioHapticsDroppedFrames();
        }
    };

    private final NativeBridge nativeBridge;
    private final OutputSink outputSink;
    private final boolean spawnWorker;
    private final Object lock = new Object();

    private volatile Config config = Config.disabled();
    private volatile boolean paused;
    private volatile boolean stopped;
    // Matches Rust SceneMode ordinals: 0 = Game, 1 = Music, 2 = Auto.
    private volatile int detectedSceneOrdinal = 0;
    private volatile Consumer<String> onDetectedSceneChanged;
    private Thread worker;

    // Accessed only from worker thread or under lock when worker is stopped.
    private int lastDeviceAmplitude;
    private int lastControllerLow;
    private int lastControllerHigh;
    private int emptyTicks;

    public AudioHapticsEngine(Context context, ControllerHandler controllerHandler) {
        this(DEFAULT_NATIVE_BRIDGE, new AndroidOutputSink(context, controllerHandler));
    }

    public AudioHapticsEngine(NativeBridge nativeBridge, OutputSink outputSink) {
        this(nativeBridge, outputSink, true);
    }

    AudioHapticsEngine(NativeBridge nativeBridge, OutputSink outputSink, boolean spawnWorker) {
        this.nativeBridge = Objects.requireNonNull(nativeBridge);
        this.outputSink = Objects.requireNonNull(outputSink);
        this.spawnWorker = spawnWorker;
    }

    public static String normalizeScene(String scene) {
        if (SCENE_GAME.equals(scene)) return SCENE_GAME;
        if (SCENE_MUSIC.equals(scene)) return SCENE_MUSIC;
        return SCENE_AUTO;
    }

    public static String normalizeTarget(String target) {
        if (TARGET_CONTROLLER.equals(target)) return TARGET_CONTROLLER;
        if (TARGET_BOTH.equals(target)) return TARGET_BOTH;
        return TARGET_DEVICE;
    }

    /** Maps scene key to Rust {@code nightjar_policy::audio_haptics::SceneMode} ordinal (Game=0, Music=1, Auto=2). */
    public static int sceneToOrdinal(String scene) {
        if (SCENE_GAME.equals(scene)) return 0;
        if (SCENE_MUSIC.equals(scene)) return 1;
        return 2;
    }

    /** Maps Rust {@code SceneMode} ordinal (Game=0, Music=1, Auto=2) back to its key. */
    public static String ordinalToScene(int ordinal) {
        if (ordinal == 0) return SCENE_GAME;
        if (ordinal == 1) return SCENE_MUSIC;
        return SCENE_AUTO;
    }

    public static int targetToOrdinal(String target) {
        if (TARGET_CONTROLLER.equals(target)) return 1;
        if (TARGET_BOTH.equals(target)) return 2;
        return 0;
    }

    private static int clamp(int value, int min, int max) {
        return Math.max(min, Math.min(max, value));
    }

    public Config getConfig() {
        return config;
    }

    /** Returns the active scene classified by Auto-detect ("game" or "music"), or the explicit scene. */
    public String getDetectedScene() {
        Config c = config;
        if (!SCENE_AUTO.equals(c.scene)) {
            return c.scene;
        }
        return detectedSceneOrdinal == 1 ? SCENE_MUSIC : SCENE_GAME;
    }

    /** Registers an optional listener invoked when Auto-detect switches between "game" and "music". */
    public void setOnDetectedSceneChanged(Consumer<String> listener) {
        this.onDetectedSceneChanged = listener;
    }

    public boolean isRunning() {
        synchronized (lock) {
            return worker != null && worker.isAlive();
        }
    }

    public long getDroppedFrames() {
        return nativeBridge.droppedFrames();
    }

    /** Submits interleaved PCM samples into the lock-free native tap when enabled. */
    public int pushPcm(short[] pcm, int length, int channels, int sampleRate) {
        if (stopped || paused || !config.enabled || pcm == null || length <= 0 || channels <= 0) {
            return 0;
        }
        return nativeBridge.pushPcm(pcm, length, channels, sampleRate);
    }

    /** Applies a new live configuration, starting or stopping the analyzer thread as needed. */
    public void updateConfig(Config newConfig) {
        Config normalized = newConfig != null ? newConfig : Config.disabled();
        Thread toJoin = null;
        synchronized (lock) {
            if (stopped) {
                config = Config.disabled();
                return;
            }
            Config prev = config;
            config = normalized;
            boolean active = normalized.enabled && !paused;
            nativeBridge.configure(
                    active,
                    normalized.sceneOrdinal(),
                    normalized.targetOrdinal(),
                    normalized.intensityPct,
                    normalized.noiseGatePct);
            if (!normalized.drivesDevice() && prev.drivesDevice()) {
                if (!outputSink.isDeviceHostRumbleActive()) {
                    outputSink.cancelDevice();
                }
                lastDeviceAmplitude = 0;
            }
            if (!normalized.drivesController() && prev.drivesController()) {
                outputSink.clearControllerRumble();
                lastControllerLow = 0;
                lastControllerHigh = 0;
            }
            if (active) {
                ensureWorkerStartedLocked();
            } else {
                toJoin = detachWorkerLocked();
            }
        }
        joinQuietly(toJoin);
        synchronized (lock) {
            if (!stopped && (!config.enabled || paused)) {
                cancelOutputsLocked();
            }
        }
    }

    /** Pauses or resumes audio-to-haptics on focus loss, PiP, or stream pause. */
    public void setPaused(boolean shouldPause) {
        Thread toJoin = null;
        synchronized (lock) {
            if (stopped || paused == shouldPause) {
                return;
            }
            paused = shouldPause;
            Config c = config;
            boolean active = c.enabled && !paused;
            nativeBridge.configure(
                    active,
                    c.sceneOrdinal(),
                    c.targetOrdinal(),
                    c.intensityPct,
                    c.noiseGatePct);
            if (active) {
                ensureWorkerStartedLocked();
            } else {
                toJoin = detachWorkerLocked();
            }
        }
        joinQuietly(toJoin);
        synchronized (lock) {
            if (!stopped && (!config.enabled || paused)) {
                cancelOutputsLocked();
            }
        }
    }

    /** Permanently stops the engine, joins its thread boundedly, and cancels all motor outputs. */
    public void stop() {
        Thread toJoin;
        synchronized (lock) {
            if (stopped) {
                return;
            }
            stopped = true;
            config = Config.disabled();
            onDetectedSceneChanged = null;
            toJoin = detachWorkerLocked();
        }
        // Join worker before resetting native SPSC ring / DSP so no concurrent step_internal runs.
        joinQuietly(toJoin);
        nativeBridge.reset();
        synchronized (lock) {
            cancelOutputsLocked();
        }
    }

    /** Runs a single DSP drain + motor dispatch step (visible for deterministic unit testing). */
    public boolean stepOnce(int[] outScratch) {
        Config c = config;
        if (stopped || paused || !c.enabled) {
            return false;
        }
        int processed = nativeBridge.step(outScratch);
        if (processed <= 0) {
            emptyTicks++;
            if (emptyTicks >= IDLE_CANCEL_TICKS) {
                silenceOutputs();
            }
            return false;
        }
        emptyTicks = 0;
        int deviceAmp = clamp(outScratch[0], 0, 255);
        int gamepadLow = clamp(outScratch[1], 0, 0xFFFF);
        int gamepadHigh = clamp(outScratch[2], 0, 0xFFFF);
        boolean hasTransient = outScratch[3] != 0;
        int transientDurationMs = clamp(outScratch[4], 15, 60);
        int detected = outScratch[5];
        if ((detected == 0 || detected == 1) && detected != detectedSceneOrdinal) {
            detectedSceneOrdinal = detected;
            Consumer<String> listener = onDetectedSceneChanged;
            if (listener != null && SCENE_AUTO.equals(c.scene)) {
                listener.accept(detected == 1 ? SCENE_MUSIC : SCENE_GAME);
            }
        }

        dispatchDevice(c, deviceAmp, hasTransient, transientDurationMs);
        dispatchController(c, gamepadLow, gamepadHigh);
        return true;
    }

    private void dispatchDevice(Config c, int amplitude, boolean hasTransient, int transientDurationMs) {
        if (!c.drivesDevice() || !outputSink.hasDeviceVibrator()) {
            if (lastDeviceAmplitude != 0) {
                outputSink.cancelDevice();
                lastDeviceAmplitude = 0;
            }
            return;
        }
        if (outputSink.isDeviceHostRumbleActive()) {
            // Host rumble owns the Android device vibrator; do not cancel or fight it.
            lastDeviceAmplitude = 0;
            return;
        }
        if (amplitude <= 0) {
            if (lastDeviceAmplitude != 0) {
                outputSink.cancelDevice();
                lastDeviceAmplitude = 0;
            }
            return;
        }
        outputSink.vibrateDevice(amplitude, hasTransient, transientDurationMs);
        lastDeviceAmplitude = amplitude;
    }

    private void dispatchController(Config c, int low, int high) {
        if (!c.drivesController()) {
            if (lastControllerLow != 0 || lastControllerHigh != 0) {
                outputSink.clearControllerRumble();
                lastControllerLow = 0;
                lastControllerHigh = 0;
            }
            return;
        }
        if (low == 0 && high == 0) {
            if (lastControllerLow != 0 || lastControllerHigh != 0) {
                outputSink.submitControllerRumble((short) 0, (short) 0);
                lastControllerLow = 0;
                lastControllerHigh = 0;
            }
            return;
        }
        outputSink.submitControllerRumble((short) low, (short) high);
        lastControllerLow = low;
        lastControllerHigh = high;
    }

    private void silenceOutputs() {
        if (lastDeviceAmplitude != 0) {
            if (!outputSink.isDeviceHostRumbleActive()) {
                outputSink.cancelDevice();
            }
            lastDeviceAmplitude = 0;
        }
        if (lastControllerLow != 0 || lastControllerHigh != 0) {
            outputSink.clearControllerRumble();
            lastControllerLow = 0;
            lastControllerHigh = 0;
        }
    }

    private void ensureWorkerStartedLocked() {
        if (!spawnWorker || (worker != null && worker.isAlive())) {
            return;
        }
        final Thread t = new Thread(this::runLoop, "AudioHaptics");
        t.setDaemon(true);
        worker = t;
        t.start();
    }

    private Thread detachWorkerLocked() {
        Thread current = worker;
        worker = null;
        if (current != null) {
            LockSupport.unpark(current);
        }
        return current;
    }

    private void cancelOutputsLocked() {
        emptyTicks = 0;
        if (!outputSink.isDeviceHostRumbleActive()) {
            outputSink.cancelDevice();
        }
        lastDeviceAmplitude = 0;
        outputSink.clearControllerRumble();
        lastControllerLow = 0;
        lastControllerHigh = 0;
    }

    private void runLoop() {
        final int[] out = new int[6];
        while (true) {
            Thread self = Thread.currentThread();
            synchronized (lock) {
                if (stopped || paused || !config.enabled || worker != self) {
                    break;
                }
            }
            stepOnce(out);
            LockSupport.parkNanos(TICK_NANOS);
        }
    }

    private static void joinQuietly(Thread t) {
        if (t == null || t == Thread.currentThread()) {
            return;
        }
        try {
            t.join(JOIN_TIMEOUT_MS);
        } catch (InterruptedException e) {
            Thread.currentThread().interrupt();
        }
    }

    /** Production Android vibrator + ControllerHandler motor sink. */
    private static final class AndroidOutputSink implements OutputSink {
        private final Vibrator vibrator;
        private final ControllerHandler controllerHandler;

        AndroidOutputSink(Context context, ControllerHandler controllerHandler) {
            this.controllerHandler = controllerHandler;
            Vibrator v = null;
            if (context != null) {
                if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.S) {
                    VibratorManager vm = (VibratorManager) context.getSystemService(Context.VIBRATOR_MANAGER_SERVICE);
                    if (vm != null) {
                        v = vm.getDefaultVibrator();
                    }
                } else {
                    v = (Vibrator) context.getSystemService(Context.VIBRATOR_SERVICE);
                }
            }
            this.vibrator = (v != null && v.hasVibrator()) ? v : null;
        }

        @Override
        public boolean hasDeviceVibrator() {
            return vibrator != null;
        }

        @Override
        public boolean isDeviceHostRumbleActive() {
            return controllerHandler != null && controllerHandler.isDeviceHostRumbleActive();
        }

        private volatile int lastSustainedAmplitude = -1;
        private volatile long lastVibrateMs = 0L;
        private Object cachedVibrationAttrs;
        private AudioAttributes cachedAudioAttrs;

        @Override
        public void vibrateDevice(int amplitude, boolean transientPulse, int transientDurationMs) {
            if (vibrator == null || amplitude <= 0) {
                return;
            }
            int clamped = Math.min(255, amplitude);
            long nowMs = android.os.SystemClock.uptimeMillis();
            if (!transientPulse
                    && lastSustainedAmplitude > 0
                    && Math.abs(clamped - lastSustainedAmplitude) <= 4
                    && nowMs - lastVibrateMs < SUSTAINED_PULSE_MS / 2) {
                return;
            }
            lastSustainedAmplitude = transientPulse ? -1 : clamped;
            lastVibrateMs = nowMs;
            long durationMs = transientPulse ? Math.max(20L, transientDurationMs) : SUSTAINED_PULSE_MS;
            if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.O) {
                if (vibrator.hasAmplitudeControl()) {
                    VibrationEffect effect = VibrationEffect.createOneShot(durationMs, clamped);
                    vibrateEffect(effect);
                    return;
                }
                // Amplitude control absent: emulate intensity via short PWM duty cycle.
                long onMs = Math.max(8L, Math.round(durationMs * (clamped / 255.0)));
                long offMs = Math.max(4L, durationMs - onMs);
                vibrateEffect(VibrationEffect.createWaveform(new long[]{0L, onMs, offMs}, -1));
                return;
            }
            // Pre-Oreo fallback
            if (cachedAudioAttrs == null) {
                cachedAudioAttrs = new AudioAttributes.Builder()
                        .setUsage(AudioAttributes.USAGE_GAME)
                        .build();
            }
            vibrator.vibrate(durationMs, cachedAudioAttrs);
        }

        @android.annotation.TargetApi(Build.VERSION_CODES.O)
        @SuppressWarnings("deprecation")
        private void vibrateEffect(VibrationEffect effect) {
            if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.TIRAMISU) {
                if (cachedVibrationAttrs == null) {
                    cachedVibrationAttrs = new VibrationAttributes.Builder()
                            .setUsage(VibrationAttributes.USAGE_MEDIA)
                            .build();
                }
                vibrator.vibrate(effect, (VibrationAttributes) cachedVibrationAttrs);
            } else {
                if (cachedAudioAttrs == null) {
                    cachedAudioAttrs = new AudioAttributes.Builder()
                            .setUsage(AudioAttributes.USAGE_GAME)
                            .build();
                }
                vibrator.vibrate(effect, cachedAudioAttrs);
            }
        }

        @Override
        public void cancelDevice() {
            lastSustainedAmplitude = -1;
            if (vibrator != null) {
                vibrator.cancel();
            }
        }

        @Override
        public void submitControllerRumble(short low, short high) {
            if (controllerHandler != null) {
                controllerHandler.submitAudioHapticsRumble(low, high);
            }
        }

        @Override
        public void clearControllerRumble() {
            if (controllerHandler != null) {
                controllerHandler.clearAudioHapticsRumble();
            }
        }
    }
}
