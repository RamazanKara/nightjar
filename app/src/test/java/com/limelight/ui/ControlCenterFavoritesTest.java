/** A saved first page uses the live offers, including changes while the menu stays open. */
package com.limelight.ui;

import android.app.Activity;
import android.app.Application;
import android.preference.PreferenceManager;

import com.limelight.R;
import com.limelight.backup.ClientBackupManager;
import com.limelight.nativeapi.NativePrivacyCurtain;
import org.robolectric.RuntimeEnvironment;
import com.limelight.nvstream.http.NvApp;

import org.junit.Test;
import org.junit.runner.RunWith;
import org.robolectric.Robolectric;
import org.robolectric.RobolectricTestRunner;
import org.robolectric.annotation.Config;

import java.util.ArrayList;
import java.util.List;

import static com.limelight.ui.StreamMenu.Item.*;
import static org.junit.Assert.*;

@RunWith(RobolectricTestRunner.class)
@Config(sdk = 29, application = Application.class, qualifiers = "w800dp-h600dp")
public class ControlCenterFavoritesTest {
    @Test public void swapsAndRemovesWithTheSharedModel() throws Exception {
        ControlCenterFavorites row = new ControlCenterFavorites("row:keyboard,overlay,more,future", 1, "keyboard", true);
        assertEquals(List.of("overlay", "keyboard"), row.pins);
        assertTrue(row.compact);
        assertFalse(row.automatic);
        assertEquals(List.of("overlay"), new ControlCenterFavorites("row:overlay,keyboard", 1, "", null).pins);
        assertTrue(new ControlCenterFavorites("", null, null, null).automatic);
    }

    @Test public void futurePinsSurviveEditingLayoutAndEncryptedBackup() throws Exception {
        var edited = new ControlCenterFavorites("row:keyboard,future,overlay", 0, "screenshot", null);
        var compact = new ControlCenterFavorites(edited.saved, null, null, true);
        assertEquals(List.of("screenshot", "overlay"), compact.pins);
        assertEquals("compact:screenshot,future,overlay", compact.saved);
        var app = RuntimeEnvironment.getApplication();
        var prefs = PreferenceManager.getDefaultSharedPreferences(app);
        var backup = new ClientBackupManager(app);
        char[] password = "test passphrase".toCharArray();
        prefs.edit().putString(ControlCenterFavorites.FAVORITES_KEY, compact.saved).commit();
        try {
            String file = backup.exportEncrypted(password, false);
            prefs.edit().remove(ControlCenterFavorites.FAVORITES_KEY).commit();
            backup.restoreEncrypted(file, password, false);
            assertEquals(compact.saved, ControlCenterFavorites.read(app).saved);
        } finally {
            prefs.edit().remove(ControlCenterFavorites.FAVORITES_KEY).commit();
        }
    }

    /** The shared choices also hold desktop actions. Those the Android menu has need a name here. */
    @Test public void everyActionOfThisMenuHasANameInTheEditor() throws Exception {
        var labels = StreamMenuModel.labels();
        var row = new ControlCenterFavorites("row:cover_controls", null, null, null);
        assertEquals(List.of("cover_controls"), row.pins);
        assertEquals(R.string.cover_controls, ControlCenterFavorites.title("cover_controls", labels));
        var here = new ArrayList<String>();
        for (StreamMenu.Item item : StreamMenu.Item.values()) here.add(StreamMenuCatalog.id(item));
        var unnamed = new ArrayList<String>();
        for (String id : row.choices) {
            if (here.contains(id) && ControlCenterFavorites.title(id, labels) == 0) unnamed.add(id);
        }
        assertEquals("both belong to Quality", List.of("rate_change", "automatic_bitrate"), unnamed);
    }

    @Test @Config(sdk = 34)
    public void coverPinDoesNotDependOnTheHingeSensor() {
        try (var controller = Robolectric.buildActivity(Activity.class).setup().visible()) {
            Activity activity = controller.get();
            activity.setTheme(R.style.StreamTheme);
            var prefs = PreferenceManager.getDefaultSharedPreferences(activity);
            var pm = org.robolectric.Shadows.shadowOf(activity.getPackageManager());
            String hinge = android.content.pm.PackageManager.FEATURE_SENSOR_HINGE_ANGLE;
            var state = StreamMenuTestSupport.options("rubylight-serverinfo.xml", NvApp.Role.STREAM);
            state.canSendInput = true;
            for (boolean sensor : new boolean[]{false, true}) {
                pm.setSystemFeature(hinge, sensor);
                state.coverAvailable = !sensor;
                assertEquals(!sensor, StreamMenuTestSupport.items(StreamMenu.mainPage(state)).contains(COVER_CONTROLS));
                prefs.edit().putString(ControlCenterFavorites.FAVORITES_KEY, "row:keyboard").commit();
                ControlCenterFavorites.show(activity);
                var sheet = (ActionSheet) org.robolectric.shadows.ShadowDialog.getLatestDialog();
                try {
                    var root = sheet.getWindow().getDecorView();
                    var rows = new ArrayList<android.view.View>();
                    root.findViewsWithText(rows, "1. ", android.view.View.FIND_VIEWS_WITH_TEXT);
                    assertTrue(rows.get(0).performClick());
                    rows.clear();
                    root.findViewsWithText(rows, activity.getString(R.string.cover_controls),
                            android.view.View.FIND_VIEWS_WITH_TEXT);
                    assertTrue(rows.get(0).performClick());
                    assertEquals(List.of("cover_controls"), ControlCenterFavorites.read(activity).pins);
                } finally {
                    sheet.dismiss();
                    prefs.edit().remove(ControlCenterFavorites.FAVORITES_KEY).commit();
                }
            }
        }
    }

    private static void assertCurtain(StreamMenu menu, boolean active, String words) {
        menu.refresh();
        var pin = (TileGrid.Tile) menu.row(PRIVACY_CURTAIN);
        assertEquals(active, pin.isChecked());
        assertEquals(words, pin.state().toString());
        assertTrue(pin.getContentDescription().toString().contains(words));
    }

    @Test public void visibleActionsRunAndMissingOnesReturnWithoutAReset() {
        try (var controller = Robolectric.buildActivity(Activity.class).setup().visible()) {
            Activity activity = controller.get();
            activity.setTheme(R.style.StreamTheme);
            var prefs = PreferenceManager.getDefaultSharedPreferences(activity);
            String saved = "compact:microphone,onscreen_controls,privacy_curtain";
            prefs.edit().putString(ControlCenterFavorites.FAVORITES_KEY, saved).commit();
            try {
                var state = StreamMenuTestSupport.options("rubylight-serverinfo.xml", NvApp.Role.STREAM);
                state.canSendInput = true;
                var chosen = new ArrayList<StreamMenu.Item>();
                StreamMenu menu = new StreamMenu(activity, () -> state, chosen::add);
                menu.show();
                assertTrue(menu.sheet().compactFirstPage);
                assertNull(menu.row(KEYBOARD));
                assertNull(menu.row(PRIVACY_CURTAIN));
                assertNull(menu.row(MICROPHONE));
                assertNotNull(menu.row(DISCONNECT));
                assertNotNull(menu.row(MORE));
                menu.row(ONSCREEN_CONTROLS).performClick();
                assertEquals(List.of(ONSCREEN_CONTROLS), chosen);
                state.microphoneOffered = true;
                state.privacyCurtainOffered = true;
                menu.refresh();
                assertNotNull(menu.row(MICROPHONE));
                assertFalse(menu.row(PRIVACY_CURTAIN).isEnabled());
                assertCurtain(menu, false, activity.getString(R.string.stream_privacy_curtain_checking));
                state.privacyCurtainUnread = true;
                assertCurtain(menu, false, activity.getString(R.string.stream_privacy_curtain_unread));
                state.privacyCurtainUnread = false;
                var blank = NativePrivacyCurtain.Mode.BLANK;
                state.privacyCurtainStatus = new NativePrivacyCurtain.Status(blank, true, false, true, 1, 2, false);
                assertCurtain(menu, false, activity.getString(R.string.stream_privacy_curtain_count, 1, 2));
                state.privacyCurtainStatus = new NativePrivacyCurtain.Status(blank, true, true, true, 2, 2, true);
                assertCurtain(menu, false, activity.getString(R.string.stream_privacy_curtain_dismissed));
                state.privacyCurtainStatus = new NativePrivacyCurtain.Status(blank, true, false, true, 1);
                assertCurtain(menu, true, activity.getString(R.string.stream_privacy_curtain_blank));
                state.privacyCurtainStatus = new NativePrivacyCurtain.Status(blank, true, false, true, 2, 2, false);
                assertCurtain(menu, false, activity.getString(R.string.stream_privacy_curtain_unconfirmed));
                assertFalse(menu.row(PRIVACY_CURTAIN).getContentDescription().toString().contains(
                        activity.getString(R.string.stream_privacy_curtain_count, 2, 2)));
                state.privacyCurtainStatus = new NativePrivacyCurtain.Status(blank, true, false, true, 2, 2, true);
                assertCurtain(menu, true, activity.getString(R.string.stream_privacy_curtain_count, 2, 2));
                assertEquals(saved, prefs.getString(ControlCenterFavorites.FAVORITES_KEY, ""));
                menu.sheet().dismiss();
            } finally {
                prefs.edit().remove(ControlCenterFavorites.FAVORITES_KEY).commit();
            }
        }
    }
}
