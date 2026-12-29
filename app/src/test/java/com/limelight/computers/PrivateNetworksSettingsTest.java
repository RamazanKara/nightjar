/** Settings restored before the native loader has checked providers and memberships. */
package com.limelight.computers;

import android.app.Application;
import android.app.Dialog;
import android.preference.Preference;
import android.preference.PreferenceFragment;
import android.preference.PreferenceManager;
import android.preference.SwitchPreference;
import android.view.View;

import androidx.appcompat.widget.SearchView;

import com.limelight.R;
import com.limelight.preferences.PreferenceConfiguration;
import com.limelight.preferences.StreamSettings;

import org.junit.After;
import org.junit.Test;
import org.junit.runner.RunWith;
import org.robolectric.Robolectric;
import org.robolectric.RobolectricTestRunner;
import org.robolectric.RuntimeEnvironment;
import org.robolectric.android.controller.ActivityController;
import org.robolectric.annotation.Config;
import org.robolectric.shadows.ShadowDialog;
import org.robolectric.shadows.ShadowLooper;

import java.util.concurrent.CompletableFuture;
import java.util.concurrent.TimeUnit;

import static org.junit.Assert.*;

@RunWith(RobolectricTestRunner.class)
@Config(sdk = 28, application = Application.class,
        shadows = com.limelight.PcViewLifecycleTest.NoNativeMoonBridge.class,
        instrumentedPackages = "com.limelight.nvstream.jni")
public class PrivateNetworksSettingsTest {
    private static ActivityController<StreamSettings> settings() {
        return Robolectric.buildActivity(StreamSettings.class,
                StreamSettings.intent(RuntimeEnvironment.getApplication(), "streaming", "private_networks")).setup();
    }

    private static PreferenceFragment current(StreamSettings screen) {
        ShadowLooper.idleMainLooper(150, TimeUnit.MILLISECONDS);
        return (PreferenceFragment) screen.getFragmentManager().findFragmentById(R.id.stream_settings);
    }

    @After public void clearProvider() {
        PrivateNetworks.loaded(false, false, false);
        ShadowLooper.idleMainLooper();
        assertFalse(PrivateNetworks.offered().hasObservers());
    }

    @Test public void providerFinishingAfterRestoreShowsAWorkingRowInPlace() throws Exception {
        try (var controller = settings()) {
            controller.recreate();
            StreamSettings screen = controller.get();
            PreferenceFragment fragment = current(screen);
            assertNull(fragment.getPreferenceScreen().findPreference("private_networks"));

            CompletableFuture.runAsync(() -> PrivateNetworks.loaded(true, false, false)).get(5, TimeUnit.SECONDS);
            assertSame(fragment, current(screen));
            Preference row = fragment.getPreferenceScreen().findPreference("private_networks");
            assertNotNull(row);
            assertTrue(row.getOnPreferenceClickListener().onPreferenceClick(row));
            Dialog dialog = ShadowDialog.getLatestDialog();
            assertEquals(View.VISIBLE, dialog.findViewById(R.id.network_tailscale).getVisibility());
            dialog.dismiss();
        }
    }

    @Test public void enableInternetPlayInTheDialogUpdatesTheSettingsRowAndAdd() {
        String key = PreferenceConfiguration.INTERNET_PLAY_PREF_STRING;
        var prefs = PreferenceManager.getDefaultSharedPreferences(RuntimeEnvironment.getApplication());
        prefs.edit().putBoolean(key, false).apply();
        PrivateNetworks.loaded(true, true, false);
        try (var controller = settings()) {
            PreferenceFragment fragment = current(controller.get());
            Preference row = fragment.findPreference("private_networks");
            assertTrue(row.getOnPreferenceClickListener().onPreferenceClick(row));
            Dialog dialog = ShadowDialog.getLatestDialog();
            View add = dialog.findViewById(R.id.network_add);
            assertFalse(add.isEnabled());
            dialog.findViewById(R.id.network_internet).performClick();
            assertTrue(prefs.getBoolean(key, false));
            assertTrue(((SwitchPreference) fragment.findPreference(key)).isChecked());
            assertTrue(add.isEnabled());
            dialog.dismiss();
        }
    }

    @Test public void openSearchFindsSavedMembershipsEvenWithoutProviders() {
        try (var controller = settings()) {
            StreamSettings screen = controller.get();
            ((SearchView) screen.findViewById(R.id.settings_search)).setQuery("tailscale", false);
            PreferenceFragment fragment = current(screen);
            PrivateNetworks.loaded(false, false, false);
            assertNull(current(screen).getPreferenceScreen().findPreference("search_result_private_networks"));

            PrivateNetworks.loaded(false, false, true);
            assertSame(fragment, current(screen));
            assertNotNull(fragment.getPreferenceScreen().findPreference("search_result_private_networks"));
        }
    }
}
