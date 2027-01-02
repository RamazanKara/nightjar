package com.limelight.ui;

import static org.junit.Assert.assertEquals;
import static org.junit.Assert.assertFalse;
import static org.junit.Assert.assertNotNull;
import static org.junit.Assert.assertNull;
import static org.junit.Assert.assertTrue;

import android.app.Activity;
import android.app.Application;
import android.content.Context;
import android.content.ContextWrapper;
import android.media.AudioAttributes;
import android.media.AudioManager;
import android.preference.PreferenceManager;

import com.limelight.R;
import com.limelight.preferences.PreferenceConfiguration;

import org.junit.After;
import org.junit.Before;
import org.junit.Test;
import org.junit.runner.RunWith;
import org.robolectric.Robolectric;
import org.robolectric.RobolectricTestRunner;
import org.robolectric.RuntimeEnvironment;
import org.robolectric.Shadows;
import org.robolectric.android.controller.ActivityController;
import org.robolectric.annotation.Config;

import java.util.ArrayList;
import java.util.HashSet;
import java.util.List;
import java.util.Set;
import java.util.concurrent.CountDownLatch;
import java.util.concurrent.TimeUnit;
import java.util.concurrent.atomic.AtomicReference;

/** Verifies the Calm sounds through the SoundPool seam, stream silence, calls, settings and lifecycle. */
@RunWith(RobolectricTestRunner.class)
@Config(sdk = 34)
public class UiSoundscapeTest {
    private static final class StreamScreen extends ContextWrapper implements StreamWindow {
        StreamScreen(Context base) { super(base); }
        @Override public boolean usesFullDisplayForVideo() { return true; }
        @Override public boolean isWindowedStream() { return false; }
    }

    /** Minimal StreamWindow Activity to verify lifecycle preload skips stream screens. */
    public static class TestStreamActivity extends Activity implements StreamWindow {
        @Override public boolean usesFullDisplayForVideo() { return true; }
        @Override public boolean isWindowedStream() { return false; }
    }

    private final SoundPoolProbe.Factory pools = new SoundPoolProbe.Factory();
    private Application app;

    @Before
    public void setUp() {
        app = RuntimeEnvironment.getApplication();
        PreferenceManager.getDefaultSharedPreferences(app).edit().clear().commit();
        UiSoundscape.resetForTest();
        UiSoundscape.setPoolFactoryForTest(pools);
    }

    @After
    public void tearDown() {
        UiSoundscape.resetForTest();
        Haptics.resetForTests();
        PreferenceManager.getDefaultSharedPreferences(app).edit().clear().apply();
    }

    private SoundPoolProbe load() {
        UiSoundscape.preload(app);
        UiSoundscape.flushForTest();
        return pools.only();
    }

    @Test
    public void preloadLoadsEveryCalmFileOnceWithStreamHeadroom() {
        UiSoundscape.preload(app);
        UiSoundscape.flushForTest();
        SoundPoolProbe pool = pools.only();
        assertEquals("SoundPool keeps spare internal drain slots above the software cap",
                UiSoundscape.POOL_MAX_STREAMS, pool.maxStreams);
        assertTrue(pool.maxStreams > UiSoundscape.MAX_VOICES);
        assertEquals(10, pool.loadCount());
        Set<Integer> expected = new HashSet<>(java.util.Arrays.asList(
                R.raw.calm_focus_1, R.raw.calm_focus_2, R.raw.calm_focus_3, R.raw.calm_focus_4,
                R.raw.calm_back, R.raw.calm_confirm, R.raw.calm_launch, R.raw.calm_reject,
                R.raw.calm_snap, R.raw.calm_toggle));
        assertEquals(expected, new HashSet<>(pool.loadedResources()));
        UiSoundscape.preload(app);
        UiSoundscape.flushForTest();
        assertEquals(1, pools.created.size());
        assertEquals(10, pool.loadCount());
    }

    @Test
    public void wavDurationParsesAllCalmDurationsWithoutFallback() {
        long focusMs = UiSoundscape.wavDurationMs(app, R.raw.calm_focus_1);
        long launchMs = UiSoundscape.wavDurationMs(app, R.raw.calm_launch);
        assertTrue("focus.wav should parse near 48 ms, got " + focusMs, focusMs >= 47 && focusMs <= 49);
        assertTrue("launch.wav should parse near 808 ms, got " + launchMs, launchMs >= 807 && launchMs <= 810);
        for (Haptics.Event event : Haptics.Event.values()) {
            long duration = UiSoundscape.wavDurationMs(app, UiSoundscape.resIdFor(event));
            assertTrue(event + " duration parsed: " + duration, duration > 0 && duration < 1000);
        }
    }

    @Test
    public void twoQuickSoundsBothGetAVoice() {
        SoundPoolProbe pool = load();
        UiSoundscape.play(app, Haptics.Event.FOCUS_TICK);
        UiSoundscape.play(app, Haptics.Event.CONFIRM);
        UiSoundscape.flushForTest();
        List<SoundPoolProbe.Played> plays = pool.plays();
        assertEquals(2, plays.size());
        assertEquals(Haptics.Event.FOCUS_TICK, plays.get(0).event);
        assertEquals(Haptics.Event.CONFIRM, plays.get(1).event);
        assertTrue(plays.get(0).streamId > 0);
        assertTrue(plays.get(1).streamId > 0);
        assertFalse(plays.get(0).streamId == plays.get(1).streamId);
        assertEquals("each sound plays at its own level", 1.0f, plays.get(1).left, 0.0001f);
        assertEquals(1.0f, plays.get(1).right, 0.0001f);
        assertEquals(1.0f, plays.get(1).rate, 0.0001f);
    }

    @Test
    public void explicitFacetStillLoadsTheOriginalSeven() {
        UiSoundscape.chooseSet("facet");
        SoundPoolProbe pool = load();
        assertEquals(7, pool.loadCount());
        assertTrue(pool.loadedResources().contains(R.raw.focus));
    }

    @Test
    public void focusPlaysInTurnAtFourRatesAndLevels() {
        SoundPoolProbe pool = load();
        for (int i = 0; i < 8; i++) {
            UiSoundscape.play(app, Haptics.Event.FOCUS_TICK);
            assertTrue(pool.awaitPlays(i + 1, 3000));
        }
        UiSoundscape.flushForTest();
        assertTrue(pool.awaitPlays(8, 3000));
        List<SoundPoolProbe.Played> plays = pool.plays();
        assertEquals(8, plays.size());
        float[] rates = {1.0f, 0.985f, 1.012f, 0.993f};
        float[] db = {0f, -1.0f, -0.4f, -1.4f};
        for (int i = 0; i < plays.size(); i++) {
            SoundPoolProbe.Played played = plays.get(i);
            assertEquals(Haptics.Event.FOCUS_TICK, played.event);
            assertEquals("recording " + i, i % 4 == 0 ? 1 : 7 + i % 4, played.soundId);
            assertEquals("rate " + i, rates[i % 4], played.rate, 0.0001f);
            float gain = (float) Math.pow(10.0, db[i % 4] / 20.0);
            assertEquals("left " + i, gain, played.left, 0.0001f);
            assertEquals("right " + i, gain, played.right, 0.0001f);
        }
    }

    @Test
    public void heldDirectionDoesNotQueueOldFocusMoves() {
        SoundPoolProbe pool = load();
        CountDownLatch barrier = new CountDownLatch(1);
        UiSoundscape.runOnSoundThreadForTest(() -> {
            try {
                barrier.await(3, TimeUnit.SECONDS);
            } catch (InterruptedException e) {
                Thread.currentThread().interrupt();
            }
        });
        try {
            for (int i = 0; i < 50; i++) UiSoundscape.play(app, Haptics.Event.FOCUS_TICK);
        } finally {
            barrier.countDown();
        }
        UiSoundscape.flushForTest();
        assertEquals(1, pool.plays().size());
    }

    @Test
    public void aPressBeforeLoadingFinishesIsSilentAndNotLate() {
        pools.autoComplete = false;
        UiSoundscape.preload(app);
        UiSoundscape.flushForTest();
        SoundPoolProbe pool = pools.only();
        assertEquals(10, pool.loadCount());

        UiSoundscape.play(app, Haptics.Event.CONFIRM);
        UiSoundscape.flushForTest();
        assertTrue("a press during loading stays silent", pool.plays().isEmpty());

        pool.completeAllLoads();
        UiSoundscape.flushForTest();
        assertTrue("the missed press is not played late", pool.plays().isEmpty());

        UiSoundscape.play(app, Haptics.Event.CONFIRM);
        UiSoundscape.flushForTest();
        assertEquals(1, pool.plays().size());
        assertEquals(Haptics.Event.CONFIRM, pool.plays().get(0).event);
    }

    @Test
    public void settingOffMeansNothingLoadsOrPlays() {
        PreferenceManager.getDefaultSharedPreferences(app).edit()
                .putBoolean(PreferenceConfiguration.UI_SOUNDS_PREF_STRING, false).commit();
        assertFalse(UiSoundscape.shouldPlay(app));
        UiSoundscape.preload(app);
        UiSoundscape.play(app, Haptics.Event.CONFIRM);
        UiSoundscape.flushForTest();
        assertTrue("no pool is created while sounds are off", pools.created.isEmpty());
    }

    @Test
    public void aDeviceSetToSilentStaysSilentAndOneSetToVibrateDoesNot() {
        AudioManager audio = (AudioManager) app.getSystemService(Context.AUDIO_SERVICE);
        audio.setRingerMode(AudioManager.RINGER_MODE_SILENT);
        assertFalse(UiSoundscape.shouldPlay(app));
        audio.setRingerMode(AudioManager.RINGER_MODE_VIBRATE);
        assertTrue(UiSoundscape.shouldPlay(app));
    }

    @Test
    public void gameClicksKeepPlayingAndOnlyMediaMutesThem() {
        SoundPoolProbe pool = load();
        AudioManager audio = (AudioManager) app.getSystemService(Context.AUDIO_SERVICE);
        AudioAttributes click = UiSoundscape.attributes();
        assertEquals(AudioAttributes.USAGE_GAME, click.getUsage());
        Shadows.shadowOf(audio).setIsMusicActive(true);
        Shadows.shadowOf(audio).setActivePlaybackConfigurationsFor(java.util.Collections.singletonList(click));
        tenFocusMoves(pool);
        AudioAttributes media = new AudioAttributes.Builder().setUsage(AudioAttributes.USAGE_MEDIA).build();
        Shadows.shadowOf(audio).setActivePlaybackConfigurationsFor(java.util.Arrays.asList(click, media));
        advanceAndPlay(1000);
        assertFalse("media must suppress even a delayed voice", pool.awaitPlays(11, 150));
        assertEquals(10, pool.plays().size());
        Shadows.shadowOf(audio).setActivePlaybackConfigurationsFor(java.util.Collections.singletonList(click));
        advanceAndPlay(1000);
        assertTrue("allow the sound thread to fade a full voice pool", pool.awaitPlays(11, 3000));
        assertEquals(11, pool.plays().size());
    }

    @Test
    @Config(sdk = 25)
    public void legacyMusicCheckWaitsForASecondWithoutOurOwnClicks() {
        SoundPoolProbe pool = load();
        AudioManager audio = (AudioManager) app.getSystemService(Context.AUDIO_SERVICE);
        assertTrue(UiSoundscape.shouldPlay(app));
        Shadows.shadowOf(audio).setIsMusicActive(true);
        tenFocusMoves(pool);
        advanceAndPlay(1000);
        assertFalse("media must suppress even a delayed voice", pool.awaitPlays(11, 150));
        assertEquals(10, pool.plays().size());
        Shadows.shadowOf(audio).setIsMusicActive(false);
        advanceAndPlay(900);
        assertEquals(10, pool.plays().size());
        advanceAndPlay(100);
        assertTrue("allow the sound thread to fade a full voice pool", pool.awaitPlays(11, 3000));
        assertEquals(11, pool.plays().size());
    }

    private void tenFocusMoves(SoundPoolProbe pool) {
        for (int i = 1; i <= 10; i++) {
            advanceAndPlay(100);
            assertTrue(pool.awaitPlays(i, 3000));
            // Let playOne() finish recording nextMusicCheck before the clock advances again.
            UiSoundscape.flushForTest();
            assertEquals(i, pool.plays().size());
        }
    }

    private void advanceAndPlay(int milliseconds) {
        org.robolectric.shadows.ShadowSystemClock.advanceBy(java.time.Duration.ofMillis(milliseconds));
        UiSoundscape.play(app, Haptics.Event.FOCUS_TICK);
        UiSoundscape.flushForTest();
    }

    @Test
    public void noInterfaceSoundsDuringACall() {
        AudioManager audio = (AudioManager) app.getSystemService(Context.AUDIO_SERVICE);
        audio.setRingerMode(AudioManager.RINGER_MODE_NORMAL);
        audio.setMode(AudioManager.MODE_IN_CALL);
        assertFalse(UiSoundscape.shouldPlay(app));
        audio.setMode(AudioManager.MODE_IN_COMMUNICATION);
        assertFalse(UiSoundscape.shouldPlay(app));
        audio.setMode(AudioManager.MODE_NORMAL);
        assertTrue(UiSoundscape.shouldPlay(app));
    }

    @Test
    public void chimesFollowTheMediaVolumeWithoutRequestingFocus() {
        AudioManager audio = (AudioManager) app.getSystemService(Context.AUDIO_SERVICE);
        assertEquals(AudioManager.STREAM_MUSIC, UiSoundscape.attributes().getVolumeControlStream());
        SoundPoolProbe pool = load();
        UiSoundscape.play(app, Haptics.Event.CONFIRM);
        UiSoundscape.flushForTest();
        assertEquals(1, pool.plays().size());
        assertNull("interface sounds never request audio focus",
                Shadows.shadowOf(audio).getLastAudioFocusRequest());
    }

    @Test
    public void silentDuringStreamAndRespectsOptOutPreference() {
        assertTrue("default preference enables UI sounds", UiSoundscape.shouldPlay(app));
        assertFalse("stream on screen hard-gates UI sounds to silent", UiSoundscape.shouldPlay(new StreamScreen(app)));

        PreferenceManager.getDefaultSharedPreferences(app)
                .edit().putBoolean(PreferenceConfiguration.UI_SOUNDS_PREF_STRING, false).apply();
        assertFalse("opt-out disables UI sounds", UiSoundscape.shouldPlay(app));
    }

    @Test
    public void robolectricEnvironmentSafelyNoOpsPlayback() {
        UiSoundscape.resetForTest();
        assertTrue(UiSoundscape.isTestEnvironment());
        UiSoundscape.play(app, Haptics.Event.CONFIRM);
        UiSoundscape.flushForTest();
        assertTrue(pools.created.isEmpty());
    }

    @Test
    public void ifAudioCannotOpenLoadOrPlayItStaysSilentWithoutRetrying() {
        final int[] creates = {0};
        UiSoundscape.setPoolFactoryForTest(maxStreams -> {
            creates[0]++;
            throw new IllegalStateException("audio device unavailable");
        });
        UiSoundscape.play(app, Haptics.Event.CONFIRM);
        UiSoundscape.flushForTest();
        UiSoundscape.play(app, Haptics.Event.BACK);
        UiSoundscape.preload(app);
        UiSoundscape.flushForTest();
        assertEquals("no repeated tries after opening failed", 1, creates[0]);

        // load() returning 0 fails permanently without retry.
        UiSoundscape.resetForTest();
        SoundPoolProbe.Factory failLoad = new SoundPoolProbe.Factory();
        failLoad.failLoad = true;
        UiSoundscape.setPoolFactoryForTest(failLoad);
        UiSoundscape.preload(app);
        UiSoundscape.flushForTest();
        UiSoundscape.play(app, Haptics.Event.CONFIRM);
        UiSoundscape.flushForTest();
        assertEquals(1, failLoad.created.size());
        assertEquals(1, failLoad.only().releases());

        // onLoadComplete with non-zero status fails permanently without retry.
        UiSoundscape.resetForTest();
        SoundPoolProbe.Factory badStatus = new SoundPoolProbe.Factory();
        badStatus.loadStatus = -1;
        UiSoundscape.setPoolFactoryForTest(badStatus);
        UiSoundscape.preload(app);
        UiSoundscape.flushForTest();
        UiSoundscape.play(app, Haptics.Event.CONFIRM);
        UiSoundscape.flushForTest();
        assertEquals(1, badStatus.created.size());
        assertEquals(1, badStatus.only().releases());

        // play() returning 0 fails permanently without retry.
        UiSoundscape.resetForTest();
        SoundPoolProbe.Factory failPlay = new SoundPoolProbe.Factory();
        failPlay.failPlay = true;
        UiSoundscape.setPoolFactoryForTest(failPlay);
        UiSoundscape.preload(app);
        UiSoundscape.flushForTest();
        UiSoundscape.play(app, Haptics.Event.CONFIRM);
        UiSoundscape.flushForTest();
        UiSoundscape.play(app, Haptics.Event.BACK);
        UiSoundscape.flushForTest();
        assertEquals(1, failPlay.created.size());
        assertEquals(1, failPlay.only().releases());
    }

    @Test
    public void suspendForStreamStopsNonLaunchVoicesAndReleasesWhenNoLaunchIsRunning() {
        SoundPoolProbe pool = load();
        UiSoundscape.play(app, Haptics.Event.CONFIRM);
        UiSoundscape.flushForTest();
        assertEquals(1, pool.plays().size());
        int stream = pool.plays().get(0).streamId;

        Object owner = new Object();
        UiSoundscape.suspendForStream(owner);
        UiSoundscape.flushForTest();
        assertTrue(UiSoundscape.isStreamSuspended());
        assertFalse("suspended stream hard-gates playback", UiSoundscape.shouldPlay(app));
        assertTrue("suspending leaves no active voice", pool.activeStreams().isEmpty());
        assertEquals(1, pool.stopCount(stream));
        assertEquals(1, pool.releases());

        UiSoundscape.play(app, Haptics.Event.BACK);
        UiSoundscape.flushForTest();
        assertEquals("events during active stream are dropped", 1, pool.plays().size());

        UiSoundscape.resumeAfterStream(owner);
        assertFalse(UiSoundscape.isStreamSuspended());
        assertTrue("resuming after stream restores playback", UiSoundscape.shouldPlay(app));
    }

    @Test
    public void resumeAfterStreamPreloadsFreshPoolSoFirstUiSoundPlaysWithAsyncLoad() throws Exception {
        pools.autoComplete = false;
        UiSoundscape.preload(app);
        UiSoundscape.flushForTest();
        SoundPoolProbe first = pools.only();
        first.completeAllLoads();
        UiSoundscape.flushForTest();

        Object owner = new Object();
        // Hold SOUND thread while suspend + resume execute back-to-back, proving poolReleasing does not drop reload.
        CountDownLatch releaseBarrier = new CountDownLatch(1);
        CountDownLatch inBarrier = new CountDownLatch(1);
        UiSoundscape.runOnSoundThreadForTest(() -> {
            inBarrier.countDown();
            try {
                releaseBarrier.await(3, TimeUnit.SECONDS);
            } catch (InterruptedException e) {
                Thread.currentThread().interrupt();
            }
        });
        assertTrue(inBarrier.await(3, TimeUnit.SECONDS));

        UiSoundscape.suspendForStream(owner);
        UiSoundscape.releaseForStream(owner);
        UiSoundscape.resumeAfterStream(owner);
        releaseBarrier.countDown();
        UiSoundscape.flushForTest();

        assertEquals("first SoundPool was released", 1, first.releases());
        assertEquals("resumeAfterStream preloaded a fresh SoundPool", 2, pools.created.size());
        SoundPoolProbe reloaded = pools.latest();
        assertEquals(10, reloaded.loadCount());
        // Simulate real Android delivering onLoadComplete off the SOUND thread.
        reloaded.completeAllLoads();
        UiSoundscape.flushForTest();

        UiSoundscape.play(app, Haptics.Event.CONFIRM);
        UiSoundscape.flushForTest();
        assertEquals("first press after returning from a stream is heard", 1, reloaded.plays().size());
        assertEquals(Haptics.Event.CONFIRM, reloaded.plays().get(0).event);
    }

    @Test
    public void suspendDuringInFlightPoolCreationNeverLeaksSoundPool() throws Exception {
        CountDownLatch creating = new CountDownLatch(1);
        CountDownLatch allowReturn = new CountDownLatch(1);
        AtomicReference<SoundPoolProbe> createdRef = new AtomicReference<>();
        UiSoundscape.setPoolFactoryForTest(maxStreams -> {
            SoundPoolProbe probe = new SoundPoolProbe(maxStreams, true, 0, false, false);
            createdRef.set(probe);
            creating.countDown();
            try {
                allowReturn.await(3, TimeUnit.SECONDS);
            } catch (InterruptedException e) {
                Thread.currentThread().interrupt();
            }
            return probe;
        });

        UiSoundscape.preload(app);
        assertTrue(creating.await(3, TimeUnit.SECONDS));
        Object owner = new Object();
        UiSoundscape.suspendForStream(owner);
        allowReturn.countDown();
        UiSoundscape.flushForTest();

        SoundPoolProbe probe = createdRef.get();
        assertNotNull(probe);
        assertEquals("pool created during suspend is released immediately without leaking", 1, probe.releases());
        assertEquals("no WAVs are loaded into an already-suspended pool", 0, probe.loadCount());
        UiSoundscape.resumeAfterStream(owner);
    }

    @Test
    public void installSkipsSecondaryProcessesBackgroundWakesAndStreamActivities() {
        // Secondary stream-only process (:screen2, :split1, :split2): never preloads.
        UiSoundscape.setMainProcessForTest(false);
        UiSoundscape.install(app);
        try (ActivityController<Activity> secondary = Robolectric.buildActivity(Activity.class).setup()) {
            UiSoundscape.flushForTest();
            assertTrue("secondary processes never preload SoundPool", pools.created.isEmpty());
        }

        // Main process: install alone (background wake) does not preload; StreamWindow does not preload.
        UiSoundscape.resetForTest();
        UiSoundscape.setPoolFactoryForTest(pools);
        UiSoundscape.setMainProcessForTest(true);
        UiSoundscape.install(app);
        UiSoundscape.flushForTest();
        assertTrue("background process wake does not preload SoundPool", pools.created.isEmpty());

        try (ActivityController<TestStreamActivity> stream =
                     Robolectric.buildActivity(TestStreamActivity.class).setup()) {
            UiSoundscape.flushForTest();
            assertTrue("stream activity does not preload SoundPool", pools.created.isEmpty());
        }

        // First non-stream UI Activity preloads; returning from a stream while backgrounded stays idle until UI returns.
        try (ActivityController<Activity> launcher = Robolectric.buildActivity(Activity.class).create().start().resume()) {
            UiSoundscape.flushForTest();
            assertEquals("first launcher screen preloads SoundPool", 1, pools.created.size());

            Object streamOwner = new Object();
            UiSoundscape.suspendForStream(streamOwner);
            launcher.pause().stop();
            UiSoundscape.flushForTest();
            assertEquals(1, pools.only().releases());

            // Stream ends while Nightjar is backgrounded (launcher stopped): do not allocate SoundPool in background.
            UiSoundscape.resumeAfterStream(streamOwner);
            UiSoundscape.flushForTest();
            assertEquals("no background SoundPool allocation when launcher is stopped", 1, pools.created.size());

            // Returning to launcher preloads again.
            launcher.start().resume();
            UiSoundscape.flushForTest();
            assertEquals("returning to launcher preloads fresh SoundPool", 2, pools.created.size());
        }
    }

    @Test
    public void lastPageReleasesAndFirstPressSurvivesForegroundReload() {
        UiSoundscape.setMainProcessForTest(true);
        UiSoundscape.install(app);
        try (ActivityController<Activity> page = Robolectric.buildActivity(Activity.class).setup()) {
            UiSoundscape.flushForTest();
            page.pause().stop();
            UiSoundscape.flushForTest();
            assertEquals(1, pools.only().releases());
            pools.autoComplete = false;
            page.start().resume();
            UiSoundscape.play(app, Haptics.Event.FOCUS_TICK);
            UiSoundscape.flushForTest();
            assertEquals(2, pools.created.size());
            pools.latest().completeAllLoads();
            UiSoundscape.flushForTest();
            assertEquals(1, pools.latest().plays().size());
            assertEquals(Haptics.Event.FOCUS_TICK, pools.latest().plays().get(0).event);
        }
    }

    @Test
    public void overlappingStreamInstancesStayMutedUntilAllFinish() {
        Object oldGame = new Object();
        Object newGame = new Object();
        UiSoundscape.suspendForStream(oldGame);
        UiSoundscape.suspendForStream(newGame);
        assertTrue(UiSoundscape.isStreamSuspended());

        UiSoundscape.resumeAfterStream(oldGame);
        assertTrue(UiSoundscape.isStreamSuspended());
        assertFalse(UiSoundscape.shouldPlay(app));

        UiSoundscape.resumeAfterStream(oldGame);
        assertTrue(UiSoundscape.isStreamSuspended());

        UiSoundscape.resumeAfterStream(newGame);
        assertFalse(UiSoundscape.isStreamSuspended());
        assertTrue(UiSoundscape.shouldPlay(app));
    }

    @Test
    public void voiceStealingFadesTheOldestInsteadOfCuttingIt() {
        SoundPoolProbe pool = load();
        List<Haptics.Event> events = new ArrayList<>();
        events.add(Haptics.Event.CONFIRM);
        events.add(Haptics.Event.BACK);
        events.add(Haptics.Event.TOGGLE);
        events.add(Haptics.Event.REJECT);
        events.add(Haptics.Event.SNAP_GRID);
        events.add(Haptics.Event.CONFIRM);
        for (Haptics.Event event : events) UiSoundscape.play(app, event);
        UiSoundscape.flushForTest();
        assertEquals(6, pool.plays().size());
        int oldest = pool.plays().get(0).streamId;

        UiSoundscape.play(app, Haptics.Event.BACK);
        assertTrue("the seventh sound waits for the oldest voice's fade",
                pool.awaitPlays(7, 3000));
        assertEquals(7, pool.plays().size());
        assertTrue("never more than six voices active", pool.maxActive() <= 6);
        assertEquals("the oldest voice was stopped", 1, pool.stopCount(oldest));
        List<SoundPoolProbe.Volume> fade = pool.volumesFor(oldest);
        assertTrue("the oldest voice fades in steps", fade.size() >= 3);
        float previous = Float.MAX_VALUE;
        for (SoundPoolProbe.Volume change : fade) {
            assertTrue("volume falls steadily", change.left <= previous + 0.0001f);
            assertEquals(change.left, change.right, 0.0001f);
            previous = change.left;
        }
        assertTrue("fades down to silence before stopping", previous <= 0.01f);
        assertTrue("fade starts from the voice's full level", fade.get(0).left > 0.5f);
        SoundPoolProbe.Stopped stop = null;
        for (SoundPoolProbe.Stopped candidate : pool.stops()) {
            if (candidate.streamId == oldest) stop = candidate;
        }
        assertNotNull(stop);
        assertTrue("the new sound starts after the oldest fades out",
                pool.plays().get(6).atNs >= stop.atNs);
        long fadeMs = (stop.atNs - fade.get(0).atNs) / 1_000_000L;
        assertTrue("the fade takes about 10 ms, not an instant cut: " + fadeMs, fadeMs >= 4);
    }

    @Test
    public void launchSurvivesTheStreamScreenAndReleasesSynchronouslyBeforeStreamAudio() {
        SoundPoolProbe pool = load();
        UiSoundscape.play(app, Haptics.Event.CONFIRM);
        UiSoundscape.play(app, Haptics.Event.LAUNCH_START);
        UiSoundscape.flushForTest();
        assertEquals(2, pool.plays().size());
        int confirmStream = pool.plays().get(0).streamId;
        int launchStream = pool.plays().get(1).streamId;

        Object owner = new Object();
        UiSoundscape.suspendForStream(owner);
        UiSoundscape.flushForTest();
        assertEquals("non-launch voice stops immediately on suspend", 1, pool.stopCount(confirmStream));
        assertTrue("the launch sound survives the stream screen opening",
                pool.activeStreams().contains(launchStream));
        assertEquals(0, pool.stopCount(launchStream));
        assertEquals(0, pool.releases());

        UiSoundscape.play(app, Haptics.Event.CONFIRM);
        UiSoundscape.flushForTest();
        assertEquals("no interface sound starts after the stream screen opens", 2, pool.plays().size());

        // Synchronous handoff: SoundPool must be stopped and released before prepareForStreamAudio returns.
        UiSoundscape.prepareForStreamAudio();
        assertEquals("SoundPool is already released when prepareForStreamAudio returns", 1, pool.releases());
        assertTrue("all voices gone before stream audio opens", pool.activeStreams().isEmpty());
        assertEquals(1, pool.stopCount(launchStream));
        UiSoundscape.resumeAfterStream(owner);
    }

    @Test
    public void aLaunchSoundThatEndsOnTheStreamScreenWaitsForOutputDrainMarginBeforeReleasing() {
        assertTrue("launch drain margin covers HDMI/Bluetooth latency",
                UiSoundscape.LAUNCH_END_MARGIN_MS >= 250);
        SoundPoolProbe pool = load();
        long startedNs = System.nanoTime();
        UiSoundscape.play(app, Haptics.Event.LAUNCH_START);
        UiSoundscape.flushForTest();
        Object owner = new Object();
        UiSoundscape.suspendForStream(owner);
        UiSoundscape.flushForTest();
        assertTrue("launch is released when it ends without stream audio", pool.awaitReleases(1, 3000));
        long elapsedMs = (System.nanoTime() - startedNs) / 1_000_000L;
        assertTrue("launch waits for full tail + drain margin instead of cutting early: " + elapsedMs,
                elapsedMs >= 850);
        assertTrue("no voice stays open on the stream screen", pool.activeStreams().isEmpty());
        UiSoundscape.resumeAfterStream(owner);
    }

    @Test
    public void releaseForStreamStopsARunningLaunchImmediatelyForActiveOwner() {
        SoundPoolProbe pool = load();
        UiSoundscape.play(app, Haptics.Event.LAUNCH_START);
        UiSoundscape.flushForTest();
        int launch = pool.plays().get(0).streamId;
        Object owner = new Object();
        UiSoundscape.suspendForStream(owner);
        UiSoundscape.flushForTest();
        UiSoundscape.releaseForStream(owner);
        UiSoundscape.flushForTest();
        assertEquals(1, pool.stopCount(launch));
        assertEquals(1, pool.releases());
        assertTrue(pool.activeStreams().isEmpty());
        UiSoundscape.play(app, Haptics.Event.CONFIRM);
        UiSoundscape.flushForTest();
        assertEquals("still silent while the stream screen is up", 1, pool.plays().size());
        UiSoundscape.resumeAfterStream(owner);
    }

    @Test
    public void delayedReleaseFromFinishedStreamOwnerNeverTearsDownReloadedPoolOrNewLaunch() throws Exception {
        SoundPoolProbe firstPool = load();
        UiSoundscape.play(app, Haptics.Event.LAUNCH_START);
        UiSoundscape.flushForTest();
        Object oldGame = new Object();
        UiSoundscape.suspendForStream(oldGame);
        UiSoundscape.flushForTest();

        // Simulate Game.onStop() calling releaseForStream + resumeAfterStream back-to-back before SOUND wakes.
        CountDownLatch barrier = new CountDownLatch(1);
        CountDownLatch entered = new CountDownLatch(1);
        UiSoundscape.runOnSoundThreadForTest(() -> {
            entered.countDown();
            try {
                barrier.await(3, TimeUnit.SECONDS);
            } catch (InterruptedException e) {
                Thread.currentThread().interrupt();
            }
        });
        assertTrue(entered.await(3, TimeUnit.SECONDS));

        UiSoundscape.releaseForStream(oldGame);
        UiSoundscape.resumeAfterStream(oldGame);
        barrier.countDown();
        UiSoundscape.flushForTest();

        assertEquals("oldGame's pool was released", 1, firstPool.releases());
        assertEquals("launcher reloaded a fresh SoundPool", 2, pools.created.size());
        SoundPoolProbe launcherPool = pools.latest();

        // Scenario A: delayed oldGame.onDestroy() calls releaseForStream(oldGame) while user is in launcher.
        UiSoundscape.releaseForStream(oldGame);
        UiSoundscape.flushForTest();
        assertEquals("delayed oldGame.onDestroy must not release launcher SoundPool", 0, launcherPool.releases());
        UiSoundscape.play(app, Haptics.Event.CONFIRM);
        UiSoundscape.flushForTest();
        assertEquals(1, launcherPool.plays().size());

        // Scenario B: user launches a second game, then delayed oldGame.onDestroy() runs.
        UiSoundscape.play(app, Haptics.Event.LAUNCH_START);
        Object newGame = new Object();
        UiSoundscape.suspendForStream(newGame);
        UiSoundscape.flushForTest();
        int newLaunchStream = launcherPool.plays().get(1).streamId;
        assertTrue(launcherPool.activeStreams().contains(newLaunchStream));

        UiSoundscape.releaseForStream(oldGame);
        UiSoundscape.flushForTest();
        assertEquals("delayed oldGame.onDestroy must not kill newGame's launch sound", 0, launcherPool.releases());
        assertTrue(launcherPool.activeStreams().contains(newLaunchStream));

        UiSoundscape.releaseForStream(newGame);
        UiSoundscape.resumeAfterStream(newGame);
        UiSoundscape.flushForTest();
        assertEquals(1, launcherPool.releases());
    }

    @Test
    public void launchQueuedRightBeforeSuspendStillPlaysUnderStartupLoad() throws Exception {
        SoundPoolProbe pool = load();
        CountDownLatch barrier = new CountDownLatch(1);
        CountDownLatch entered = new CountDownLatch(1);
        UiSoundscape.runOnSoundThreadForTest(() -> {
            entered.countDown();
            try {
                barrier.await(3, TimeUnit.SECONDS);
            } catch (InterruptedException e) {
                Thread.currentThread().interrupt();
            }
        });
        assertTrue(entered.await(3, TimeUnit.SECONDS));

        // Main thread queues CONFIRM + LAUNCH_START, then Game.onStart() calls suspendForStream before SOUND runs.
        UiSoundscape.play(app, Haptics.Event.CONFIRM);
        UiSoundscape.play(app, Haptics.Event.LAUNCH_START);
        Object owner = new Object();
        UiSoundscape.suspendForStream(owner);
        barrier.countDown();
        UiSoundscape.flushForTest();

        List<SoundPoolProbe.Played> plays = pool.plays();
        assertEquals("only LAUNCH_START plays; CONFIRM is dropped once stream is suspended", 1, plays.size());
        assertEquals(Haptics.Event.LAUNCH_START, plays.get(0).event);
        assertTrue("LAUNCH_START survives suspendNow", pool.activeStreams().contains(plays.get(0).streamId));
        assertEquals(0, pool.releases());

        UiSoundscape.releaseForStream(owner);
        UiSoundscape.resumeAfterStream(owner);
        UiSoundscape.flushForTest();
        assertEquals(1, pool.releases());
    }

    @Test
    public void prepareForStreamAudioWhileNotSuspendedLeavesLauncherPoolAlive() {
        SoundPoolProbe pool = load();
        UiSoundscape.prepareForStreamAudio();
        UiSoundscape.flushForTest();
        assertEquals(0, pool.releases());
        UiSoundscape.play(app, Haptics.Event.CONFIRM);
        UiSoundscape.flushForTest();
        assertEquals(1, pool.plays().size());
    }
}
