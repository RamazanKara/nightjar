package com.limelight.preferences;

import android.app.Application;
import android.content.Context;
import android.content.pm.PackageManager;
import android.preference.PreferenceGroup;
import android.preference.PreferenceManager;
import android.preference.PreferenceScreen;

import org.junit.After;
import org.junit.Test;
import org.junit.runner.RunWith;
import org.robolectric.Robolectric;
import org.robolectric.RuntimeEnvironment;
import org.robolectric.android.controller.ActivityController;
import org.robolectric.annotation.Config;

import java.util.ArrayList;
import java.util.List;
import java.util.LinkedHashSet;
import java.util.Set;

import static com.limelight.preferences.SettingsStructureTest.keys;
import static com.limelight.preferences.SettingsStructureTest.open;
import static org.robolectric.Shadows.shadowOf;

/**
 * How many rows Settings shows at the defaults with every More row open, per section the list of sections shows: the
 * number the settings-simplification work counts (134 before rows that can do nothing were left out). A touch-screen device
 * with nothing attached that does not fold, on a chip Chipset tuning does not tune. Set NIGHTJAR_ROW_COUNTS to print them
 * by section.
 */
@RunWith(org.robolectric.RobolectricTestRunner.class)
@Config(sdk = 28, qualifiers = "en", application = Application.class,
        shadows = com.limelight.PcViewLifecycleTest.NoNativeMoonBridge.class,
        instrumentedPackages = "com.limelight.nvstream.jni")
public class SettingsRowCountTest {
    private static Context context() {
        return RuntimeEnvironment.getApplication();
    }

    @After
    public void clear() {
        PreferenceManager.getDefaultSharedPreferences(context()).edit().clear().commit();
        context().getSharedPreferences("SettingsScreenState", Context.MODE_PRIVATE).edit().clear().commit();
    }

    /** Upper budget for default rows shown so accidental un-gating fails without colliding on every single new setting. */
    static final int ROWS_AT_DEFAULTS_MIN = 100;
    static final int ROWS_AT_DEFAULTS_MAX = 155;

    @Test
    @Config(qualifiers = "en-television")
    public void tvShowsWakeRelayOnlyInTheGitHubBuild() {
        try (ActivityController<StreamSettings> controller = Robolectric.buildActivity(StreamSettings.class).setup()) {
            PreferenceScreen screen = open(controller.get(), "streaming").getPreferenceScreen();
            org.junit.Assert.assertEquals(com.limelight.BuildConfig.WAKE_RELAY_HOST,
                    screen.findPreference(SettingsCatalogGen.WAKE_RELAY_PREF_STRING) != null);
        }
    }

    /** Google Play updates its own copy: neither update switch shows there. */
    @Test
    public void betaReleasesShowsOnlyWhereNightjarUpdatesItself() {
        for (String installer : new String[]{null, "com.android.vending"}) {
            context().getPackageManager().setInstallerPackageName(context().getPackageName(), installer);
            boolean shown = com.limelight.update.UpdateFlow.isAvailable(context());
            org.junit.Assert.assertEquals(installer == null && com.limelight.BuildConfig.GITHUB_UPDATES, shown);
            try (ActivityController<StreamSettings> controller = Robolectric.buildActivity(StreamSettings.class).setup()) {
                PreferenceScreen screen = open(controller.get(), "app").getPreferenceScreen();
                for (String key : new String[]{com.limelight.update.UpdatePrefs.AUTO_CHECK_PREF_STRING,
                        com.limelight.update.UpdatePrefs.BETA_PREF_STRING}) {
                    org.junit.Assert.assertEquals(key + " from " + installer, shown, screen.findPreference(key) != null);
                }
            }
        }
    }

    @Test
    public void rowCountsAtTheDefaults() {
        boolean print = System.getenv("NIGHTJAR_ROW_COUNTS") != null;
        shadowOf(context().getPackageManager()).setSystemFeature(PackageManager.FEATURE_TOUCHSCREEN, true);
        ActivityController<StreamSettings> built = Robolectric.buildActivity(StreamSettings.class);
        built.get().devices = SettingsHideTest.NOTHING_ATTACHED;
        try (ActivityController<StreamSettings> controller = built.setup()) {
            StreamSettings screen = controller.get();
            Set<String> unique = new LinkedHashSet<>();
            for (String section : StreamSettings.SECTIONS.keySet()) {
                if (!listed(screen, section)) {
                    if (print) System.out.println("ROWS " + section + " not listed");
                    continue;
                }
                StreamSettings.SettingsFragment fragment = open(screen, section);
                List<String> rows = new ArrayList<>();
                PreferenceScreen list = fragment.getPreferenceScreen();
                for (int i = 0; i < list.getPreferenceCount(); i++) {
                    for (String key : keys((PreferenceGroup) list.getPreference(i))) {
                        if (!key.startsWith(StreamSettings.MORE_PREFIX)) rows.add(key);
                    }
                }
                unique.addAll(rows);
                if (print) System.out.println("ROWS " + section + " " + rows.size() + " " + rows);
            }
            org.junit.Assert.assertFalse(unique.contains(SettingsCatalogGen.WAKE_RELAY_PREF_STRING));
            org.junit.Assert.assertFalse(unique.contains(SettingRules.HUD_CUSTOMIZE));
            org.junit.Assert.assertFalse(unique.contains(SettingRules.STEAMGRIDDB));
            org.junit.Assert.assertFalse(unique.contains(SettingRules.IGDB_ID));
            org.junit.Assert.assertFalse(unique.contains(SettingRules.IGDB_SECRET));
            org.junit.Assert.assertTrue(unique.contains(PreferenceConfiguration.MIC_INPUT_DEVICE_PREF_STRING));
            int total = unique.size();
            if (print) System.out.println("ROWS total " + total);
            org.junit.Assert.assertTrue(
                    "rows shown at the defaults (" + total + ") outside budget ["
                            + ROWS_AT_DEFAULTS_MIN + ", " + ROWS_AT_DEFAULTS_MAX + "]",
                    total >= ROWS_AT_DEFAULTS_MIN && total <= ROWS_AT_DEFAULTS_MAX);
        }
    }

    /** Whether the list of sections shows it: Debug only on request. */
    private static boolean listed(StreamSettings screen, String section) {
        return !"debug".equals(section) || screen.debugListed();
    }
}
