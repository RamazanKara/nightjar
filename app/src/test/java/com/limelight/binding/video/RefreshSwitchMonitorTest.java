package com.limelight.binding.video;

import static org.junit.Assert.*;
import static org.robolectric.Shadows.shadowOf;

import android.app.Application;
import android.content.Context;
import android.hardware.display.DisplayManager;
import android.os.PowerManager;
import android.provider.Settings;
import android.view.Display;

import com.limelight.R;

import org.junit.After;
import org.junit.Before;
import org.junit.Test;
import org.junit.runner.RunWith;
import org.robolectric.RobolectricTestRunner;
import org.robolectric.RuntimeEnvironment;
import org.robolectric.annotation.Config;
import org.robolectric.annotation.Implementation;
import org.robolectric.annotation.Implements;
import org.robolectric.annotation.RealObject;
import org.robolectric.shadow.api.Shadow;
import org.robolectric.shadows.ShadowDisplay;

import java.lang.reflect.Constructor;
import java.util.ArrayList;
import java.util.Arrays;
import java.util.List;

/**
 * The monitor against a made-up panel. The Display and its modes are fakes: no phone with several
 * seamless rates was available, which is why docs/expected-refresh-switch.md calls this Expected.
 */
@RunWith(RobolectricTestRunner.class)
@Config(sdk = 34, application = Application.class, shadows = RefreshSwitchMonitorTest.FakePanel.class)
public class RefreshSwitchMonitorTest {
    private static final long SETTLE = RefreshSwitchDiagnosis.Watcher.SETTLE_MS;
    private final Context context = RuntimeEnvironment.getApplication();
    private Display display;

    @Before public void panel() {
        display = ((DisplayManager) context.getSystemService(Context.DISPLAY_SERVICE)).getDisplay(0);
        // A 60/90/120 phone in one config group, currently at 60.
        FakePanel.set(mode(1, 60f, 90f, 120f), mode(1, 60f, 90f, 120f), mode(2, 90f, 60f, 120f),
                mode(3, 120f, 60f, 90f));
    }

    @After public void reset() {
        FakePanel.clear();
    }

    @Test public void aScreenThatStaysIsExplainedOnlyAfterTheSettleTime() {
        RefreshSwitchMonitor monitor = new RefreshSwitchMonitor(context);
        assertNull(monitor.poll(1_000, display, 120f, true, 0f));
        assertNull(monitor.poll(1_000 + SETTLE - 1, display, 120f, true, 0f));
        assertEquals(context.getString(R.string.refresh_diag_unexplained, "120", "60", "60, 90, 120"),
                monitor.poll(1_000 + SETTLE, display, 120f, true, 0f));
        // Still the same text on the next poll: the overlay keeps it until the screen follows.
        assertNotNull(monitor.poll(1_000 + SETTLE + 1_000, display, 120f, true, 0f));
    }

    @Test public void theTextGoesWhenTheScreenFollowsOrTheVoteIsWithdrawn() {
        RefreshSwitchMonitor monitor = new RefreshSwitchMonitor(context);
        monitor.poll(0, display, 120f, true, 0f);
        assertNotNull(monitor.poll(SETTLE, display, 120f, true, 0f));
        FakePanel.setActive(mode(3, 120f, 60f, 90f));
        assertNull(monitor.poll(SETTLE + 1_000, display, 120f, true, 0f));

        FakePanel.setActive(mode(1, 60f, 90f, 120f));
        monitor.poll(10_000, display, 120f, true, 0f);
        assertNotNull(monitor.poll(10_000 + SETTLE, display, 120f, true, 0f));
        assertNull("No vote, nothing to follow", monitor.poll(20_000, display, null, true, 0f));
        assertNull(monitor.lastSettled());
        assertNull("The zero vote leaves the rate to ARR", monitor.poll(21_000, display, 0f, true, 0f));
        assertNull(monitor.lastSettled());
    }

    @Test public void lastSettledTracksTheSettledDiagnosisAndClearsOnRecovery() {
        RefreshSwitchMonitor monitor = new RefreshSwitchMonitor(context);
        assertNull(monitor.lastSettled());
        assertNull(monitor.poll(0, display, 120f, false, 0f));
        assertNull(monitor.lastSettled());
        assertNotNull(monitor.poll(SETTLE, display, 120f, false, 0f));
        assertNotNull(monitor.lastSettled());
        assertEquals(RefreshSwitchDiagnosis.Cause.UNEXPLAINED, monitor.lastSettled().cause);
        assertEquals(120f, monitor.lastSettled().voteHz, 0f);
        assertEquals(60f, monitor.lastSettled().activeHz, 0f);
        FakePanel.setActive(mode(3, 120f, 60f, 90f));
        assertNull(monitor.poll(SETTLE + 1_000, display, 120f, false, 0f));
        assertNull(monitor.lastSettled());
    }

    @Test public void holdingRateSkipsModeListAndConditionReadsWhileClearingState() {
        RefreshSwitchMonitor monitor = new RefreshSwitchMonitor(context);
        assertNull(monitor.poll(0, display, 120f, true, 0f));
        assertNotNull(monitor.poll(SETTLE, display, 120f, true, 0f));
        assertNotNull(monitor.lastSettled());

        FakePanel.setActive(mode(3, 120f, 60f, 90f));
        FakePanel.supportedModesCalls = 0;
        assertNull(monitor.poll(SETTLE + 1_000, display, 120f, true, 0f));
        assertNull(monitor.lastSettled());
        assertEquals("Holding rate must skip reading supported modes", 0, FakePanel.supportedModesCalls);
        // A whole multiple (120 Hz screen for 60 Hz vote) also holds without polling modes.
        assertNull(monitor.poll(SETTLE + 2_000, display, 60f, true, 0f));
        assertEquals(0, FakePanel.supportedModesCalls);
    }

    @Test public void batterySaverIsNamedWhenItIsOn() {
        shadowOf((PowerManager) context.getSystemService(Context.POWER_SERVICE)).setIsPowerSaveMode(true);
        assertEquals(context.getString(R.string.refresh_diag_battery_saver, "120", "60"), settled(120f));
    }

    @Test public void aCriticalThermalStatusIsNamed() {
        shadowOf((PowerManager) context.getSystemService(Context.POWER_SERVICE))
                .setCurrentThermalStatus(PowerManager.THERMAL_STATUS_CRITICAL);
        assertEquals(context.getString(R.string.refresh_diag_thermal, "120", "60"), settled(120f));
    }

    @Test public void theUsersPeakRefreshRateSettingIsNamedWithItsValue() {
        Settings.System.putFloat(context.getContentResolver(), "peak_refresh_rate", 60f);
        assertEquals(context.getString(R.string.refresh_diag_user_limit, "120", "60", "60"), settled(120f));
    }

    @Test public void theLimitFollowsBothSettingsDuringAStreamAndRefreshesAfterRestart() {
        RefreshSwitchMonitor monitor = new RefreshSwitchMonitor(context);
        monitor.watchUserLimit();
        assertEquals(0f, monitor.userLimitHz(), 0f);
        try {
            for (String key : new String[]{"peak_refresh_rate", "min_refresh_rate"}) {
                float value = key.startsWith("peak") ? 60f : 90f;
                Settings.System.putFloat(context.getContentResolver(), key, value);
                org.robolectric.Shadows.shadowOf(android.os.Looper.getMainLooper()).idle();
                assertEquals(value, monitor.userLimitHz(), 0f);
            }
            monitor.stopWatchingUserLimit();
            Settings.System.putFloat(context.getContentResolver(), "peak_refresh_rate", 120f);
            monitor.watchUserLimit();
            assertEquals(120f, monitor.userLimitHz(), 0f);
        } finally {
            monitor.stopWatchingUserLimit();
        }
    }

    @Test public void aMissedNotificationOrDeniedObserverCannotPinTheLimitForTheStream() {
        for (boolean observing : new boolean[]{true, false}) {
            RefreshSwitchMonitor monitor = new RefreshSwitchMonitor(context);
            Settings.System.putFloat(context.getContentResolver(), "peak_refresh_rate", 60f);
            monitor.watchUserLimit();
            if (!observing) monitor.stopWatchingUserLimit(); // Also the path for denied registration.
            try {
                assertEquals(60f, monitor.userLimitHz(), 0f);
                Settings.System.putFloat(context.getContentResolver(), "peak_refresh_rate", 120f);
                // Leave the observer queued, the same as a ROM that dropped the notification.
                org.robolectric.shadows.ShadowSystemClock.advanceBy(java.time.Duration.ofSeconds(2));
                assertEquals(60f, monitor.userLimitHz(), 0f);
                org.robolectric.shadows.ShadowSystemClock.advanceBy(java.time.Duration.ofSeconds(1));
                assertEquals(120f, monitor.userLimitHz(), 0f);
            } finally {
                monitor.stopWatchingUserLimit();
            }
        }
    }

    @Test public void theLargerOfAndroidsTwoSettingsIsTheLimit() {
        Settings.System.putFloat(context.getContentResolver(), "min_refresh_rate", 120f);
        assertEquals("a lowest rate alone limits nothing", 0f, RefreshSwitchMonitor.userLimitHz(context), 0f);
        Settings.System.putFloat(context.getContentResolver(), "peak_refresh_rate", 60f);
        assertEquals(120f, RefreshSwitchMonitor.userLimitHz(context), 0f);
        Settings.System.putFloat(context.getContentResolver(), "min_refresh_rate", 0f);
        assertEquals(60f, RefreshSwitchMonitor.userLimitHz(context), 0f);
    }

    @Test public void anUnreadableSettingOnlyMeansNoUserLimitIsKnown() {
        // Absent (the usual case on a phone that does not store it) and zero both read as unknown.
        assertEquals(0f, RefreshSwitchMonitor.conditions(context).peakSettingHz, 0f);
        Settings.System.putFloat(context.getContentResolver(), "peak_refresh_rate", 0f);
        assertEquals(0f, RefreshSwitchMonitor.conditions(context).peakSettingHz, 0f);
        assertFalse(RefreshSwitchMonitor.conditions(context).batterySaver);
        assertFalse(RefreshSwitchMonitor.conditions(context).thermalCritical);
    }

    @Test public void aRateNoModeOffersListsTheRatesTheScreenHas() {
        assertEquals(context.getString(R.string.refresh_diag_no_mode, "144", "60, 90, 120", "60"), settled(144f));
    }

    @Test public void aRequested120TheScreenDidNotTakeIsNeverCalledVrrAt60() {
        // A 4K TV resting at 60 whose mode list reports 60 Hz at this size, with 120 Hz only at
        // 1080p: a 1440p VRR stream still votes the rate chosen in Settings (120), so the screen
        // staying at 60 is a warning, not a silent "VRR at the panel's 60 Hz" success (nightjar#231).
        FakePanel.set(mode(1, 3840, 2160, 60.000004f), mode(1, 3840, 2160, 60.000004f),
                mode(2, 1920, 1080, 120f));
        assertEquals(120f, DisplayFrameRatePolicy.vrrRefreshRate(true, false, 120, 60.000004f, 120f), 0f);
        assertEquals(context.getString(R.string.refresh_diag_no_mode, "120", "60", "60"), settled(120f));
    }

    @Test public void modesThatWouldBlankTheScreenAreNamedWhenTheyAreAllThatIsLeft() {
        FakePanel.set(mode(1, 60f), mode(1, 60f), mode(2, 120f));
        assertEquals(context.getString(R.string.refresh_diag_not_seamless, "120", "60", "60, 120"), settled(120f));
    }

    @Test public void aVoteThatMayBlankNamesTheMatchContentFrameRateSetting() {
        FakePanel.set(mode(1, 60f), mode(1, 60f), mode(2, 120f));
        RefreshSwitchMonitor monitor = new RefreshSwitchMonitor(context);
        assertNull(monitor.poll(0, display, 120f, false, 0f));
        assertEquals(context.getString(R.string.refresh_diag_needs_match_setting, "120", "60", "60, 120"),
                monitor.poll(SETTLE, display, 120f, false, 0f));
    }

    @Test public void anyModeHdrTypesCoverTheScreensModes() {
        assertTrue(HdrPolicy.hasHdr10(HdrPolicy.anyModeHdrTypes(display)));
    }

    @Test @Config(sdk = 33)
    public void anyModeHdrTypesAreUnknownBeforeAndroid14() {
        assertNull(HdrPolicy.anyModeHdrTypes(display));
    }

    @Test public void theMonitorReadsTheAlternativesFromTheModes() {
        RefreshSwitchDiagnosis.PanelMode active = RefreshSwitchMonitor.activeMode(display);
        assertEquals(60f, active.hz, 0f);
        assertArrayEquals(new float[] {90f, 120f}, active.alternatives, 0f);
        assertEquals(3, RefreshSwitchMonitor.modes(display).size());
    }

    @Test @Config(sdk = 30)
    public void onAndroid11AlternativesAreUnknownSoSeamlessnessIsNeverBlamed() {
        FakePanel.set(mode(1, 60f), mode(1, 60f), mode(2, 120f));
        assertTrue(RefreshSwitchMonitor.activeMode(display).alternatives.length == 0);
        assertEquals(context.getString(R.string.refresh_diag_unexplained, "120", "60", "60, 120"), settled(120f));
    }

    @Test @Config(sdk = 29)
    public void beforeAndroid11ThereIsNoVoteToFollow() {
        RefreshSwitchMonitor monitor = new RefreshSwitchMonitor(context);
        assertNull(monitor.poll(0, display, 120f, true, 0f));
        assertNull(monitor.poll(SETTLE * 2, display, 120f, true, 0f));
    }

    private String settled(float vote) {
        RefreshSwitchMonitor monitor = new RefreshSwitchMonitor(context);
        float userLimitHz = RefreshSwitchMonitor.userLimitHz(context);
        assertNull(monitor.poll(0, display, vote, true, userLimitHz));
        return monitor.poll(SETTLE, display, vote, true, userLimitHz);
    }

    /** Builds a Display.Mode whatever this API level's hidden constructor looks like. */
    public static Display.Mode mode(int id, float hz, float... alternatives) {
        return mode(id, 1080, 2400, hz, alternatives);
    }

    /** As above, at a size of its own: a TV's modes need not all be one resolution. */
    public static Display.Mode mode(int id, int width, int height, float hz, float... alternatives) {
        return mode(id, width, height, hz, new int[] {Display.HdrCapabilities.HDR_TYPE_HDR10}, alternatives);
    }

    /** As above, with the kinds of HDR this mode shows. */
    public static Display.Mode mode(int id, int width, int height, float hz, int[] hdrTypes, float... alternatives) {
        Constructor<?> best = null;
        int bestScore = -1;
        for (Constructor<?> candidate : Display.Mode.class.getDeclaredConstructors()) {
            boolean known = true;
            boolean hasAlternatives = false;
            for (Class<?> type : candidate.getParameterTypes()) {
                known &= type == int.class || type == float.class || type == boolean.class ||
                        type == float[].class || type == int[].class;
                hasAlternatives |= type == float[].class;
            }
            int score = candidate.getParameterCount() + (hasAlternatives && alternatives.length > 0 ? 100 : 0);
            if (known && score > bestScore) {
                best = candidate;
                bestScore = score;
            }
        }
        assertNotNull("No usable Display.Mode constructor on this API level", best);
        Class<?>[] types = best.getParameterTypes();
        Object[] args = new Object[types.length];
        int[] ints = {id, width, height};
        int nextInt = 0;
        for (int i = 0; i < types.length; i++) {
            if (types[i] == int.class) args[i] = ints[nextInt++];
            else if (types[i] == float.class) args[i] = hz;
            else if (types[i] == boolean.class) args[i] = false;
            else if (types[i] == float[].class) args[i] = alternatives;
            else if (types[i] == int[].class) args[i] = hdrTypes;
            else throw new AssertionError("Unexpected Display.Mode constructor parameter " + types[i]);
        }
        try {
            best.setAccessible(true);
            return (Display.Mode) best.newInstance(args);
        } catch (ReflectiveOperationException e) {
            throw new AssertionError(e);
        }
    }

    @Implements(Display.class)
    public static class FakePanel extends ShadowDisplay {
        private static Display.Mode active;
        private static final List<Display.Mode> supported = new ArrayList<>();
        static int supportedModesCalls;
        @RealObject private Display display;

        public static void set(Display.Mode activeMode, Display.Mode... modes) {
            active = activeMode;
            supported.clear();
            supported.addAll(Arrays.asList(modes));
            supportedModesCalls = 0;
        }

        static void setActive(Display.Mode mode) {
            active = mode;
        }

        public static void clear() {
            active = null;
            supported.clear();
            supportedModesCalls = 0;
        }

        @Implementation protected Display.Mode getMode() {
            return active != null ? active : Shadow.directlyOn(display, Display.class, "getMode");
        }

        @Implementation protected Display.Mode[] getSupportedModes() {
            supportedModesCalls++;
            return active != null ? supported.toArray(new Display.Mode[0]) :
                    Shadow.directlyOn(display, Display.class, "getSupportedModes");
        }

        /** The active mode's rate, as Android gives it without a frame rate override. */
        @Implementation protected float getRefreshRate() {
            if (active != null) return active.getRefreshRate();
            Float real = Shadow.directlyOn(display, Display.class, "getRefreshRate");
            return real;
        }
    }
}
