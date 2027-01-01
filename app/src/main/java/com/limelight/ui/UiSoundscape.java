package com.limelight.ui;

import android.app.Activity;
import android.app.Application;
import android.content.Context;
import android.media.AudioAttributes;
import android.media.AudioManager;
import android.media.AudioPlaybackConfiguration;
import android.media.SoundPool;
import android.os.Build;
import android.os.Bundle;
import android.os.SystemClock;
import android.preference.PreferenceManager;

import com.limelight.R;
import com.limelight.computers.WakeRelayHost;
import com.limelight.preferences.PreferenceConfiguration;

import java.io.IOException;
import java.io.InputStream;
import java.util.ArrayDeque;
import java.util.ArrayList;
import java.util.Arrays;
import java.util.Collections;
import java.util.HashMap;
import java.util.List;
import java.util.Map;
import java.util.Set;
import java.util.WeakHashMap;
import java.util.concurrent.Executors;
import java.util.concurrent.Future;
import java.util.concurrent.ScheduledExecutorService;
import java.util.concurrent.TimeUnit;
import java.util.concurrent.atomic.AtomicInteger;

/**
 * The interface sounds from {@code client/design/sounds}, played through one six-voice
 * {@link SoundPool} loaded in the background when a non-stream UI screen becomes active in the main
 * process. Strictly silent whenever a stream is active ({@link #suspendForStream()}), during a call
 * or in silent mode, and follows {@link PreferenceConfiguration#UI_SOUNDS_PREF_STRING} (default on).
 * A running launch sound may finish while connecting, then is stopped and released cleanly before the
 * stream opens its own audio output ({@link #prepareForStreamAudio()}).
 */
public final class UiSoundscape {
    static final int MAX_VOICES = 6;
    /** Two spare internal SoundPool slots let finished voices finish draining without hard-stealing. */
    static final int POOL_MAX_STREAMS = MAX_VOICES + 2;
    private static final int PRIORITY = 1;
    private static final long VOICE_FADE_MS = 10;
    static final long VOICE_END_MARGIN_MS = 80;
    /** Headroom for Bluetooth A2DP and HDMI TV output buffers to drain a launch tail before release. */
    static final long LAUNCH_END_MARGIN_MS = 300;
    /** Bounded ceiling for synchronous SoundPool release before opening stream audio (normally < 1 ms). */
    private static final long STREAM_AUDIO_RELEASE_WAIT_MS = 100;
    private static final int[] FOCUS_RATES = {1000, 985, 1012, 993};
    private static final float[] FOCUS_DB = {0f, -1.0f, -0.4f, -1.4f};
    private static final String SOUND_THREAD_NAME = "nightjar-ui-sound";

    /** The small part of SoundPool used here, so tests can observe every call without an audio device. */
    interface Pool {
        int load(Context context, int resId, int priority);
        void setOnLoadCompleteListener(LoadListener listener);
        int play(int soundId, float left, float right, int priority, int loop, float rate);
        void setVolume(int streamId, float left, float right);
        void stop(int streamId);
        void release();
    }

    interface LoadListener {
        void onLoadComplete(int sampleId, int status);
    }

    interface PoolFactory {
        Pool create(int maxStreams);
    }

    private static final class Voice {
        int streamId;
        Haptics.Event event;
        float gain;
        long startedAt;
        long endsAt;
        boolean fading;

        void start(int streamId, Haptics.Event event, float gain, long now, long durationMs) {
            fading = false;
            this.streamId = streamId;
            this.event = event;
            this.gain = gain;
            this.startedAt = now;
            long marginMs = event == Haptics.Event.LAUNCH_START ? LAUNCH_END_MARGIN_MS : VOICE_END_MARGIN_MS;
            this.endsAt = now + durationMs + marginMs;
        }
    }

    private static final Object POOL_LOCK = new Object();
    private static final Object DEFAULT_STREAM_OWNER = new Object();
    private static final Set<Object> ACTIVE_STREAMS = Collections.newSetFromMap(new WeakHashMap<>());
    private static final Set<Activity> STARTED_UI_ACTIVITIES = Collections.newSetFromMap(new WeakHashMap<>());
    private static final AtomicInteger ASKED = new AtomicInteger();
    private static volatile long askedAt = Long.MIN_VALUE;
    private static volatile PoolFactory poolFactoryForTest;
    private static volatile Boolean mainProcessForTest;

    // Guarded by POOL_LOCK.
    private static Pool pool;
    private static int poolGeneration;
    private static int loadRequestToken;
    private static int pendingLoadToken;
    private static boolean poolReleasing;
    private static boolean poolFailed;
    private static Context preloadContext;
    private static Context pendingFocus;
    private static boolean pendingAndroidTickCheck;
    private static boolean returningFromBackground;
    // The sound thread keeps at most the first press during a foreground reload.
    private static Haptics.Event firstPress;
    private static Context firstContext;
    private static final Runnable PLAY_FOCUS = () -> {
        Context context;
        boolean checkAndroid;
        synchronized (POOL_LOCK) {
            checkAndroid = pendingAndroidTickCheck;
            context = pendingFocus;
            pendingFocus = null;
        }
        if (context != null && (!checkAndroid || !InterfaceSounds.androidTicks(context))) {
            playNow(context, Haptics.Event.FOCUS_TICK);
        }
    };
    private static boolean lifecycleInstalled;
    private static Application installedApplication;
    private static Application.ActivityLifecycleCallbacks lifecycleCallbacks;

    // Everything below runs on SOUND threads only (the executor below and its scheduled tasks).
    private static final int EVENT_COUNT = Haptics.Event.values().length;
    private static final int SAMPLE_COUNT = EVENT_COUNT + FOCUS_RATES.length - 1;
    private static final int[] SAMPLE_IDS = new int[SAMPLE_COUNT];
    private static final boolean[] LOADED = new boolean[SAMPLE_COUNT];
    private static final long[] DURATIONS_MS = new long[SAMPLE_COUNT];
    private static final List<Voice> VOICES = new ArrayList<>(MAX_VOICES);
    private static final Voice[] SLOTS = new Voice[MAX_VOICES];
    static {
        for (int i = 0; i < SLOTS.length; i++) SLOTS[i] = new Voice();
    }
    private static final ArrayDeque<Haptics.Event> WAITING = new ArrayDeque<>();
    private static final Map<Integer, Integer> SAMPLE_SLOTS = new HashMap<>();
    private static final Map<Integer, Integer> PENDING_LOADS = new HashMap<>();
    private static long nextMusicCheck;
    private static boolean musicPlaying;
    private static int focusTurn;
    private static boolean calmLoaded;
    private static long fadeToken;
    private static Voice fadingVoice;
    private static long launchTimerToken;
    private static boolean streamSuspendedOnSoundThread;

    private static final ScheduledExecutorService SOUND = Executors.newSingleThreadScheduledExecutor(r -> {
        Thread t = new Thread(r, SOUND_THREAD_NAME);
        t.setDaemon(true);
        t.setPriority(Thread.NORM_PRIORITY);
        return t;
    });

    private UiSoundscape() { }

    /**
     * Watches non-stream UI screens in the main process so interface sounds preload when a launcher
     * screen becomes visible and reload after returning from a stream, without allocating a SoundPool
     * in stream-only processes or background wakes.
     */
    public static void install(Application application) {
        if (application == null || !isMainProcess(application)) return;
        Application.ActivityLifecycleCallbacks callbacks;
        synchronized (POOL_LOCK) {
            if (lifecycleInstalled) return;
            lifecycleInstalled = true;
            preloadContext = applicationContext(application);
            installedApplication = application;
            callbacks = new Application.ActivityLifecycleCallbacks() {
                @Override public void onActivityCreated(Activity activity, Bundle state) { }
                @Override public void onActivityStarted(Activity activity) {
                    if (activity instanceof StreamWindow) return;
                    synchronized (POOL_LOCK) {
                        STARTED_UI_ACTIVITIES.add(activity);
                    }
                    preload(activity);
                }
                @Override public void onActivityResumed(Activity activity) {
                    if (activity instanceof StreamWindow) return;
                    synchronized (POOL_LOCK) {
                        STARTED_UI_ACTIVITIES.add(activity);
                    }
                    preload(activity);
                }
                @Override public void onActivityPaused(Activity activity) { }
                @Override public void onActivityStopped(Activity activity) {
                    if (activity instanceof StreamWindow) return;
                    pageStopped(activity);
                }
                @Override public void onActivitySaveInstanceState(Activity activity, Bundle state) { }
                @Override public void onActivityDestroyed(Activity activity) {
                    if (activity instanceof StreamWindow) return;
                    pageStopped(activity);
                }
            };
            lifecycleCallbacks = callbacks;
        }
        application.registerActivityLifecycleCallbacks(callbacks);
    }

    private static void pageStopped(Activity activity) {
        synchronized (POOL_LOCK) {
            if (!STARTED_UI_ACTIVITIES.remove(activity) || !STARTED_UI_ACTIVITIES.isEmpty()) return;
            returningFromBackground = true;
            pendingLoadToken = 0;
            if (!ACTIVE_STREAMS.isEmpty() || pool == null) return;
            poolReleasing = true;
            int generation = poolGeneration;
            SOUND.execute(() -> releasePoolIfGeneration(generation));
        }
    }

    private static boolean backgrounded() {
        return lifecycleInstalled && STARTED_UI_ACTIVITIES.isEmpty();
    }

    /** Loads the sounds in the background when UI is active; off or failed stays silent without retries. */
    public static void preload(Context context) {
        if (context == null || !soundsEnabled(context)) return;
        if (isTestEnvironment() && poolFactoryForTest == null) return;
        Context app = applicationContext(context);
        final int token;
        synchronized (POOL_LOCK) {
            if (backgrounded()) return;
            preloadContext = app;
            if (!ACTIVE_STREAMS.isEmpty() || poolFailed) return;
            if (pendingLoadToken != 0) return;
            if (pool != null && !poolReleasing) return;
            token = ++loadRequestToken;
            pendingLoadToken = token;
        }
        SOUND.execute(() -> createAndLoad(app, token));
    }

    /** Hard-gates UI sounds silent while a live stream is active; a running launch sound may finish while connecting. */
    public static void suspendForStream() {
        suspendForStream(DEFAULT_STREAM_OWNER);
    }

    /**
     * Registers {@code owner} (typically a {@code Game} activity instance) as an active stream so
     * overlapping activity lifecycles cannot unmute UI sounds while another stream is active.
     */
    public static void suspendForStream(Object owner) {
        Object key = owner != null ? owner : DEFAULT_STREAM_OWNER;
        boolean firstSuspend;
        boolean hasPool;
        synchronized (POOL_LOCK) {
            firstSuspend = ACTIVE_STREAMS.isEmpty();
            ACTIVE_STREAMS.add(key);
            pendingLoadToken = 0;
            hasPool = pool != null;
        }
        if (firstSuspend || hasPool) {
            SOUND.execute(UiSoundscape::suspendNow);
        }
    }

    /** Re-enables UI sounds after the stream ends or finishes. */
    public static void resumeAfterStream() {
        resumeAfterStream(DEFAULT_STREAM_OWNER);
    }

    /** Unregisters {@code owner}; UI sounds only resume once every active stream owner has finished. */
    public static void resumeAfterStream(Object owner) {
        Object key = owner != null ? owner : DEFAULT_STREAM_OWNER;
        boolean becameUnsuspended = false;
        Context reload = null;
        synchronized (POOL_LOCK) {
            if (ACTIVE_STREAMS.remove(key) && ACTIVE_STREAMS.isEmpty()) {
                becameUnsuspended = true;
                if (preloadContext != null && (!lifecycleInstalled || !STARTED_UI_ACTIVITIES.isEmpty())) {
                    reload = preloadContext;
                }
            }
        }
        if (becameUnsuspended) {
            SOUND.execute(UiSoundscape::resumeNow);
        }
        if (reload != null) preload(reload);
    }

    /** Stops the launch tail and releases the SoundPool for {@link #DEFAULT_STREAM_OWNER}. */
    public static void releaseForStream() {
        releaseForStream(DEFAULT_STREAM_OWNER);
    }

    /**
     * Stops the launch tail and releases the SoundPool when the launch fails, is cancelled, rotates or
     * backgrounds, scoped to {@code owner} so a delayed destroy after {@link #resumeAfterStream(Object)}
     * never tears down a freshly-reloaded launcher SoundPool or a newly-launched stream's launch sound.
     */
    public static void releaseForStream(Object owner) {
        Object key = owner != null ? owner : DEFAULT_STREAM_OWNER;
        final int targetGen;
        synchronized (POOL_LOCK) {
            if (!ACTIVE_STREAMS.contains(key)) return;
            pendingLoadToken = 0;
            if (pool == null) return;
            targetGen = poolGeneration;
            poolReleasing = true;
        }
        SOUND.execute(() -> releasePoolIfGeneration(targetGen));
    }

    /**
     * Stops any running launch sound and releases the SoundPool before the stream opens its own audio
     * output (AAudio Exclusive, 5.1/7.1 Direct HDMI PCM, or AC3/E-AC3 passthrough). Only runs while a
     * stream has suspended UI sounds so Speakers-only service does not disturb launcher sounds.
     */
    public static void prepareForStreamAudio() {
        final int targetGen;
        synchronized (POOL_LOCK) {
            if (ACTIVE_STREAMS.isEmpty()) return;
            boolean wasLoading = pendingLoadToken != 0;
            pendingLoadToken = 0;
            if (pool == null && !wasLoading && !poolReleasing) return;
            targetGen = poolGeneration;
            if (pool != null) poolReleasing = true;
        }
        if (SOUND_THREAD_NAME.equals(Thread.currentThread().getName())) {
            releasePoolIfGeneration(targetGen);
            return;
        }
        Future<?> released = SOUND.submit(() -> releasePoolIfGeneration(targetGen));
        try {
            released.get(STREAM_AUDIO_RELEASE_WAIT_MS, TimeUnit.MILLISECONDS);
        } catch (InterruptedException e) {
            Thread.currentThread().interrupt();
        } catch (Exception ignored) {
            // Bounded wait: never stall stream startup if the sound thread is busy; release finishes on SOUND.
        }
    }

    /** True while UI sounds are hard-suspended by at least one active stream. */
    static boolean isStreamSuspended() {
        synchronized (POOL_LOCK) {
            return !ACTIVE_STREAMS.isEmpty();
        }
    }

    static void setMainProcessForTest(Boolean mainProcess) {
        mainProcessForTest = mainProcess;
    }

    static void runOnSoundThreadForTest(Runnable task) {
        SOUND.execute(task);
    }

    static void resetForTest() {
        Application appToUnregister;
        Application.ActivityLifecycleCallbacks callbacksToUnregister;
        askedAt = Long.MIN_VALUE;
        mainProcessForTest = null;
        synchronized (POOL_LOCK) {
            ACTIVE_STREAMS.clear();
            returningFromBackground = false;
            STARTED_UI_ACTIVITIES.clear();
            preloadContext = null;
            pendingLoadToken = 0;
            poolReleasing = false;
            poolFactoryForTest = null;
            appToUnregister = installedApplication;
            callbacksToUnregister = lifecycleCallbacks;
            installedApplication = null;
            lifecycleCallbacks = null;
            lifecycleInstalled = false;
        }
        if (appToUnregister != null && callbacksToUnregister != null) {
            appToUnregister.unregisterActivityLifecycleCallbacks(callbacksToUnregister);
        }
        SOUND.execute(() -> {
            streamSuspendedOnSoundThread = false;
            releasePool();
            samples = CALM;
            focusTurn = 0;
            nextMusicCheck = 0;
            musicPlaying = false;
            synchronized (POOL_LOCK) {
                poolFailed = false;
                pendingLoadToken = 0;
                poolReleasing = false;
            }
        });
        flushForTest();
    }

    static void setPoolFactoryForTest(PoolFactory factory) {
        SOUND.execute(UiSoundscape::releasePool);
        flushForTest();
        synchronized (POOL_LOCK) {
            poolFactoryForTest = factory;
            poolFailed = false;
            pendingLoadToken = 0;
            poolReleasing = false;
        }
    }

    /** Lets tests wait for work queued on the sound thread. */
    static void flushForTest() {
        try {
            SOUND.submit(() -> { }).get(5, TimeUnit.SECONDS);
        } catch (Exception e) {
            throw new AssertionError("sound thread did not flush", e);
        }
    }

    /** Plays the interface sound for {@code event} unless streaming, opted out, in a call or silent, or not loaded yet. */
    public static void play(Context context, Haptics.Event event) {
        play(context, event, false);
    }

    static void play(Context context, Haptics.Event event, boolean checkAndroidTick) {
        if (context == null || event == null) return;
        ASKED.incrementAndGet();
        if (event != Haptics.Event.FOCUS_TICK) askedAt = SystemClock.uptimeMillis();
        if (!canRequest(context)) return;
        if (poolFactoryForTest == null && isTestEnvironment()) return;
        synchronized (POOL_LOCK) {
            if (poolFailed) return;
            if (event == Haptics.Event.FOCUS_TICK) {
                // Activity startup preloads the bank. Never load a file on a focus move or
                // enqueue a row of old ticks while the audio thread is busy.
                if ((pool == null || poolReleasing) && pendingLoadToken == 0) return;
                if (pendingFocus != null) return;
                pendingAndroidTickCheck = checkAndroidTick;
                pendingFocus = context;
                SOUND.execute(PLAY_FOCUS);
                return;
            }
        }
        preload(context);
        SOUND.execute(() -> playNow(context, event));
    }

    static int asked() {
        return ASKED.get();
    }

    /** Whether a press or Back has had its sound in the last {@code ms} milliseconds. */
    static boolean askedWithin(long ms) {
        return askedAt != Long.MIN_VALUE && SystemClock.uptimeMillis() - askedAt < ms;
    }

    /** Local checks only. AudioManager and system sound settings are queried by SOUND. */
    static boolean canRequest(Context context) {
        synchronized (POOL_LOCK) {
            if (backgrounded() || !ACTIVE_STREAMS.isEmpty()) return false;
        }
        return context != null && !Haptics.streamOnScreen(context) && soundsEnabled(context);
    }

    static boolean shouldPlay(Context context) {
        synchronized (POOL_LOCK) {
            if (backgrounded() || !ACTIVE_STREAMS.isEmpty()) return false;
        }
        return shouldPlayAudioGates(context);
    }

    private static boolean shouldPlayAudioGates(Context context) {
        if (context == null || Haptics.streamOnScreen(context)) return false;
        try {
            if (!soundsEnabled(context)) return false;
            AudioManager audio = (AudioManager) context.getSystemService(Context.AUDIO_SERVICE);
            return audio == null || (audio.getRingerMode() != AudioManager.RINGER_MODE_SILENT
                    && audio.getMode() == AudioManager.MODE_NORMAL && !musicActive(audio));
        } catch (RuntimeException ignored) {
            return false;
        }
    }

    private static boolean musicActive(AudioManager audio) {
        long now = SystemClock.uptimeMillis();
        if (now < nextMusicCheck) return musicPlaying;
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.O) {
            // SoundPool uses USAGE_GAME, even though its volume follows STREAM_MUSIC.
            musicPlaying = false;
            for (AudioPlaybackConfiguration player : audio.getActivePlaybackConfigurations()) {
                if (player.getAudioAttributes().getUsage() == AudioAttributes.USAGE_MEDIA) {
                    musicPlaying = true;
                    break;
                }
            }
        } else {
            musicPlaying = audio.isMusicActive();
        }
        nextMusicCheck = now + 1000;
        return musicPlaying;
    }

    private static boolean isMainProcess(Context context) {
        Boolean override = mainProcessForTest;
        return override != null ? override : WakeRelayHost.isMainProcess(context);
    }

    private static boolean soundsEnabled(Context context) {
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

    /**
     * The chimes follow the media volume, like a game's own menu. Android's usage for interface sounds follows the
     * ringer instead: a phone set to vibrate would play none (nightjar#468). SoundPool never requests audio focus.
     */
    static AudioAttributes attributes() {
        return new AudioAttributes.Builder()
                .setUsage(AudioAttributes.USAGE_GAME)
                .setContentType(AudioAttributes.CONTENT_TYPE_SONIFICATION)
                .build();
    }

    // Haptics.Event order, followed by any additional focus recordings.
    private static final int[] CALM = {R.raw.calm_focus_1, R.raw.calm_confirm, R.raw.calm_back, R.raw.calm_toggle,
            R.raw.calm_snap, R.raw.calm_reject, R.raw.calm_launch,
            R.raw.calm_focus_2, R.raw.calm_focus_3, R.raw.calm_focus_4};
    private static final int[] FACET = {R.raw.focus, R.raw.confirm, R.raw.back, R.raw.toggle,
            R.raw.snap, R.raw.reject, R.raw.launch};
    private static final int[] GLASS = {R.raw.glass_focus, R.raw.glass_confirm, R.raw.glass_back, R.raw.glass_toggle,
            R.raw.glass_snap, R.raw.glass_reject, R.raw.glass_launch};
    private static final int[] WOOD = {R.raw.wood_focus, R.raw.wood_confirm, R.raw.wood_back, R.raw.wood_toggle,
            R.raw.wood_snap, R.raw.wood_reject, R.raw.wood_launch};
    private static final int[] ARCADE = {R.raw.arcade_focus, R.raw.arcade_confirm, R.raw.arcade_back, R.raw.arcade_toggle,
            R.raw.arcade_snap, R.raw.arcade_reject, R.raw.arcade_launch};
    private static volatile int[] samples = CALM;

    private static int[] samples(String name) {
        switch (name) {
            case "facet": return FACET;
            case "glass": return GLASS;
            case "wood": return WOOD;
            case "arcade": return ARCADE;
            default: return CALM;
        }
    }

    static void chooseSet(String name) {
        int[] next = samples(name);
        if (samples == next) return;
        synchronized (POOL_LOCK) {
            samples = next;
            pendingLoadToken = 0;
            if (pool == null) return;
            poolReleasing = true;
            int generation = poolGeneration;
            SOUND.execute(() -> releasePoolIfGeneration(generation));
        }
    }

    /** The raw resource for {@code event}; the files are packed once from client/design/sounds. */
    static int resIdFor(Haptics.Event event) {
        return samples[event.ordinal()];
    }

    private static Context applicationContext(Context context) {
        Context app = context.getApplicationContext();
        return app != null ? app : context;
    }

    private static Pool systemPool(int maxStreams) {
        final SoundPool soundPool = new SoundPool.Builder()
                .setMaxStreams(maxStreams)
                .setAudioAttributes(attributes())
                .build();
        return new Pool() {
            @Override public int load(Context context, int resId, int priority) {
                return soundPool.load(context, resId, priority);
            }
            @Override public void setOnLoadCompleteListener(LoadListener listener) {
                soundPool.setOnLoadCompleteListener((ignored, sampleId, status) ->
                        listener.onLoadComplete(sampleId, status));
            }
            @Override public int play(int soundId, float left, float right, int priority, int loop, float rate) {
                return soundPool.play(soundId, left, right, priority, loop, rate);
            }
            @Override public void setVolume(int streamId, float left, float right) {
                soundPool.setVolume(streamId, left, right);
            }
            @Override public void stop(int streamId) {
                soundPool.stop(streamId);
            }
            @Override public void release() {
                soundPool.release();
            }
        };
    }

    private static void createAndLoad(Context app, int token) {
        synchronized (POOL_LOCK) {
            if (token != pendingLoadToken || !ACTIVE_STREAMS.isEmpty() || poolFailed) {
                if (pendingLoadToken == token) pendingLoadToken = 0;
                return;
            }
        }
        Pool created;
        try {
            PoolFactory factory = poolFactoryForTest;
            if (factory == null && isTestEnvironment()) {
                synchronized (POOL_LOCK) {
                    if (pendingLoadToken == token) pendingLoadToken = 0;
                }
                return;
            }
            created = factory != null ? factory.create(POOL_MAX_STREAMS) : systemPool(POOL_MAX_STREAMS);
            if (created == null) throw new IllegalStateException("SoundPool unavailable");
        } catch (Throwable ignored) {
            synchronized (POOL_LOCK) {
                if (pendingLoadToken == token) pendingLoadToken = 0;
                poolFailed = true;
            }
            return;
        }
        final int generation;
        Pool replaced = null;
        synchronized (POOL_LOCK) {
            if (token != pendingLoadToken || !ACTIVE_STREAMS.isEmpty() || poolFailed) {
                if (pendingLoadToken == token) pendingLoadToken = 0;
                generation = 0;
            } else {
                replaced = pool;
                generation = ++poolGeneration;
                pool = created;
                poolReleasing = false;
                pendingLoadToken = 0;
            }
        }
        if (replaced != null) releaseQuietly(replaced);
        if (generation == 0) {
            releaseQuietly(created);
            return;
        }
        SAMPLE_SLOTS.clear();
        PENDING_LOADS.clear();
        Arrays.fill(SAMPLE_IDS, 0);
        Arrays.fill(LOADED, false);
        Arrays.fill(DURATIONS_MS, 0);
        created.setOnLoadCompleteListener((sampleId, status) -> {
            if (SOUND_THREAD_NAME.equals(Thread.currentThread().getName())) {
                handleLoadComplete(generation, sampleId, status);
            } else {
                SOUND.execute(() -> handleLoadComplete(generation, sampleId, status));
            }
        });
        int[] chosen = samples;
        calmLoaded = chosen == CALM;
        for (int slot = 0; slot < chosen.length; slot++) {
            if (!isGenerationCurrent(generation)) return;
            if (isStreamSuspended()) {
                releasePoolIfGeneration(generation);
                return;
            }
            int resId = chosen[slot];
            DURATIONS_MS[slot] = wavDurationMs(app, resId);
            int sampleId;
            try {
                sampleId = created.load(app, resId, PRIORITY);
            } catch (Throwable ignored) {
                failPool(generation);
                return;
            }
            if (!isGenerationCurrent(generation)) return;
            if (isStreamSuspended()) {
                releasePoolIfGeneration(generation);
                return;
            }
            if (sampleId == 0) {
                failPool(generation);
                return;
            }
            SAMPLE_IDS[slot] = sampleId;
            SAMPLE_SLOTS.put(sampleId, slot);
            Integer pending = PENDING_LOADS.remove(sampleId);
            if (pending != null) handleLoadComplete(generation, sampleId, pending);
        }
    }

    private static boolean isGenerationCurrent(int generation) {
        synchronized (POOL_LOCK) {
            return pool != null && poolGeneration == generation;
        }
    }

    private static Pool currentPool() {
        synchronized (POOL_LOCK) {
            return pool;
        }
    }

    private static int currentGeneration() {
        synchronized (POOL_LOCK) {
            return poolGeneration;
        }
    }

    private static void handleLoadComplete(int generation, int sampleId, int status) {
        if (!isGenerationCurrent(generation)) return;
        if (status != 0) {
            failPool(generation);
            return;
        }
        Integer slot = SAMPLE_SLOTS.get(sampleId);
        if (slot == null) {
            PENDING_LOADS.put(sampleId, status);
            return;
        }
        LOADED[slot] = true;
        if (firstPress != null && slot == sampleSlot(firstPress)) {
            Haptics.Event event = firstPress;
            Context context = firstContext;
            firstPress = null;
            firstContext = null;
            playNow(context, event);
        }
    }

    private static void failPool(int generation) {
        synchronized (POOL_LOCK) {
            if (generation != poolGeneration) return;
            poolFailed = true;
        }
        releasePoolIfGeneration(generation);
    }

    private static void playNow(Context context, Haptics.Event event) {
        boolean allowLaunchBeforeSuspend = event == Haptics.Event.LAUNCH_START && !streamSuspendedOnSoundThread;
        boolean allowed = allowLaunchBeforeSuspend ? shouldPlayAudioGates(context) : shouldPlay(context);
        if (!allowed || currentPool() == null) return;
        synchronized (POOL_LOCK) {
            if (returningFromBackground) {
                returningFromBackground = false;
                if (!LOADED[sampleSlot(event)]) {
                    firstPress = event;
                    firstContext = context;
                    return;
                }
            }
        }
        if (!LOADED[sampleSlot(event)]) return;
        // A stale focus tick behind a fading voice would play after the next key.
        if (event == Haptics.Event.FOCUS_TICK && !WAITING.isEmpty()) return;
        WAITING.addLast(event);
        pump(allowLaunchBeforeSuspend);
    }

    private static void pump(boolean allowLaunchBeforeSuspend) {
        while (!WAITING.isEmpty()) {
            boolean launchBeforeSuspend = false;
            if (isStreamSuspended()) {
                launchBeforeSuspend = allowLaunchBeforeSuspend
                        && !streamSuspendedOnSoundThread
                        && WAITING.peekFirst() == Haptics.Event.LAUNCH_START;
                if (!launchBeforeSuspend) {
                    WAITING.clear();
                    return;
                }
            }
            long now = nowMs();
            pruneFinished(now);
            if (VOICES.size() >= MAX_VOICES && launchBeforeSuspend) {
                // suspendNow is already queued right behind us and will stop non-launch voices; make room immediately.
                stopNonLaunchVoices(currentPool());
            }
            if (VOICES.size() < MAX_VOICES) {
                Haptics.Event event = WAITING.pollFirst();
                boolean failed;
                synchronized (POOL_LOCK) {
                    failed = pool == null || poolFailed;
                }
                if (!playOne(event, now) && failed) {
                    WAITING.clear();
                    return;
                }
            } else if (fadingVoice == null) {
                startVoiceFade();
                return;
            } else {
                return;
            }
        }
    }

    private static int sampleSlot(Haptics.Event event) {
        if (event == Haptics.Event.FOCUS_TICK && calmLoaded && focusTurn > 0) {
            return EVENT_COUNT + focusTurn - 1;
        }
        return event.ordinal();
    }

    private static boolean playOne(Haptics.Event event, long now) {
        int index = sampleSlot(event);
        Pool current;
        int generation;
        synchronized (POOL_LOCK) {
            current = pool;
            generation = poolGeneration;
        }
        float gain = 1.0f;
        float rate = 1.0f;
        if (event == Haptics.Event.FOCUS_TICK) {
            int turn = focusTurn;
            rate = FOCUS_RATES[turn] / 1000f;
            gain = dbToGain(FOCUS_DB[turn]);
        }
        if (current == null || !LOADED[index] || SAMPLE_IDS[index] == 0) return false;
        int streamId;
        try {
            streamId = current.play(SAMPLE_IDS[index], gain, gain, PRIORITY, 0, rate);
        } catch (Throwable ignored) {
            failPool(generation);
            return false;
        }
        if (streamId == 0) {
            failPool(generation);
            return false;
        }
        // Android 7 only sees the whole media stream. Keep the last answer
        // until our own sound has had a full second to finish.
        if (Build.VERSION.SDK_INT < Build.VERSION_CODES.O) {
            nextMusicCheck = SystemClock.uptimeMillis() + 1000;
        }
        if (event == Haptics.Event.FOCUS_TICK) focusTurn = (focusTurn + 1) % FOCUS_RATES.length;
        long durationMs = DURATIONS_MS[index] > 0 ? DURATIONS_MS[index] : 1000;
        long rateDurationMs = Math.round(durationMs / rate);
        // pump() reserves one of the six slots before calling playOne().
        for (Voice voice : SLOTS) {
            if (VOICES.contains(voice)) continue;
            voice.start(streamId, event, gain, now, rateDurationMs);
            VOICES.add(voice);
            break;
        }
        return true;
    }

    private static float dbToGain(float db) {
        return (float) Math.pow(10.0, db / 20.0);
    }

    private static void pruneFinished(long now) {
        for (int i = VOICES.size() - 1; i >= 0; i--) {
            Voice voice = VOICES.get(i);
            if (!voice.fading && now >= voice.endsAt) {
                VOICES.remove(i);
            }
        }
    }

    private static void startVoiceFade() {
        Voice oldest = null;
        for (Voice voice : VOICES) {
            if (voice.fading) continue;
            if (oldest == null || voice.startedAt < oldest.startedAt) oldest = voice;
        }
        if (oldest == null) return;
        oldest.fading = true;
        fadingVoice = oldest;
        final long token = ++fadeToken;
        final Voice voice = oldest;
        final float startGain = voice.gain;
        final int steps = 5;
        for (int step = 1; step <= steps; step++) {
            final int at = step;
            SOUND.schedule(() -> voiceFadeStep(token, voice, startGain, at, steps),
                    VOICE_FADE_MS * step / steps, TimeUnit.MILLISECONDS);
        }
    }

    private static void voiceFadeStep(long token, Voice voice, float startGain, int step, int steps) {
        Pool current = currentPool();
        int generation = currentGeneration();
        if (token != fadeToken || current == null || !VOICES.contains(voice)) return;
        float gain = startGain * (1.0f - (float) step / steps);
        try {
            current.setVolume(voice.streamId, gain, gain);
            if (step == steps) {
                current.stop(voice.streamId);
                VOICES.remove(voice);
                if (fadingVoice == voice) fadingVoice = null;
                if (isStreamSuspended()) {
                    if (!hasLaunchVoice()) releasePoolIfGeneration(generation);
                } else {
                    pump(false);
                }
            }
        } catch (Throwable ignored) {
            failPool(generation);
        }
    }

    private static boolean hasLaunchVoice() {
        for (Voice voice : VOICES) {
            if (voice.event == Haptics.Event.LAUNCH_START) return true;
        }
        return false;
    }

    private static boolean stopNonLaunchVoices(Pool current) {
        boolean hasLaunch = false;
        List<Voice> silent = new ArrayList<>();
        for (Voice voice : VOICES) {
            if (voice.event == Haptics.Event.LAUNCH_START) hasLaunch = true;
            else silent.add(voice);
        }
        for (Voice voice : silent) {
            if (voice == fadingVoice) {
                fadeToken++;
                fadingVoice = null;
            }
            if (current != null) {
                try {
                    current.setVolume(voice.streamId, 0f, 0f);
                    current.stop(voice.streamId);
                } catch (Throwable ignored) { }
            }
            VOICES.remove(voice);
        }
        return hasLaunch;
    }

    private static void suspendNow() {
        streamSuspendedOnSoundThread = true;
        if (!isStreamSuspended()) return;
        WAITING.clear();
        Pool current = currentPool();
        int generation = currentGeneration();
        if (current == null) return;
        pruneFinished(nowMs());
        boolean hasLaunch = stopNonLaunchVoices(current);
        if (!hasLaunch) {
            releasePoolIfGeneration(generation);
            return;
        }
        scheduleLaunchEndTimer(generation);
    }

    private static void resumeNow() {
        streamSuspendedOnSoundThread = false;
        launchTimerToken++;
    }

    private static void scheduleLaunchEndTimer(int generation) {
        long latest = 0;
        for (Voice voice : VOICES) {
            if (voice.event == Haptics.Event.LAUNCH_START) latest = Math.max(latest, voice.endsAt);
        }
        if (latest == 0) return;
        long delayMs = Math.max(1, latest - nowMs() + 5);
        final long token = ++launchTimerToken;
        SOUND.schedule(() -> {
            if (token != launchTimerToken || !isStreamSuspended() || !isGenerationCurrent(generation)) return;
            pruneFinished(nowMs());
            if (!hasLaunchVoice()) releasePoolIfGeneration(generation);
        }, delayMs, TimeUnit.MILLISECONDS);
    }

    private static void releasePoolIfGeneration(int targetGen) {
        Pool old;
        synchronized (POOL_LOCK) {
            if (pool == null || poolGeneration != targetGen) return;
            old = pool;
            pool = null;
            poolReleasing = false;
            poolGeneration++;
        }
        clearSoundStateAndRelease(old);
    }

    private static void releasePool() {
        Pool old;
        synchronized (POOL_LOCK) {
            old = pool;
            pool = null;
            poolReleasing = false;
            poolGeneration++;
        }
        clearSoundStateAndRelease(old);
    }

    private static void clearSoundStateAndRelease(Pool old) {
        firstPress = null;
        firstContext = null;
        fadeToken++;
        launchTimerToken++;
        fadingVoice = null;
        WAITING.clear();
        if (old != null) {
            for (Voice voice : VOICES) {
                try {
                    old.setVolume(voice.streamId, 0f, 0f);
                    old.stop(voice.streamId);
                } catch (RuntimeException ignored) { }
            }
        }
        VOICES.clear();
        SAMPLE_SLOTS.clear();
        PENDING_LOADS.clear();
        Arrays.fill(SAMPLE_IDS, 0);
        Arrays.fill(LOADED, false);
        Arrays.fill(DURATIONS_MS, 0);
        releaseQuietly(old);
    }

    private static void releaseQuietly(Pool old) {
        if (old == null) return;
        try {
            old.release();
        } catch (RuntimeException ignored) { }
    }

    private static long nowMs() {
        return System.nanoTime() / 1_000_000L;
    }

    /** Duration in milliseconds of the PCM WAV behind {@code resId}; 0 if unreadable. */
    static long wavDurationMs(Context context, int resId) {
        try (InputStream in = context.getResources().openRawResource(resId)) {
            byte[] header = new byte[12];
            if (!readInto(in, header, 12)
                    || !fourCc(header, 0, 'R', 'I', 'F', 'F')
                    || !fourCc(header, 8, 'W', 'A', 'V', 'E')) return 0;
            int byteRate = 0;
            long dataSize = 0;
            byte[] chunk = new byte[8];
            byte[] fmt = new byte[16];
            while (readInto(in, chunk, 8)) {
                long size = u32le(chunk, 4);
                if (fourCc(chunk, 0, 'f', 'm', 't', ' ')) {
                    if (size < 16 || !readInto(in, fmt, 16)) return 0;
                    byteRate = (int) u32le(fmt, 8);
                    if (!skipExact(in, size - 16 + (size & 1L))) return 0;
                } else if (fourCc(chunk, 0, 'd', 'a', 't', 'a')) {
                    dataSize = size;
                    break;
                } else {
                    if (!skipExact(in, size + (size & 1L))) return 0;
                }
            }
            if (byteRate <= 0 || dataSize <= 0) return 0;
            return Math.max(1, dataSize * 1000L / byteRate);
        } catch (Exception ignored) {
            return 0;
        }
    }

    private static boolean readInto(InputStream in, byte[] buf, int length) throws IOException {
        int read = 0;
        while (read < length) {
            int n = in.read(buf, read, length - read);
            if (n < 0) return false;
            read += n;
        }
        return true;
    }

    private static boolean skipExact(InputStream in, long bytes) throws IOException {
        long remaining = bytes;
        byte[] discard = null;
        while (remaining > 0) {
            long skipped = in.skip(remaining);
            if (skipped > 0) {
                remaining -= skipped;
                continue;
            }
            if (discard == null) discard = new byte[256];
            int n = in.read(discard, 0, (int) Math.min(discard.length, remaining));
            if (n < 0) return false;
            remaining -= n;
        }
        return true;
    }

    private static boolean fourCc(byte[] b, int offset, char c0, char c1, char c2, char c3) {
        return b[offset] == c0 && b[offset + 1] == c1 && b[offset + 2] == c2 && b[offset + 3] == c3;
    }

    private static long u32le(byte[] b, int offset) {
        return (b[offset] & 0xFFL)
                | ((b[offset + 1] & 0xFFL) << 8)
                | ((b[offset + 2] & 0xFFL) << 16)
                | ((b[offset + 3] & 0xFFL) << 24);
    }
}
