package com.limelight.preferences;

import android.app.Application;
import android.content.SharedPreferences;
import android.os.Looper;
import android.preference.Preference;
import android.preference.PreferenceManager;
import android.widget.EditText;

import androidx.appcompat.app.AlertDialog;

import com.google.android.material.textfield.TextInputLayout;
import com.limelight.R;

import org.junit.After;
import org.junit.Before;
import org.junit.Test;
import org.junit.runner.RunWith;
import org.robolectric.Robolectric;
import org.robolectric.RuntimeEnvironment;
import org.robolectric.android.controller.ActivityController;
import org.robolectric.annotation.Config;
import org.robolectric.shadows.ShadowDialog;

import static com.limelight.preferences.SettingsStructureTest.open;
import static com.limelight.preferences.SettingsStructureTest.search;
import static org.junit.Assert.*;
import static org.robolectric.Shadows.shadowOf;

/**
 * Robolectric tests for the Custom decoder flags preference UI, validation dialog, persistence,
 * customized-settings listing, search discoverability, and TV layout compatibility.
 */
@RunWith(org.robolectric.RobolectricTestRunner.class)
@Config(sdk = 34, qualifiers = "en", application = Application.class,
        shadows = com.limelight.PcViewLifecycleTest.NoNativeMoonBridge.class,
        instrumentedPackages = {"com.limelight.nvstream.jni", "com.limelight.binding.video"})
public class CustomDecoderFlagsPreferenceTest {
    private static SharedPreferences prefs() {
        return PreferenceManager.getDefaultSharedPreferences(RuntimeEnvironment.getApplication());
    }

    @Before
    public void openMoreSettings() {
        prefs().edit().clear().commit();
        ShadowDialog.reset();
        StreamSettings.rememberRail(RuntimeEnvironment.getApplication(), true);
    }

    @After
    public void clear() {
        prefs().edit().clear().commit();
        ShadowDialog.reset();
    }

    @Test
    public void dialogValidatesSavesSummarizesAndClearsCustomFlags() {
        try (ActivityController<StreamSettings> controller = Robolectric.buildActivity(StreamSettings.class).setup()) {
            StreamSettings screen = controller.get();
            StreamSettings.SettingsFragment advanced = open(screen, "advanced");
            Preference row = advanced.getPreferenceScreen().findPreference(PreferenceConfiguration.CUSTOM_DECODER_FLAGS_PREF_STRING);
            assertNotNull(row);
            assertEquals(screen.getString(R.string.custom_decoder_flags_none), row.getSummary().toString());

            // Open dialog and enter an invalid entry -> inline error, dialog remains open, pref unchanged.
            row.getOnPreferenceClickListener().onPreferenceClick(row);
            AlertDialog dialog = (AlertDialog) ShadowDialog.getLatestDialog();
            assertNotNull(dialog);
            assertTrue(dialog.isShowing());
            EditText edit = dialog.findViewById(android.R.id.edit);
            assertNotNull(edit);
            edit.setText("not_valid_flag");
            dialog.getButton(AlertDialog.BUTTON_POSITIVE).performClick();
            assertTrue("Dialog should remain open when input has invalid entries", dialog.isShowing());
            TextInputLayout layout = findTextInputLayout(dialog.getWindow().getDecorView());
            assertNotNull(layout);
            assertNotNull("Expected inline validation error", layout.getError());
            assertEquals("", PreferenceConfiguration.readPreferences(screen).customDecoderFlags);

            // Fix input with valid flags -> saves and dismisses.
            edit.setText("low-latency=0\noperating-rate=120");
            dialog.getButton(AlertDialog.BUTTON_POSITIVE).performClick();
            assertFalse(dialog.isShowing());
            assertEquals("low-latency=0\noperating-rate=120",
                    PreferenceConfiguration.readPreferences(screen).customDecoderFlags);
            assertEquals(screen.getString(R.string.custom_decoder_flags_count, 2), row.getSummary().toString());
            assertTrue(SettingsCustomized.changed(screen, PreferenceConfiguration.CUSTOM_DECODER_FLAGS_PREF_STRING,
                    prefs(), prefs().getAll()));

            // Reopen dialog -> Neutral Clear button removes the preference.
            row.getOnPreferenceClickListener().onPreferenceClick(row);
            AlertDialog reopen = (AlertDialog) ShadowDialog.getLatestDialog();
            assertNotNull(reopen);
            assertNotNull(reopen.getButton(AlertDialog.BUTTON_NEUTRAL));
            reopen.getButton(AlertDialog.BUTTON_NEUTRAL).performClick();
            shadowOf(Looper.getMainLooper()).idle();
            assertFalse(reopen.isShowing());
            assertFalse(prefs().contains(PreferenceConfiguration.CUSTOM_DECODER_FLAGS_PREF_STRING));
            assertEquals("", PreferenceConfiguration.readPreferences(screen).customDecoderFlags);
            assertEquals(screen.getString(R.string.custom_decoder_flags_none), row.getSummary().toString());
            assertFalse(SettingsCustomized.changed(screen, PreferenceConfiguration.CUSTOM_DECODER_FLAGS_PREF_STRING,
                    prefs(), prefs().getAll()));
        }
    }

    @Test
    @Config(qualifiers = "en-television")
    public void tvLayoutOpensCustomDecoderFlagsDialogCleanly() {
        prefs().edit().putString(PreferenceConfiguration.CUSTOM_DECODER_FLAGS_PREF_STRING, "low-latency=0").commit();
        try (ActivityController<StreamSettings> controller = Robolectric.buildActivity(StreamSettings.class).setup()) {
            StreamSettings screen = controller.get();
            StreamSettings.SettingsFragment advanced = open(screen, "advanced");
            Preference row = advanced.getPreferenceScreen().findPreference(PreferenceConfiguration.CUSTOM_DECODER_FLAGS_PREF_STRING);
            assertNotNull(row);
            assertEquals("low-latency=0", row.getSummary().toString());
            row.getOnPreferenceClickListener().onPreferenceClick(row);
            AlertDialog dialog = (AlertDialog) ShadowDialog.getLatestDialog();
            assertNotNull(dialog);
            assertTrue(dialog.isShowing());
            EditText edit = dialog.findViewById(android.R.id.edit);
            assertNotNull(edit);
            assertEquals("low-latency=0", edit.getText().toString());
            dialog.dismiss();
        }
    }

    @Test
    public void searchFindsCustomDecoderFlagsByKeywords() {
        try (ActivityController<StreamSettings> controller = Robolectric.buildActivity(StreamSettings.class).setup()) {
            StreamSettings screen = controller.get();
            assertNotNull(search(screen, "mediaformat").getPreferenceScreen()
                    .findPreference("search_result_" + PreferenceConfiguration.CUSTOM_DECODER_FLAGS_PREF_STRING));
            assertNotNull(search(screen, "vendor keys").getPreferenceScreen()
                    .findPreference("search_result_" + PreferenceConfiguration.CUSTOM_DECODER_FLAGS_PREF_STRING));
        }
    }

    private static TextInputLayout findTextInputLayout(android.view.View root) {
        if (root instanceof TextInputLayout) {
            return (TextInputLayout) root;
        }
        if (root instanceof android.view.ViewGroup) {
            android.view.ViewGroup group = (android.view.ViewGroup) root;
            for (int i = 0; i < group.getChildCount(); i++) {
                TextInputLayout found = findTextInputLayout(group.getChildAt(i));
                if (found != null) return found;
            }
        }
        return null;
    }
}
