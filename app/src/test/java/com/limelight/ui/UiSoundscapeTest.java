package com.limelight.ui;

import static org.junit.Assert.assertEquals;
import static org.junit.Assert.assertFalse;
import static org.junit.Assert.assertNull;
import static org.junit.Assert.assertTrue;

import android.content.Context;
import android.content.ContextWrapper;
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
}
