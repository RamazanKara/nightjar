package com.limelight.preferences;

import androidx.appcompat.app.AlertDialog;
import android.app.Application;
import android.content.SharedPreferences;
import android.preference.Preference;
import android.preference.PreferenceManager;

import org.junit.Before;
import org.junit.Test;
import org.junit.runner.RunWith;
import org.robolectric.Robolectric;
import org.robolectric.RuntimeEnvironment;
import org.robolectric.android.controller.ActivityController;
import org.robolectric.annotation.Config;
import org.robolectric.shadows.ShadowDialog;
import org.robolectric.shadows.ShadowLooper;

import static org.junit.Assert.*;

/** The rows that were two switches each: pairs saved before read as the stream used them, and a choice saves both. */
@RunWith(org.robolectric.RobolectricTestRunner.class)
@Config(sdk = 28, application = Application.class,
        shadows = com.limelight.PcViewLifecycleTest.NoNativeMoonBridge.class,
        instrumentedPackages = "com.limelight.nvstream.jni")
public class SwitchPairChoiceTest {
    private SharedPreferences prefs;

    @Before
    public void clear() {
        prefs = PreferenceManager.getDefaultSharedPreferences(RuntimeEnvironment.getApplication());
        prefs.edit().clear().commit();
    }

    private int read(SwitchPairChoice pair, boolean first, boolean second) {
        prefs.edit().putBoolean(pair.firstKey, first).putBoolean(pair.secondKey, second).commit();
        return pair.read(prefs);
    }

    @Test
    public void everyPairSavedBeforeReadsAsTheStreamUsedIt() {
        // With both on, the stream menu won.
        assertEquals(0, read(SwitchPairChoice.BACK_BUTTON, false, false));
        assertEquals(1, read(SwitchPairChoice.BACK_BUTTON, true, false));
        assertEquals(2, read(SwitchPairChoice.BACK_BUTTON, false, true));
        assertEquals(1, read(SwitchPairChoice.BACK_BUTTON, true, true));
        // The second switch only counted while the first was on.
        for (SwitchPairChoice pair : new SwitchPairChoice[] {SwitchPairChoice.SYSTEM_KEYS, SwitchPairChoice.ROAMING}) {
            assertEquals(0, read(pair, false, false));
            assertEquals(0, read(pair, false, true));
            assertEquals(1, read(pair, true, false));
            assertEquals(2, read(pair, true, true));
        }
    }

    @Test
    public void nothingStoredReadsAsEachDefault() {
        assertEquals(0, SwitchPairChoice.BACK_BUTTON.read(prefs));
        assertEquals(1, SwitchPairChoice.SYSTEM_KEYS.read(prefs));
        assertEquals(1, SwitchPairChoice.ROAMING.read(prefs));
        assertEquals(SwitchPairChoice.SOUND_THIS_DEVICE, SwitchPairChoice.SOUND_DESTINATION.read(prefs));
    }

    @Test
    public void soundDestinationReadsAllFourPairsAndPreservesMutedAndHostRequirement() {
        android.content.Context context = RuntimeEnvironment.getApplication();
        assertEquals(SwitchPairChoice.SOUND_THIS_DEVICE, read(SwitchPairChoice.SOUND_DESTINATION, false, false));
        assertEquals(SwitchPairChoice.SOUND_BOTH, read(SwitchPairChoice.SOUND_DESTINATION, true, false));
        assertEquals(SwitchPairChoice.SOUND_PC, read(SwitchPairChoice.SOUND_DESTINATION, true, true));
        assertEquals(SwitchPairChoice.SOUND_MUTED, read(SwitchPairChoice.SOUND_DESTINATION, false, true));

        // Saved silence shows "Muted" and keeps (false, true) until the player picks a destination.
        assertEquals("Muted", SwitchPairChoice.soundDestinationNote(context, prefs, false));
        assertEquals("Muted · PC audio required", SwitchPairChoice.soundDestinationNote(context, prefs, true));
        assertTrue(prefs.getBoolean(PreferenceConfiguration.MUTE_AUDIO_PREF_STRING, false));
        assertFalse(prefs.getBoolean(PreferenceConfiguration.HOST_AUDIO_PREF_STRING, true));

        // PC forcing PC audio turns This device -> Both and Muted -> The PC.
        assertEquals(SwitchPairChoice.SOUND_BOTH,
                SwitchPairChoice.effectiveSoundDestination(SwitchPairChoice.SOUND_THIS_DEVICE, true));
        assertEquals(SwitchPairChoice.SOUND_BOTH,
                SwitchPairChoice.effectiveSoundDestination(SwitchPairChoice.SOUND_BOTH, true));
        assertEquals(SwitchPairChoice.SOUND_PC,
                SwitchPairChoice.effectiveSoundDestination(SwitchPairChoice.SOUND_PC, true));
        assertEquals(SwitchPairChoice.SOUND_PC,
                SwitchPairChoice.effectiveSoundDestination(SwitchPairChoice.SOUND_MUTED, true));

        // Profile layers over main settings without losing either switch.
        PreferenceConfiguration main = new PreferenceConfiguration();
        main.playHostAudio = false;
        main.muteAudio = false;
        HostStreamProfile profile = new HostStreamProfile();
        profile.playHostAudio = true;
        profile.applyTo(main);
        assertEquals(SwitchPairChoice.SOUND_BOTH,
                SwitchPairChoice.soundDestination(main.playHostAudio, main.muteAudio));
        prefs.edit().putBoolean(PreferenceConfiguration.HOST_AUDIO_PREF_STRING, true)
                .putBoolean(PreferenceConfiguration.MUTE_AUDIO_PREF_STRING, false).commit();
        assertEquals("PC audio required",
                SwitchPairChoice.soundDestinationNote(context, prefs, true));
    }

    @Test
    public void everyChoiceSavesBothSwitchesAndReadsBack() {
        for (SwitchPairChoice pair : SwitchPairChoice.values()) {
            int names = RuntimeEnvironment.getApplication().getResources().getStringArray(pair.names).length;
            assertEquals(pair.name(), 3, names);
            for (int choice = 0; choice < names; choice++) {
                SharedPreferences.Editor editor = prefs.edit().clear();
                pair.save(editor, choice);
                editor.commit();
                assertTrue(prefs.contains(pair.firstKey));
                assertTrue(prefs.contains(pair.secondKey));
                assertEquals(pair.name() + " " + choice, choice, pair.read(prefs));
                assertSame(pair, SwitchPairChoice.forKey(pair.key));
            }
        }
    }

    @Test
    public void theRowsPickerWritesBothSwitches() {
        try (ActivityController<StreamSettings> controller = Robolectric.buildActivity(StreamSettings.class).setup()) {
            StreamSettings.SettingsFragment input = SettingsStructureTest.open(controller.get(), StreamSettings.CONTROLLER_SECTION);
            Preference back = input.findPreference(SwitchPairChoice.BACK_BUTTON.key);
            assertNotNull(back);
            assertTrue(back.getOnPreferenceClickListener().onPreferenceClick(back));
            ((AlertDialog) ShadowDialog.getLatestDialog()).getListView().performItemClick(null, 2, 0);
            ShadowLooper.idleMainLooper();
            assertFalse(prefs.getBoolean(PreferenceConfiguration.BACK_OPENS_MENU_PREF_STRING, true));
            assertTrue(prefs.getBoolean(PreferenceConfiguration.BACK_AS_GUIDE_PREF_STRING, false));
            assertEquals("Guide", String.valueOf(back.getSummary()));
            PreferenceConfiguration config = PreferenceConfiguration.readPreferences(RuntimeEnvironment.getApplication());
            assertFalse(config.backOpensMenu);
            assertTrue(config.backAsGuide);
        }
    }

    @Test
    public void systemKeysClarityNoteReflectsOsSupportAndBuildType() {
        android.content.Context context = RuntimeEnvironment.getApplication();
        // Below Android 16.1, Store build explains native OS requirement without mentioning accessibility.
        assertEquals(context.getString(com.limelight.R.string.system_keys_needs_android_16_1),
                SwitchPairChoice.systemKeysNote(context, 1, false, false, false));
        // Below Android 16.1, GitHub build guides the user to the optional keyboard accessibility service.
        assertEquals(context.getString(com.limelight.R.string.system_keys_needs_android_16_1_or_accessibility),
                SwitchPairChoice.systemKeysNote(context, 1, false, true, false));
        // Active accessibility service reports active status when Send system keys is on, not when Off.
        assertEquals(context.getString(com.limelight.R.string.system_keys_accessibility_active),
                SwitchPairChoice.systemKeysNote(context, 1, false, true, true));
        assertEquals(context.getString(com.limelight.R.string.system_keys_accessibility_active),
                SwitchPairChoice.systemKeysNote(context, 2, true, true, true));
        assertEquals(context.getString(com.limelight.R.string.system_keys_needs_android_16_1_or_accessibility),
                SwitchPairChoice.systemKeysNote(context, 0, false, true, true));
        // Android 16.1+ without accessibility enabled needs no extra warning.
        assertNull(SwitchPairChoice.systemKeysNote(context, 1, true, false, false));
        assertNull(SwitchPairChoice.systemKeysNote(context, 1, true, true, false));
        assertNull(SwitchPairChoice.systemKeysNote(context, 0, true, true, true));

        // Help text omits accessibility instructions on Store builds.
        String storeHelpBelow = SwitchPairChoice.systemKeysHelpMessage(context, false, false);
        assertTrue(storeHelpBelow.contains(context.getString(com.limelight.R.string.system_keys_needs_android_16_1)));
        assertFalse(storeHelpBelow.contains(context.getString(com.limelight.R.string.system_keys_accessibility_help)));
        String githubHelp = SwitchPairChoice.systemKeysHelpMessage(context, false, true);
        assertTrue(githubHelp.contains(context.getString(com.limelight.R.string.system_keys_accessibility_help)));
    }

    @Test
    public void sendSystemKeysRowShowsClarityNoteBelowAndroid16_1() {
        try (ActivityController<StreamSettings> controller = Robolectric.buildActivity(StreamSettings.class).setup()) {
            StreamSettings.SettingsFragment input = SettingsStructureTest.open(controller.get(), "input");
            if (input.findPreference(SwitchPairChoice.SYSTEM_KEYS.key) == null) {
                input.toggleMore("input");
            }
            Preference row = input.findPreference(SwitchPairChoice.SYSTEM_KEYS.key);
            assertNotNull(row);
            assertTrue(row.getOnPreferenceClickListener().onPreferenceClick(row));
            AlertDialog picker = (AlertDialog) ShadowDialog.getLatestDialog();
            assertEquals(controller.get().getString(com.limelight.R.string.system_keys_open_accessibility_settings),
                    picker.getButton(AlertDialog.BUTTON_POSITIVE).getText().toString());
            picker.getButton(AlertDialog.BUTTON_POSITIVE).performClick();
            ShadowLooper.idleMainLooper();
            android.content.Intent details = org.robolectric.Shadows.shadowOf(controller.get()).getNextStartedActivity();
            assertEquals("android.settings.ACCESSIBILITY_DETAILS_SETTINGS", details.getAction());
            assertEquals(new android.content.ComponentName(controller.get(),
                    com.limelight.binding.input.KeyboardAccessibilityService.class).flattenToString(),
                    details.getStringExtra(android.content.Intent.EXTRA_COMPONENT_NAME));
            String summary = String.valueOf(row.getSummary());
            assertTrue("Expected current value in summary: " + summary, summary.startsWith("Always\n"));
            assertTrue("Expected OS clarity note in summary: " + summary,
                    summary.contains(RuntimeEnvironment.getApplication().getString(
                            com.limelight.R.string.system_keys_needs_android_16_1_or_accessibility)));
        }
    }
}
