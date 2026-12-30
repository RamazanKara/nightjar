/** The language row leads to the system's page on a phone and to Nightjar's own list on a TV. */
package com.limelight.preferences;

import android.app.Application;
import android.app.LocaleManager;
import android.content.Intent;
import android.content.pm.PackageManager;
import android.os.LocaleList;
import android.preference.PreferenceManager;
import android.provider.Settings;

import androidx.appcompat.app.AlertDialog;

import org.junit.Test;
import org.junit.runner.RunWith;
import org.robolectric.Robolectric;
import org.robolectric.RobolectricTestRunner;
import org.robolectric.RuntimeEnvironment;
import org.robolectric.annotation.Config;
import org.robolectric.shadows.ShadowDialog;

import static org.junit.Assert.*;
import static org.robolectric.Shadows.shadowOf;

@RunWith(RobolectricTestRunner.class)
@Config(sdk = 34, application = Application.class,
        shadows = com.limelight.PcViewLifecycleTest.NoNativeMoonBridge.class,
        instrumentedPackages = "com.limelight.nvstream.jni")
public class LanguagePreferenceTest {
    private final Application app = RuntimeEnvironment.getApplication();
    private final LocaleManager locales = app.getSystemService(LocaleManager.class);

    private void open(boolean tv, java.util.function.Consumer<LanguagePreference> check) {
        shadowOf(app.getPackageManager()).setSystemFeature(PackageManager.FEATURE_LEANBACK, tv);
        try (var controller = Robolectric.buildActivity(StreamSettings.class).setup()) {
            LanguagePreference row = (LanguagePreference) SettingsStructureTest.open(controller.get(), "app")
                    .getPreferenceScreen().findPreference(PreferenceConfiguration.LANGUAGE_PREF_STRING);
            while (shadowOf(app).getNextStartedActivity() != null) { }
            row.onClick();
            check.accept(row);
        }
    }

    @Test public void aTvPicksFromNightjarsOwnListAndChangesOnlyNightjar() {
        locales.setApplicationLocales(LocaleList.forLanguageTags("en-US"));
        open(true, row -> {
            assertNull(shadowOf(app).getNextStartedActivity());
            AlertDialog picker = (AlertDialog) ShadowDialog.getLatestDialog();
            int german = row.findIndexOfValue("de"), english = row.findIndexOfValue("en");
            assertEquals(english, picker.getListView().getCheckedItemPosition());
            picker.getListView().performItemClick(null, german, german);
            org.robolectric.shadows.ShadowLooper.idleMainLooper();
            assertEquals("de", locales.getApplicationLocales().toLanguageTags());
            // The system keeps the choice; a stored one would be put back over it at the next start.
            assertEquals(PreferenceConfiguration.DEFAULT_LANGUAGE, PreferenceManager.getDefaultSharedPreferences(app)
                    .getString(PreferenceConfiguration.LANGUAGE_PREF_STRING, PreferenceConfiguration.DEFAULT_LANGUAGE));
            row.callChangeListener(PreferenceConfiguration.DEFAULT_LANGUAGE);
            assertTrue(locales.getApplicationLocales().isEmpty());
        });
    }

    @Test public void aPhoneKeepsTheSystemsPage() {
        open(false, row -> {
            Intent page = shadowOf(app).getNextStartedActivity();
            assertNotNull(page);
            assertEquals(Settings.ACTION_APP_LOCALE_SETTINGS, page.getAction());
        });
    }
}
