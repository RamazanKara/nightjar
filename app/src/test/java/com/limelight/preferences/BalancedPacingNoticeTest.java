package com.limelight.preferences;

import static org.junit.Assert.assertEquals;
import static org.junit.Assert.assertFalse;
import static org.junit.Assert.assertNotNull;
import static org.junit.Assert.assertNull;
import static org.junit.Assert.assertTrue;

import android.app.Activity;
import android.app.Application;
import android.content.Context;
import android.content.SharedPreferences;
import android.os.Process;
import android.preference.PreferenceManager;

import androidx.appcompat.app.AlertDialog;

import com.limelight.PcViewLifecycleTest;
import com.limelight.R;
import com.limelight.binding.video.CrashAccounting;
import com.limelight.binding.video.DisplayFrameRatePolicy;
import com.limelight.ui.NightjarActivity;

import org.junit.After;
import org.junit.Before;
import org.junit.Test;
import org.junit.runner.RunWith;
import org.robolectric.Robolectric;
import org.robolectric.RobolectricTestRunner;
import org.robolectric.RuntimeEnvironment;
import org.robolectric.android.controller.ActivityController;
import org.robolectric.annotation.Config;
import org.robolectric.shadows.ShadowDialog;
import org.robolectric.shadows.ShadowLooper;
import org.robolectric.util.ReflectionHelpers;

import java.lang.ref.WeakReference;

/** An older install that stored Low latency is asked once about Balanced; a new one, or a chosen pacing, never. */
@RunWith(RobolectricTestRunner.class)
@Config(sdk = 28, application = Application.class, shadows = PcViewLifecycleTest.NoNativeMoonBridge.class,
        instrumentedPackages = "com.limelight.nvstream.jni")
public class BalancedPacingNoticeTest {
    private Context context;
    private SharedPreferences prefs;
    private ActivityController<Screen> controller;

    /** Any screen of the app's own. */
    public static class Screen extends NightjarActivity {
        @Override
        protected void onCreate(android.os.Bundle state) {
            setTheme(R.style.AppTheme);
            super.onCreate(state);
        }
    }

    private static WeakReference<AlertDialog> shown() {
        return ReflectionHelpers.getStaticField(BalancedPacingNotice.class, "shown");
    }

    @Before
    public void setUp() {
        // ShadowDialog.reset() leaves app statics from other screens in the same sandbox intact.
        shown().clear();
        DisplayFrameRatePolicy.vrrOfferedOverride = null;
        context = RuntimeEnvironment.getApplication();
        prefs = PreferenceManager.getDefaultSharedPreferences(context);
        clear();
        controller = Robolectric.buildActivity(Screen.class).setup();
    }

    @After
    public void tearDown() {
        DisplayFrameRatePolicy.vrrOfferedOverride = null;
        controller.pause().stop().destroy();
        ShadowLooper.idleMainLooper();
        assertNull("destroy releases the notice", shown().get());
        clear();
    }

    private void clear() {
        ShadowDialog.reset();
        prefs.edit().clear().commit();
        context.getSharedPreferences("balanced_pacing_notice", Context.MODE_PRIVATE).edit().clear().commit();
        tombstone().edit().clear().commit();
    }

    private SharedPreferences tombstone() {
        return context.getSharedPreferences("DecoderTombstone", Context.MODE_PRIVATE);
    }

    /** The question the screen shows now, or null. */
    private AlertDialog ask() {
        ShadowDialog.reset();
        BalancedPacingNotice.show(controller.get());
        ShadowLooper.idleMainLooper();
        return (AlertDialog) ShadowDialog.getLatestDialog();
    }

    private String pacing() {
        return prefs.getString("frame_pacing", null);
    }

    @Test
    public void aNewInstallStartsWithBalancedAndIsNeverAsked() {
        PreferenceManager.setDefaultValues(context, R.xml.preferences, true);
        assertEquals("balanced", pacing());
        assertEquals(PreferenceConfiguration.FRAME_PACING_BALANCED, PreferenceConfiguration.readPreferences(context).framePacing);
        assertNull(ask());
        // Low latency chosen later is a choice.
        prefs.edit().putString("frame_pacing", "latency").commit();
        assertNull(ask());
    }

    /** The PC list's first resume comes before its settings are read, and the next one after a visit to Settings. */
    @Test
    public void lowLatencyChosenRightAfterInstallingIsAChoice() {
        for (boolean listFirst : new boolean[] {false, true}) {
            clear();
            // As PcView does: its defaults, then completeOnCreate's first read.
            if (listFirst) {
                PreferenceConfiguration.keepEarlierPacing(context);
                PreferenceManager.setDefaultValues(context, R.xml.preferences, true);
            }
            PreferenceConfiguration.readPreferences(context);
            assertEquals("balanced", pacing());
            prefs.edit().putString("frame_pacing", "latency").commit();
            assertNull("the first time anything could ask", ask());
            assertEquals("latency", pacing());
        }
    }

    /**
     * Settings older than the native defaults, as their version stored them: without a pacing, with one the native
     * defaults replaced, or with the older switch. They keep Low latency and are asked, whichever screen comes first.
     */
    @Test
    public void aVeryOldInstallKeepsLowLatencyAndIsAsked() {
        for (boolean listFirst : new boolean[] {false, true}) {
            for (int version : new int[] {0, 1}) {
                for (String stored : new String[] {null, "latency", "cap-fps", "smoothness", "neverDrop=false"}) {
                    clear();
                    SharedPreferences.Editor old = prefs.edit().putString("list_resolution", "1280x720").putString("list_fps", "60");
                    if (version > 0) old.putInt(PreferenceConfiguration.PREFS_VERSION_PREF_STRING, version);
                    if ("neverDrop=false".equals(stored)) old.putBoolean("checkbox_disable_frame_drop", false);
                    else if (stored != null) old.putString("frame_pacing", stored);
                    old.commit();
                    if (listFirst) {
                        PreferenceConfiguration.keepEarlierPacing(context);
                        PreferenceManager.setDefaultValues(context, R.xml.preferences, true);
                    }
                    String what = stored + ", version " + version + ", PC list first " + listFirst;
                    assertEquals(what, PreferenceConfiguration.FRAME_PACING_MIN_LATENCY,
                            PreferenceConfiguration.readPreferences(context).framePacing);
                    assertEquals(what, "latency", pacing());
                    AlertDialog dialog = ask();
                    assertNotNull(what, dialog);
                    dialog.getButton(AlertDialog.BUTTON_NEGATIVE).performClick();
                    ShadowLooper.idleMainLooper();
                }
            }
        }
    }

    /** Nobody's first start stored Balanced before 8.1.3, and "never drop frames" was the switch for it. */
    @Test
    public void aVeryOldInstallThatChoseBalancedKeepsItUnasked() {
        for (boolean olderSwitch : new boolean[] {false, true}) {
            clear();
            SharedPreferences.Editor old = prefs.edit().putString("list_resolution", "1280x720");
            if (olderSwitch) old.putBoolean("checkbox_disable_frame_drop", true);
            else old.putString("frame_pacing", "balanced");
            old.commit();
            assertEquals(PreferenceConfiguration.FRAME_PACING_BALANCED, PreferenceConfiguration.readPreferences(context).framePacing);
            assertEquals("balanced", pacing());
            assertNull(ask());
        }
    }

    /** Before 8.1.3 a reset after crashes removed the stored pacing, which meant Low latency. */
    @Test
    public void anOldInstallWithoutAStoredPacingKeepsLowLatencyAndIsAsked() {
        prefs.edit().putInt(PreferenceConfiguration.PREFS_VERSION_PREF_STRING, 4).commit();
        assertEquals(PreferenceConfiguration.FRAME_PACING_MIN_LATENCY, PreferenceConfiguration.readPreferences(context).framePacing);
        assertEquals("latency", pacing());
        assertNotNull(ask());
    }

    @Test
    public void aResetAfterCrashesGivesNobodyBalancedWhoKeptLowLatency() {
        for (String[] beforeAndAfter : new String[][] {{"latency", "latency"}, {"ultra", "latency"}, {null, "latency"},
                {"balanced", "balanced"}, {"smoothness", "balanced"}}) {
            clear();
            prefs.edit().putInt(PreferenceConfiguration.PREFS_VERSION_PREF_STRING, 4)
                    .putString("frame_pacing", "latency").commit();
            ask().getButton(AlertDialog.BUTTON_NEGATIVE).performClick();
            ShadowLooper.idleMainLooper();
            prefs.edit().putString("frame_pacing", beforeAndAfter[0]).commit();
            PreferenceConfiguration.resetStreamingSettings(context);
            PreferenceConfiguration.readPreferences(context);
            assertEquals(beforeAndAfter[1], pacing());
            assertNull(ask());
        }
    }

    /** A crash can be the first thing the new version hears of, before any screen has kept the earlier pacing. */
    @Test
    public void aResetBeforeAnythingElseKeepsAMissingPacingAndAsks() {
        for (int version : new int[] {1, 4}) {
            clear();
            prefs.edit().putInt(PreferenceConfiguration.PREFS_VERSION_PREF_STRING, version).commit();
            PreferenceConfiguration.resetStreamingSettings(context);
            assertEquals("version " + version, "latency", pacing());
            AlertDialog dialog = ask();
            assertNotNull("version " + version, dialog);
            dialog.dismiss();
        }
    }

    /** A display that can't be read leaves the settings before the native defaults: they are still a new install's. */
    @Test
    public void aNewInstallHoldsBalancedBeforeItsDisplayCanBeRead() {
        PreferenceConfiguration.keepEarlierPacing(context);
        assertEquals("balanced", pacing());
        assertFalse(prefs.contains(PreferenceConfiguration.PREFS_VERSION_PREF_STRING));
        PreferenceConfiguration.keepEarlierPacing(context);
        assertEquals("the next start", "balanced", pacing());
        assertNull(ask());
    }

    /** Settings stay before the native defaults as long as the display can't be read: a choice made since stays too. */
    @Test
    public void aPacingChosenBeforeTheDisplayCanBeReadStays() {
        for (boolean newInstall : new boolean[] {true, false}) {
            for (String chosen : new String[] {"smoothness", "cap-fps", "ultra"}) {
                clear();
                if (newInstall) PreferenceConfiguration.keepEarlierPacing(context);
                prefs.edit().putString("frame_pacing", chosen).commit();
                for (int read = 0; read < 2; read++) PreferenceConfiguration.keepEarlierPacing(context);
                assertEquals("no rewrite without the native defaults", chosen, pacing());
                PreferenceConfiguration.migrateToNativeDefaults(context);
                assertTrue(prefs.contains(PreferenceConfiguration.PREFS_VERSION_PREF_STRING));
                assertEquals("older settings got Low latency with them", newInstall ? chosen : "latency", pacing());
            }
        }
    }

    /** While the question waits, Low latency picked in Settings is the answer. */
    @Test
    public void aPacingPickedInSettingsIsTheAnswer() {
        for (boolean picked : new boolean[] {false, true}) {
            clear();
            DisplayFrameRatePolicy.vrrOfferedOverride = true;
            prefs.edit().putString("frame_pacing", "latency").putBoolean(PreferenceConfiguration.VRR_PREF_STRING, true).commit();
            assertNull("waits for Variable refresh rate", ask());
            MaterialListPreference row = new MaterialListPreference(controller.get(), null);
            row.setKey(picked ? "frame_pacing" : "video_format");
            assertTrue(row.callChangeListener("latency"));
            prefs.edit().putBoolean(PreferenceConfiguration.VRR_PREF_STRING, false).commit();
            AlertDialog dialog = ask();
            assertEquals(picked, dialog == null);
            // An open one would keep the next from showing.
            if (dialog != null) dialog.dismiss();
            assertEquals("latency", pacing());
        }
    }

    @Test
    public void ultraLowLatencyIsAChoice() {
        prefs.edit().putInt(PreferenceConfiguration.PREFS_VERSION_PREF_STRING, 4).putString("frame_pacing", "ultra").commit();
        assertNull(ask());
        assertEquals("ultra", pacing());
    }

    @Test
    public void useBalancedSwitchesAndNeverAsksAgain() {
        prefs.edit().putString("frame_pacing", "latency").commit();
        AlertDialog dialog = ask();
        assertNotNull(dialog);
        assertEquals("nothing changes before the answer", "latency", pacing());
        dialog.getButton(AlertDialog.BUTTON_POSITIVE).performClick();
        ShadowLooper.idleMainLooper();
        assertEquals("balanced", pacing());
        prefs.edit().putString("frame_pacing", "latency").commit();
        assertNull(ask());
    }

    @Test
    public void keepAndBackKeepLowestLatencyAndNeverAskAgain() {
        for (boolean back : new boolean[] {false, true}) {
            clear();
            prefs.edit().putString("frame_pacing", "latency").commit();
            AlertDialog dialog = ask();
            assertNotNull(dialog);
            if (back) dialog.onBackPressed();
            else dialog.getButton(AlertDialog.BUTTON_NEGATIVE).performClick();
            ShadowLooper.idleMainLooper();
            assertFalse(dialog.isShowing());
            assertEquals("latency", pacing());
            assertNull(ask());
        }
    }

    @Test
    public void aLateDismissDoesNotForgetTheReplacement() {
        prefs.edit().putString("frame_pacing", "latency").commit();
        AlertDialog first = ask();
        assertNotNull(first);
        first.dismiss();
        AlertDialog replacement = ask();
        assertNotNull(replacement);
        assertNull("one question at a time", ask());
        replacement.dismiss();
        ShadowLooper.idleMainLooper();
        assertNull(shown().get());
        assertFalse(BalancedPacingNotice.settled(context));
    }

    @Test
    public void aDialogThatWentWithItsScreenIsNoAnswer() {
        prefs.edit().putString("frame_pacing", "latency").commit();
        AlertDialog dialog = ask();
        assertNotNull(dialog);
        assertNull("one question at a time", ask());
        controller.pause().stop().destroy();
        ShadowLooper.idleMainLooper();
        assertFalse(dialog.isShowing());
        controller = Robolectric.buildActivity(Screen.class).setup();
        assertNotNull(ask());
    }

    @Test
    public void settingsThatSayMoreThanTheOldDefaultAreAChoice() {
        for (String[] chosen : new String[][] {{"simple_smoothness", "lowest-delay"},
                {PreferenceConfiguration.LOW_LATENCY_RELEASE_MODE_PREF_STRING, "immediate"}, {"frame_pacing", "smoothness"}}) {
            clear();
            prefs.edit().putInt(PreferenceConfiguration.PREFS_VERSION_PREF_STRING, PreferenceConfiguration.PROFILE_NATIVE_VERSION)
                    .putString("frame_pacing", "latency").putString(chosen[0], chosen[1]).commit();
            String before = pacing();
            assertNull(chosen[0], ask());
            assertEquals(before, pacing());
        }
        clear();
        prefs.edit().putString("frame_pacing", "latency")
                .putString(PreferenceConfiguration.DIRECT_TO_SCREEN_PREF_STRING, "fastest").commit();
        assertNull(ask());
    }

    @Test
    public void itWaitsForAStreamAndForVariableRefreshRate() {
        prefs.edit().putString("frame_pacing", "latency").commit();
        CrashAccounting.markStreamActive(tombstone(), "pc", Process.myPid());
        assertNull("a stream runs in picture-in-picture", ask());
        CrashAccounting.clearStreamActive(tombstone());

        DisplayFrameRatePolicy.vrrOfferedOverride = true;
        prefs.edit().putBoolean(PreferenceConfiguration.VRR_PREF_STRING, true).commit();
        assertNull("Variable refresh rate replaces the pacing", ask());
        prefs.edit().putBoolean(PreferenceConfiguration.VRR_PREF_STRING, false).commit();
        assertNotNull("waited, not dropped", ask());
    }

    @Test
    public void aCompetitiveGameStaysAtLowestLatency() {
        HostStreamProfile own = new HostStreamProfile();
        GameProfilePreset.COMPETITIVE.apply(own, 50_000);
        PreferenceConfiguration config = PreferenceConfiguration.readPreferences(context);
        assertEquals(PreferenceConfiguration.FRAME_PACING_BALANCED, config.framePacing);
        own.applyTo(config);
        assertEquals(PreferenceConfiguration.FRAME_PACING_MIN_LATENCY, config.framePacing);
    }
}
