package com.limelight.ui;

import static org.junit.Assert.assertEquals;
import static org.junit.Assert.assertFalse;
import static org.junit.Assert.assertNull;
import static org.junit.Assert.assertTrue;

import android.content.Context;
import android.content.ContextWrapper;
import android.media.AudioManager;
import android.preference.PreferenceManager;

import com.limelight.preferences.PreferenceConfiguration;

import org.junit.After;
import org.junit.Test;
import org.junit.runner.RunWith;
import org.robolectric.RobolectricTestRunner;
import org.robolectric.RuntimeEnvironment;
import org.robolectric.annotation.Config;

/** Verifies synthesized UI chimes, stream-on-screen hard silence, and checkbox_ui_sounds opt-out. */
@RunWith(RobolectricTestRunner.class)
@Config(sdk = 34)
public class UiSoundscapeTest {
    private static final class StreamScreen extends ContextWrapper implements StreamWindow {
        StreamScreen(Context base) { super(base); }
        @Override public boolean usesFullDisplayForVideo() { return true; }
        @Override public boolean isWindowedStream() { return false; }
    }

    @After
    public void resetPrefs() {
        UiSoundscape.resetForTest();
        PreferenceManager.getDefaultSharedPreferences(RuntimeEnvironment.getApplication())
                .edit().clear().apply();
    }

    @Test
    public void everyEventSynthesizesBoundedSmoothPcm() {
        for (Haptics.Event event : Haptics.Event.values()) {
            short[] pcm = UiSoundscape.pcmFor(event);
            assertTrue(event + " produces non-empty PCM", pcm.length > 400);
            int peak = 0;
            for (short s : pcm) {
                peak = Math.max(peak, Math.abs((int) s));
            }
            assertTrue(event + " is audible but subtle: peak=" + peak, peak > 1500 && peak < 10_000);
            assertTrue(event + " fades cleanly to silence at tail", Math.abs((int) pcm[pcm.length - 1]) < 400);
        }
    }

    @Test
    public void chimesFollowTheMediaVolumeAndNotTheRinger() {
        assertEquals(AudioManager.STREAM_MUSIC, UiSoundscape.attributes().getVolumeControlStream());
    }

    /** nightjar#468: a new track waits for its sound and says so. Taken for a failure, no device ever played one. */
    @Test
    public void anAndroidTrackThatWaitsForItsSoundIsKept() {
        UiSoundscape.TrackHandle track = UiSoundscape.createTrack(4096);
        assertTrue(track.usable());
        track.release();
        assertFalse(track.usable());
    }

    @Test
    public void aDeviceSetToSilentStaysSilentAndOneSetToVibrateDoesNot() {
        Context app = RuntimeEnvironment.getApplication();
        AudioManager audio = (AudioManager) app.getSystemService(Context.AUDIO_SERVICE);
        audio.setRingerMode(AudioManager.RINGER_MODE_SILENT);
        assertFalse(UiSoundscape.shouldPlay(app));
        audio.setRingerMode(AudioManager.RINGER_MODE_VIBRATE);
        assertTrue(UiSoundscape.shouldPlay(app));
    }

    @Test
    public void silentDuringStreamAndRespectsOptOutPreference() {
        Context app = RuntimeEnvironment.getApplication();
        assertTrue("default preference enables UI sounds", UiSoundscape.shouldPlay(app));
        assertFalse("stream on screen hard-gates UI sounds to silent", UiSoundscape.shouldPlay(new StreamScreen(app)));

        PreferenceManager.getDefaultSharedPreferences(app)
                .edit().putBoolean(PreferenceConfiguration.UI_SOUNDS_PREF_STRING, false).apply();
        assertFalse("opt-out disables UI sounds", UiSoundscape.shouldPlay(app));
    }

    @Test
    public void robolectricEnvironmentSafelyNoOpsPlayback() {
        assertTrue(UiSoundscape.isTestEnvironment());
        UiSoundscape.play(RuntimeEnvironment.getApplication(), Haptics.Event.CONFIRM);
    }

    /** Regression (Bug #3): suspendForStream() hard-gates UI sounds & drops queued events; resumeAfterStream() restores them. */
    @Test
    public void suspendForStreamHardGatesPlaybackAndDropsPendingEvents() {
        Context app = RuntimeEnvironment.getApplication();
        assertFalse(UiSoundscape.isStreamSuspended());
        assertTrue(UiSoundscape.shouldPlay(app));

        assertTrue(UiSoundscape.enqueueLatest(Haptics.Event.FOCUS_TICK));
        assertEquals(Haptics.Event.FOCUS_TICK, UiSoundscape.pendingForTest());

        UiSoundscape.suspendForStream();
        assertTrue(UiSoundscape.isStreamSuspended());
        assertFalse("suspended stream hard-gates playback", UiSoundscape.shouldPlay(app));
        assertNull("suspending clears any pending sound", UiSoundscape.pendingForTest());
        assertFalse("events enqueued during active stream are dropped", UiSoundscape.enqueueLatest(Haptics.Event.CONFIRM));
        assertNull(UiSoundscape.pendingForTest());

        UiSoundscape.resumeAfterStream();
        assertFalse(UiSoundscape.isStreamSuspended());
        assertTrue("resuming after stream restores playback", UiSoundscape.shouldPlay(app));
    }

    /** Regression (Bug #3): single-slot latest-wins queue drops stale rapid focus ticks instead of growing unboundedly. */
    @Test
    public void singleSlotLatestWinsCoalescesRapidBurst() {
        assertTrue(UiSoundscape.enqueueLatest(Haptics.Event.FOCUS_TICK));
        assertTrue(UiSoundscape.enqueueLatest(Haptics.Event.BACK));
        assertTrue(UiSoundscape.enqueueLatest(Haptics.Event.CONFIRM));
        assertEquals("only latest event is retained in single slot", Haptics.Event.CONFIRM, UiSoundscape.pendingForTest());
    }

    /** Regression (Review #2): overlapping Game instances keep UI sounds silent until every active stream finishes. */
    @Test
    public void overlappingStreamInstancesStayMutedUntilAllFinish() {
        Context app = RuntimeEnvironment.getApplication();
        Object oldGame = new Object();
        Object newGame = new Object();

        UiSoundscape.suspendForStream(oldGame);
        UiSoundscape.suspendForStream(newGame);
        assertTrue(UiSoundscape.isStreamSuspended());

        // Finishing the previous Game instance must not unmute the newly started stream.
        UiSoundscape.resumeAfterStream(oldGame);
        assertTrue(UiSoundscape.isStreamSuspended());
        assertFalse(UiSoundscape.shouldPlay(app));

        // Duplicate release on the same instance is idempotent.
        UiSoundscape.resumeAfterStream(oldGame);
        assertTrue(UiSoundscape.isStreamSuspended());

        UiSoundscape.resumeAfterStream(newGame);
        assertFalse(UiSoundscape.isStreamSuspended());
        assertTrue(UiSoundscape.shouldPlay(app));
    }

    /** B1 / AAU-23: static tracks load PCM before play, reuse cached handles per event, and suspend asynchronously without blocking UI. */
    @Test
    public void staticTracksLoadBeforePlayReusePerEventAndSuspendNonBlocking() throws Exception {
        Context app = RuntimeEnvironment.getApplication();
        java.util.concurrent.atomic.AtomicInteger created = new java.util.concurrent.atomic.AtomicInteger();
        java.util.concurrent.atomic.AtomicInteger writes = new java.util.concurrent.atomic.AtomicInteger();
        java.util.concurrent.atomic.AtomicInteger plays = new java.util.concurrent.atomic.AtomicInteger();
        java.util.concurrent.atomic.AtomicInteger reloads = new java.util.concurrent.atomic.AtomicInteger();
        java.util.concurrent.atomic.AtomicInteger releases = new java.util.concurrent.atomic.AtomicInteger();
        java.util.List<String> sequence = java.util.Collections.synchronizedList(new java.util.ArrayList<>());
        java.util.concurrent.CountDownLatch firstPlay = new java.util.concurrent.CountDownLatch(1);
        java.util.concurrent.CountDownLatch secondPlay = new java.util.concurrent.CountDownLatch(2);
        java.util.concurrent.CountDownLatch thirdPlay = new java.util.concurrent.CountDownLatch(3);
        java.util.concurrent.CountDownLatch fourthPlay = new java.util.concurrent.CountDownLatch(4);
        java.util.concurrent.CountDownLatch allReleased = new java.util.concurrent.CountDownLatch(2);
        java.util.concurrent.CountDownLatch insideSlowPlay = new java.util.concurrent.CountDownLatch(1);
        java.util.concurrent.CountDownLatch releaseSlowPlay = new java.util.concurrent.CountDownLatch(1);
        java.util.concurrent.atomic.AtomicBoolean blockNextPlay = new java.util.concurrent.atomic.AtomicBoolean();
        UiSoundscape.setTrackFactoryForTest(bufferBytes -> {
            int id = created.incrementAndGet();
            return new UiSoundscape.TrackHandle() {
                boolean written;
                @Override public boolean usable() { return true; }
                @Override public void play() {
                    assertTrue("static TrackHandle must write PCM before play()", written);
                    sequence.add("play#" + id);
                    plays.incrementAndGet();
                    firstPlay.countDown();
                    secondPlay.countDown();
                    thirdPlay.countDown();
                    fourthPlay.countDown();
                    if (blockNextPlay.compareAndSet(true, false)) {
                        insideSlowPlay.countDown();
                        try {
                            releaseSlowPlay.await(2, java.util.concurrent.TimeUnit.SECONDS);
                        } catch (InterruptedException ignored) {
                            Thread.currentThread().interrupt();
                        }
                    }
                }
                @Override public int write(short[] pcm, int offset, int length) {
                    assertEquals("static track allocates exact PCM byte size", pcm.length * 2, bufferBytes);
                    written = true;
                    sequence.add("write#" + id);
                    writes.incrementAndGet();
                    return length;
                }
                @Override public int reloadStaticData() {
                    sequence.add("reload#" + id);
                    reloads.incrementAndGet();
                    return 0;
                }
                @Override public void stop() { sequence.add("stop#" + id); }
                @Override public void release() {
                    releases.incrementAndGet();
                    allReleased.countDown();
                }
            };
        });

        UiSoundscape.play(app, Haptics.Event.FOCUS_TICK);
        assertTrue(firstPlay.await(2, java.util.concurrent.TimeUnit.SECONDS));
        assertEquals("write#1", sequence.get(0));
        assertEquals("play#1", sequence.get(1));

        // Replaying the same event reuses the cached static TrackHandle via reloadStaticData() without rewriting.
        UiSoundscape.play(app, Haptics.Event.FOCUS_TICK);
        assertTrue(secondPlay.await(2, java.util.concurrent.TimeUnit.SECONDS));
        UiSoundscape.play(app, Haptics.Event.CONFIRM);
        assertTrue(thirdPlay.await(2, java.util.concurrent.TimeUnit.SECONDS));
        UiSoundscape.play(app, Haptics.Event.FOCUS_TICK);
        assertTrue(fourthPlay.await(2, java.util.concurrent.TimeUnit.SECONDS));
        assertEquals("distinct events cache one static TrackHandle per event", 2, created.get());
        assertEquals("writes happen only once per cached track", 2, writes.get());
        assertTrue("replayed cached tracks rewind with reloadStaticData()", reloads.get() >= 1);
        assertEquals("does not release cached TrackHandles between menu chimes", 0, releases.get());

        // Suspending while PLAYER holds TRACK_LOCK inside play() must never block the caller/UI thread.
        blockNextPlay.set(true);
        UiSoundscape.play(app, Haptics.Event.CONFIRM);
        assertTrue(insideSlowPlay.await(2, java.util.concurrent.TimeUnit.SECONDS));

        Object owner = new Object();
        java.lang.ref.WeakReference<Object> ownerRef = new java.lang.ref.WeakReference<>(owner);
        long startNs = System.nanoTime();
        UiSoundscape.suspendForStream(owner);
        long suspendMs = java.util.concurrent.TimeUnit.NANOSECONDS.toMillis(System.nanoTime() - startNs);
        assertTrue("suspendForStream must not block on TRACK_LOCK (" + suspendMs + " ms)", suspendMs < 200);

        releaseSlowPlay.countDown();
        assertTrue("all cached tracks release asynchronously on PLAYER",
                allReleased.await(2, java.util.concurrent.TimeUnit.SECONDS));
        assertEquals("both cached TrackHandles released on suspend", 2, releases.get());

        owner = null;
        for (int i = 0; i < 8 && ownerRef.get() != null; i++) {
            System.gc();
            Thread.sleep(10);
        }
        assertNull("ACTIVE_STREAMS retains stream owners weakly", ownerRef.get());
    }
}
