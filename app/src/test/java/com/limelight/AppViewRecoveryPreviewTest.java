/** Per-PC library previews from actual grid selection, permission and connection transitions. */
package com.limelight;

import static com.limelight.AppViewRecoveryTest.EMPTY;
import static com.limelight.AppViewRecoveryTest.PAIRED;
import static com.limelight.AppViewRecoveryTest.catalogue;
import static com.limelight.AppViewRecoveryTest.library;
import static com.limelight.AppViewRecoveryTest.press;
import static org.junit.Assert.assertEquals;
import static org.junit.Assert.assertFalse;
import static org.junit.Assert.assertTrue;

import android.app.Application;
import android.graphics.Rect;
import android.preference.PreferenceManager;
import android.util.DisplayMetrics;
import android.view.KeyEvent;
import android.view.View;

import com.limelight.AppViewRecoveryTest.Feed;
import com.limelight.AppViewRecoveryTest.Library;
import com.limelight.nvstream.http.ComputerDetails;
import com.limelight.ui.AppTheme;
import com.limelight.ui.ScreenShots;

import org.junit.After;
import org.junit.Before;
import org.junit.Test;
import org.junit.runner.RunWith;
import org.robolectric.RobolectricTestRunner;
import org.robolectric.RuntimeEnvironment;
import org.robolectric.annotation.Config;
import org.robolectric.annotation.GraphicsMode;
import org.robolectric.shadows.ShadowDialog;

import java.io.File;
import java.io.IOException;

@RunWith(RobolectricTestRunner.class)
@GraphicsMode(GraphicsMode.Mode.NATIVE)
@Config(sdk = 34, application = Application.class, shadows = PcViewLifecycleTest.NoNativeMoonBridge.class,
        instrumentedPackages = "com.limelight.nvstream.jni")
public class AppViewRecoveryPreviewTest {
    private File directory;

    @Before public void captures() {
        directory = ScreenShots.directory("library");
    }

    @After public void restore() {
        PreferenceManager.getDefaultSharedPreferences(RuntimeEnvironment.getApplication())
                .edit().remove(AppTheme.HIGH_CONTRAST).remove(AppTheme.THEME).commit();
        RuntimeEnvironment.setFontScale(1f);
    }

    private void capture(Library screen, String name) throws IOException {
        DisplayMetrics size = screen.getResources().getDisplayMetrics();
        ScreenShots.capture(screen, size.widthPixels, size.heightPixels, new File(directory, name + ".png"));
    }

    private void captureMenu(Library screen, String name) throws IOException {
        DisplayMetrics size = screen.getResources().getDisplayMetrics();
        android.app.Dialog sheet = ShadowDialog.getLatestDialog();
        assertTrue(sheet.isShowing());
        ScreenShots.capture(screen, sheet, size.widthPixels, size.heightPixels, new File(directory, name + ".png"));
        sheet.dismiss();
        org.robolectric.Shadows.shadowOf(android.os.Looper.getMainLooper()).idle();
    }

    private static void loadCovers(Feed feed) throws IOException {
        for (int id = 1; id <= 10; id++) {
            try (var stream = feed.screen.getAssets().open("demo/art/" + id + ".jpg")) {
                feed.covers.put(id, android.graphics.BitmapFactory.decodeStream(stream));
            }
        }
    }

    @Test @Config(qualifiers = "w393dp-h851dp-port-notnight-xhdpi")
    public void launcherTiles() throws Exception {
        try (var controller = library()) {
            Library screen = controller.get();
            Feed feed = new Feed(screen);
            loadCovers(feed);
            feed.covers.keySet().removeAll(java.util.List.of(1, 2, 3));
            feed.answer(catalogue(6).replace("Racing Game", "Steam Big Picture")
                    .replace("Open World", "Playnite (Fullscreen)"));
            capture(screen, "playnite-android");
        }
    }

    @Test @Config(qualifiers = "w393dp-h851dp-port-notnight-xhdpi")
    public void artMenusAndNewGames() throws Exception {
        try (var controller = library()) {
            Library screen = controller.get();
            Feed feed = new Feed(screen);
            loadCovers(feed);
            feed.answer(catalogue(3));
            capture(screen, "covers-day");
            assertTrue(screen.findViewById(R.id.library_options).performClick());
            captureMenu(screen, "covers-options");
            assertTrue(feed.grid.getChildAt(0).findViewById(R.id.grid_more).performClick());
            captureMenu(screen, "covers-game-menu");
            feed.answer(catalogue(10));
            capture(screen, "covers-gallery");
            feed.pc.runningGameId = 2;
            feed.answer(catalogue(3));
            capture(screen, "covers-running");
        }
    }

    @Test @Config(qualifiers = "w1280dp-h800dp-land-night-mdpi")
    public void largeLibraryAndSearch() throws Exception {
        PreferenceManager.getDefaultSharedPreferences(RuntimeEnvironment.getApplication())
                .edit().putString(AppTheme.THEME, AppTheme.THEME_OLED_BLACK).commit();
        try (var controller = library()) {
            Library screen = controller.get();
            Feed feed = new Feed(screen);
            loadCovers(feed);
            feed.offerWork();
            capture(screen, "large-oled-games");
            feed.answer(catalogue(10));
            screen.openLibrarySearch();
            capture(screen, "large-oled-search");
            assertTrue(screen.findViewById(R.id.home_search_close).performClick());
            capture(screen, "large-oled-gallery");
        } finally {
            com.limelight.nativeapi.KnownCapabilities.forget("studio");
        }
    }

    @Test @Config(qualifiers = "w960dp-h540dp-land-television-night-xhdpi")
    public void tvActions() throws Exception {
        try (var controller = library()) {
            Library screen = controller.get();
            Feed feed = new Feed(screen);
            feed.offerWork();
            ScreenShots.fit(screen, 1920, 1080);
            assertTrue(feed.grid.requestFocusFromTouch());
            feed.grid.setSelection(1);
            ScreenShots.fit(screen, 1920, 1080);
            press(screen, KeyEvent.KEYCODE_DPAD_RIGHT);
            org.robolectric.Shadows.shadowOf(android.os.Looper.getMainLooper()).idleFor(java.time.Duration.ofMillis(32));
            capture(screen, "tv-actions");
            screen.openLibrarySearch();
            capture(screen, "tv-actions-search");
        } finally {
            com.limelight.nativeapi.KnownCapabilities.forget("studio");
        }
    }

    private void paired(String name, float scale, boolean search) throws Exception {
        RuntimeEnvironment.setFontScale(scale);
        try (var controller = library()) {
            Library screen = controller.get();
            Feed feed = new Feed(screen);
            feed.pc.caps = com.limelight.nvstream.http.TestHosts.fixture("rubylight-serverinfo.xml");
            feed.answer(PAIRED);
            capture(screen, name);
            assertEquals(2, feed.grid.getCount());
            if (search) {
                assertTrue(screen.findViewById(R.id.home_search).performClick());
                android.widget.EditText field = screen.findViewById(R.id.home_search_field);
                field.setText("Redline");
                capture(screen, name + "-search");
                assertTrue(screen.findViewById(R.id.library_retry).performClick());
                capture(screen, name + "-recovered");
            }
        }
    }

    @Test @Config(qualifiers = "w393dp-h851dp-port-notnight-xhdpi")
    public void pairedDay() throws Exception { paired("paired-day", 1f, true); }

    @Test @Config(qualifiers = "w412dp-h915dp-port-night-xhdpi")
    public void pairedNight() throws Exception { paired("paired-night", 1f, false); }

    @Test @Config(qualifiers = "de-w393dp-h851dp-port-notnight-xhdpi")
    public void pairedDe() throws Exception { paired("paired-de", 2f, true); }

    @Test @Config(qualifiers = "de-w851dp-h393dp-land-night-xhdpi")
    public void pairedLandscape() throws Exception { paired("paired-de-land", 2f, false); }

    @Test @Config(qualifiers = "de-w320dp-h640dp-port-notnight-xhdpi")
    public void narrowLargeText() throws Exception {
        RuntimeEnvironment.setFontScale(2f);
        try (var controller = library()) {
            Library screen = controller.get();
            Feed feed = new Feed(screen);
            feed.pc.name = "Arbeitszimmer und Wohnzimmer";
            feed.answer(catalogue(10).replace("Desktop", "Der längste Titel in der Bibliothek"));
            capture(screen, "paired-de-narrow");
            View refresh = screen.findViewById(R.id.library_refresh);
            assertTrue(refresh.getWidth() >= 96);
            assertTrue(feed.grid.getChildAt(0).findViewById(R.id.grid_more).getWidth() >= 96);
        }
    }

    @Test @Config(qualifiers = "ja-w960dp-h540dp-land-night-xhdpi")
    public void handheldLargeText() throws Exception {
        RuntimeEnvironment.setFontScale(2f);
        try (var controller = library()) {
            Library screen = controller.get();
            Feed feed = new Feed(screen);
            feed.offerWork();
            feed.answer(PAIRED.replace("Desktop", "デスクトップ").replace("Remote Monitor", "リモートモニター"));
            capture(screen, "paired-ja-large");
            screen.openLibrarySearch();
            capture(screen, "paired-ja-large-search");
        } finally {
            com.limelight.nativeapi.KnownCapabilities.forget("studio");
        }
    }

    @Test @Config(qualifiers = "ja-w960dp-h540dp-land-night-xhdpi")
    public void pairedHandheld() throws Exception { paired("paired-ja-handheld", 1f, false); }

    @Test @Config(qualifiers = "w960dp-h540dp-land-television-night-xhdpi")
    public void pairedTv() throws Exception { paired("paired-tv", 1f, false); }

    @Test @Config(qualifiers = "w393dp-h851dp-port-night-xhdpi")
    public void phoneLoadingOfflineEmptyAndSaved() throws Exception {
        try (var controller = library()) {
            Library screen = controller.get();
            Feed feed = new Feed(screen);
            capture(screen, "phone-library-loading");
            feed.offline(true);
            capture(screen, "phone-library-wake");
            feed.pc.state = ComputerDetails.State.ONLINE;
            feed.answer(EMPTY);
            capture(screen, "phone-library-empty");
            feed.press();
            feed.answer(AppViewLifecycleTest.LIBRARY);
            feed.offline(true);
            capture(screen, "phone-library-saved");
            assertTrue(screen.findViewById(R.id.library_status_banner).isShown());
            assertFalse(screen.findViewById(R.id.library_resume).isShown());
        }
    }

    @Test @Config(qualifiers = "de-w360dp-h640dp-port-notnight-xhdpi")
    public void narrowPhonePermission() throws Exception {
        RuntimeEnvironment.setFontScale(2f);
        try (var controller = library()) {
            Library screen = controller.get();
            Feed feed = new Feed(screen);
            feed.pc.permission = 0;
            feed.answer(EMPTY);
            capture(screen, "phone-library-de-large-denied");
            View last = screen.findViewById(R.id.console_empty_hosts);
            last.requestRectangleOnScreen(new Rect(0, 0, last.getWidth(), last.getHeight()), true);
            capture(screen, "phone-library-de-large-actions");
            feed.press();
            assertEquals(1, feed.checks);
            feed.pc.permission = ComputerDetails.PERMISSION_LIST;
            feed.answer(AppViewLifecycleTest.LIBRARY);
            feed.pc.permission = 0;
            feed.callback.notifyComputerUpdated(feed.pc);
            capture(screen, "phone-library-de-large-saved-denied");
            View refresh = screen.findViewById(R.id.library_retry_banner);
            assertEquals(screen.getString(R.string.library_refresh), refresh.getContentDescription());
            assertTrue(feed.grid.getHeight() > feed.grid.getPaddingBottom() + feed.grid.getPaddingTop());
            assertTrue(refresh.performClick());
            assertEquals(2, feed.checks);
        }
    }

    @Test @Config(qualifiers = "w960dp-h540dp-land-night-xhdpi")
    public void handheldFailureAndRefresh() throws Exception {
        try (var controller = library()) {
            Library screen = controller.get();
            Feed feed = new Feed(screen);
            feed.callback.notifyAppListUpdated(feed.pc, false);
            ScreenShots.fit(screen, 1920, 1080);
            assertTrue(screen.findViewById(R.id.library_retry).requestFocusFromTouch());
            capture(screen, "handheld-library-failed");
            press(screen, KeyEvent.KEYCODE_DPAD_CENTER);
            assertEquals(1, feed.polls);
            feed.answer(EMPTY);
            capture(screen, "handheld-library-empty");
            feed.answer(AppViewLifecycleTest.LIBRARY);
            feed.offline(false);
            capture(screen, "handheld-library-saved");
        }
    }

    @Test @Config(qualifiers = "w960dp-h540dp-land-television-night-xhdpi")
    public void tvFocusAndRecovery() throws Exception {
        PreferenceManager.getDefaultSharedPreferences(RuntimeEnvironment.getApplication())
                .edit().putBoolean(AppTheme.HIGH_CONTRAST, true).commit();
        try (var controller = library()) {
            Library screen = controller.get();
            Feed feed = new Feed(screen);
            feed.pc.permission = 0;
            feed.answer(EMPTY);
            ScreenShots.fit(screen, 1920, 1080);
            assertTrue(screen.findViewById(R.id.shell_pcs).requestFocusFromTouch());
            press(screen, KeyEvent.KEYCODE_DPAD_DOWN);
            assertTrue(screen.findViewById(R.id.library_retry).isFocused());
            capture(screen, "tv-library-denied");
            press(screen, KeyEvent.KEYCODE_DPAD_CENTER);
            assertEquals(1, feed.checks);
            feed.pc.permission = ComputerDetails.PERMISSION_LIST;
            feed.answer(EMPTY);
            capture(screen, "tv-library-empty");
            feed.answer(AppViewLifecycleTest.LIBRARY);
            feed.offline(false);
            assertTrue(screen.findViewById(R.id.library_retry_banner).requestFocusFromTouch());
            feed.offline(false);
            assertTrue(screen.findViewById(R.id.library_retry_banner).isFocused());
            capture(screen, "tv-library-saved");
            press(screen, KeyEvent.KEYCODE_DPAD_DOWN);
            assertTrue(feed.grid.isFocused());
            press(screen, KeyEvent.KEYCODE_DPAD_UP);
            assertTrue(screen.findViewById(R.id.library_retry_banner).isFocused());
        }
    }
}
