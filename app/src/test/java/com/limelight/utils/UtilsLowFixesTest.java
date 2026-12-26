/**
 * Focused regression tests for Wave 7 LOW findings in {@code com.limelight.utils}:
 * AAU-65 (single channel query and hoisted asset loaders) and AAU-66 (null system services).
 */
package com.limelight.utils;

import android.app.Activity;
import android.app.Application;
import android.content.ContentProvider;
import android.content.ContentValues;
import android.content.Context;
import android.content.ContextWrapper;
import android.content.DialogInterface;
import android.content.Intent;
import android.content.pm.PackageManager;
import android.content.pm.ProviderInfo;
import android.content.pm.ShortcutInfo;
import android.content.pm.ShortcutManager;
import android.database.Cursor;
import android.database.MatrixCursor;
import android.graphics.Bitmap;
import android.net.Uri;

import androidx.appcompat.app.AlertDialog;

import com.limelight.nvstream.http.ComputerDetails;
import com.limelight.nvstream.http.NvApp;
import com.limelight.nvstream.jni.MoonBridge;
import com.limelight.ui.ToolbarIconTintTest;

import org.junit.Test;
import org.junit.runner.RunWith;
import org.robolectric.Robolectric;
import org.robolectric.RobolectricTestRunner;
import org.robolectric.RuntimeEnvironment;
import org.robolectric.Shadows;
import org.robolectric.android.controller.ActivityController;
import org.robolectric.annotation.Config;
import org.robolectric.annotation.Implementation;
import org.robolectric.annotation.Implements;
import org.robolectric.shadows.ShadowAlertDialog;
import org.robolectric.shadows.ShadowContentResolver;
import org.robolectric.shadows.ShadowPackageManager;

import java.util.ArrayList;
import java.util.Collections;
import java.util.List;
import java.util.concurrent.atomic.AtomicInteger;

import static org.junit.Assert.*;

/** Regression tests for AAU-65 and AAU-66 in {@code com.limelight.utils}. */
@RunWith(RobolectricTestRunner.class)
@Config(sdk = 33, application = Application.class)
public class UtilsLowFixesTest {
    private static final class NullClipboardBridge implements ClipboardSync.Bridge {
        @Override public int start(String current) { return MoonBridge.CLIPBOARD_SYNC_ON; }
        @Override public int local(String text) { return MoonBridge.CLIPBOARD_COPY_SENT; }
        @Override public void recordHash(long hash) { }
        @Override public boolean isRecentHash(long hash) { return false; }
    }

    @Test
    public void aau65_tvChannelHelperQueriesChannelIdOnlyOnceOnRequest() {
        Application app = RuntimeEnvironment.getApplication();
        ShadowPackageManager spm = Shadows.shadowOf(app.getPackageManager());
        spm.setSystemFeature(PackageManager.FEATURE_LEANBACK, true);

        AtomicInteger channelQueries = new AtomicInteger();
        ContentProvider tvProvider = new ContentProvider() {
            @Override public boolean onCreate() { return true; }
            @Override public Cursor query(Uri uri, String[] projection, String selection, String[] selectionArgs, String sortOrder) {
                channelQueries.incrementAndGet();
                MatrixCursor cursor = new MatrixCursor(new String[] {"_id", "internal_provider_id"});
                cursor.addRow(new Object[] {77L, "tv-pc"});
                return cursor;
            }
            @Override public String getType(Uri uri) { return null; }
            @Override public Uri insert(Uri uri, ContentValues values) { return null; }
            @Override public int delete(Uri uri, String selection, String[] selectionArgs) { return 0; }
            @Override public int update(Uri uri, ContentValues values, String selection, String[] selectionArgs) { return 0; }
        };
        ProviderInfo info = new ProviderInfo();
        info.authority = "android.media.tv";
        tvProvider.attachInfo(app, info);
        ShadowContentResolver.registerProviderInternal("android.media.tv", tvProvider);

        try (ActivityController<ToolbarIconTintTest.Screen> controller =
                     Robolectric.buildActivity(ToolbarIconTintTest.Screen.class).setup()) {
            Activity activity = controller.get();
            ComputerDetails pc = new ComputerDetails();
            pc.uuid = "tv-pc";
            pc.name = "TV Host";

            TvChannelHelper helper = new TvChannelHelper(activity);
            helper.requestChannelOnHomeScreen(pc);

            assertEquals("requestChannelOnHomeScreen must query channelId only once", 1, channelQueries.get());
            Intent requested = Shadows.shadowOf(activity).getNextStartedActivityForResult().intent;
            assertNotNull(requested);
            assertEquals(77L, requested.getLongExtra("android.media.tv.extra.CHANNEL_ID", -1L));
        }
    }

    @Test
    public void aau65_frontendExporterDownloadMissingCoversRunsCleanlyWhenEmpty() {
        ComputerDetails pc = new ComputerDetails();
        pc.uuid = "fe-pc";
        pc.name = "FE";
        FrontendExporter exporter = new FrontendExporter(RuntimeEnvironment.getApplication(), pc);
        // Should return cleanly without hitting disk/network when no entries exist.
        exporter.downloadMissingCovers("unique-id");
    }

    public static final class NullServicesScreen extends ToolbarIconTintTest.Screen {
        @Override public Object getSystemService(String name) {
            if (SHORTCUT_SERVICE.equals(name) || CLIPBOARD_SERVICE.equals(name)) {
                return null;
            }
            return super.getSystemService(name);
        }
    }

    @Test
    public void aau66_shortcutHelperHostDetailsDialogAndAndroidClipboardSurviveNullSystemServices() {
        Context noServices = new ContextWrapper(RuntimeEnvironment.getApplication()) {
            @Override public Object getSystemService(String name) {
                if (Context.SHORTCUT_SERVICE.equals(name) || Context.CLIPBOARD_SERVICE.equals(name)) {
                    return null;
                }
                return super.getSystemService(name);
            }
        };

        ComputerDetails pc = new ComputerDetails();
        pc.uuid = "pc-uuid";
        pc.name = "Living Room";
        NvApp game = new NvApp("Halo", 42, false);
        Bitmap icon = Bitmap.createBitmap(8, 8, Bitmap.Config.ARGB_8888);

        ClipboardSync.AndroidClipboard clipboard = new ClipboardSync.AndroidClipboard(noServices);
        assertNull(clipboard.read());
        assertNull(clipboard.readClip());
        assertFalse(clipboard.write("hello"));

        ClipboardSync sync = new ClipboardSync(noServices, new NullClipboardBridge(), clipboard, msg -> { });
        sync.focusChanged(true);

        try (ActivityController<NullServicesScreen> controller =
                     Robolectric.buildActivity(NullServicesScreen.class).setup().visible()) {
            NullServicesScreen screen = controller.get();
            ShortcutHelper shortcuts = new ShortcutHelper(screen);
            assertFalse(shortcuts.createPinnedGameShortcut(pc, game, icon));
            shortcuts.reportGameLaunched(pc, game, "art-key");
            shortcuts.disableComputerShortcut(pc, "offline");
            shortcuts.disableAppShortcuts(pc, Collections.singletonList(game), "removed");
            shortcuts.enableAppShortcuts(pc, Collections.singletonList(game));

            HostDetailsDialog.show(screen, pc);
            android.app.Dialog shown = ShadowAlertDialog.getLatestDialog();
            assertTrue(shown instanceof AlertDialog);
            ((AlertDialog) shown).getButton(DialogInterface.BUTTON_NEUTRAL).performClick();
            shown.dismiss();
        } finally {
            icon.recycle();
        }
    }

    /** Counts the questions to the system's shortcut service. */
    @Implements(ShortcutManager.class)
    public static final class CountingShortcuts {
        static int asked;

        @Implementation
        protected List<ShortcutInfo> getDynamicShortcuts() {
            asked++;
            return new ArrayList<>();
        }

        @Implementation
        protected List<ShortcutInfo> getPinnedShortcuts() {
            asked++;
            return new ArrayList<>();
        }
    }

    @Test
    @Config(shadows = CountingShortcuts.class)
    public void aLargeLibraryAsksForTheShortcutsOnce() {
        ComputerDetails pc = new ComputerDetails();
        pc.uuid = "pc-uuid";
        List<NvApp> games = new ArrayList<>();
        for (int i = 1; i <= 500; i++) games.add(new NvApp("Game " + i, i, false));
        try (ActivityController<Activity> controller = Robolectric.buildActivity(Activity.class).setup()) {
            ShortcutHelper shortcuts = new ShortcutHelper(controller.get());
            CountingShortcuts.asked = 0;
            shortcuts.enableAppShortcuts(pc, games);
            assertEquals("the dynamic and the pinned ones", 2, CountingShortcuts.asked);
        }
    }
}
