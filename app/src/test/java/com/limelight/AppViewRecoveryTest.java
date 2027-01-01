/** Per-PC library recovery through the real poll callbacks and action buttons, with no network. */
package com.limelight;

import static com.limelight.nativeapi.NativeApiFixtures.classicHost;
import static com.limelight.AppViewLifecycleTest.sheetRow;
import static org.junit.Assert.assertEquals;
import static org.junit.Assert.assertFalse;
import static org.junit.Assert.assertNotNull;
import static org.junit.Assert.assertNull;
import static org.junit.Assert.assertTrue;
import static org.robolectric.Shadows.shadowOf;

import android.app.Application;
import android.content.Intent;
import android.content.ServiceConnection;
import android.graphics.Bitmap;
import android.os.Looper;
import android.preference.PreferenceManager;
import android.view.KeyEvent;
import android.view.View;
import android.widget.GridView;
import android.widget.ImageView;
import android.widget.TextView;

import com.limelight.computers.ComputerManagerListener;
import com.limelight.computers.ComputerManagerService;
import com.limelight.console.ConsoleHomeActivity;
import com.limelight.console.HomeSettings;
import com.limelight.grid.AppGridAdapter;
import com.limelight.grid.assets.CachedAppAssetLoader;
import com.limelight.grid.assets.MemoryAssetLoader;
import com.limelight.nativeapi.KnownCapabilities;
import com.limelight.nativeapi.NativeApiFixtures;
import com.limelight.nvstream.http.ComputerDetails;
import com.limelight.nvstream.http.NvApp;
import com.limelight.nvstream.http.PairingManager;
import com.limelight.preferences.PreferenceConfiguration;
import com.limelight.ui.AdaptiveGridView;
import com.limelight.ui.ScreenShots;

import org.junit.Test;
import org.junit.runner.RunWith;
import org.robolectric.Robolectric;
import org.robolectric.RobolectricTestRunner;
import org.robolectric.RuntimeEnvironment;
import org.robolectric.android.controller.ActivityController;
import org.robolectric.annotation.Config;
import org.robolectric.shadows.ShadowDialog;
import org.robolectric.util.ReflectionHelpers;

import java.time.Duration;
import java.util.concurrent.CountDownLatch;
import java.util.concurrent.TimeUnit;

@RunWith(RobolectricTestRunner.class)
@Config(sdk = 28, application = Application.class, shadows = PcViewLifecycleTest.NoNativeMoonBridge.class,
        instrumentedPackages = "com.limelight.nvstream.jni")
public class AppViewRecoveryTest {
    static final String EMPTY = "<root status_code=\"200\"></root>";
    static final String PAIRED = "<root status_code=\"200\">"
            + "<App><AppTitle>Desktop</AppTitle><ID>1</ID></App>"
            + "<App><AppTitle>Remote Monitor</AppTitle><ID>2147483505</ID></App></root>";

    static String catalogue(int count) {
        String[] titles = {"Desktop", "Racing Game", "Open World", "Space Sim", "Puzzle Night", "Retro Arcade",
                "Strategy", "Music Studio", "Ocean Explorer", "Skybound"};
        StringBuilder xml = new StringBuilder("<root status_code=\"200\">");
        for (int i = 0; i < count; i++) {
            xml.append("<App><AppTitle>").append(titles[i]).append("</AppTitle><ID>")
                    .append(i + 1).append("</ID></App>");
        }
        return xml.append("</root>").toString();
    }

    public static class Library extends AppView {
        int binds;
        final CountDownLatch wake = new CountDownLatch(1);
        @Override public boolean bindService(Intent intent, ServiceConnection connection, int flags) {
            binds++;
            return true;
        }
        @Override public void unbindService(ServiceConnection connection) { }
        @Override protected void sendWake(ComputerDetails pc) { wake.countDown(); }
    }

    static ActivityController<Library> library() {
        Intent intent = new Intent(RuntimeEnvironment.getApplication(), Library.class)
                .putExtra(AppView.UUID_EXTRA, "studio").putExtra(AppView.NAME_EXTRA, "Studio PC");
        return Robolectric.buildActivity(Library.class, intent).setup().visible();
    }

    static final class Feed {
        final ComputerDetails pc = classicHost("studio", "Studio PC");
        final Library screen;
        final GridView grid;
        final java.util.Map<Integer, Bitmap> covers = new java.util.HashMap<>();
        ComputerManagerListener callback;
        int polls, checks, starts, stops;

        Feed(Library screen) {
            this.screen = screen;
            screen.computer = new ComputerDetails(pc);
            screen.appGridAdapter = new AppGridAdapter(screen, pc, "test", false);
            // Explicitly model missing artwork. Never queue a download from the fixture address.
            ReflectionHelpers.setField(screen.appGridAdapter, "loader",
                    new CachedAppAssetLoader(pc, 1, null, new MemoryAssetLoader(), null, null) {
                        @Override public void queueCacheLoad(NvApp app) { }
                        @Override public boolean populateImageView(NvApp app, ImageView image, TextView label) {
                            Bitmap art = covers.get(app.getAppId());
                            image.setImageBitmap(art);
                            label.setText(app.getAppName());
                            label.setVisibility(art == null ? View.VISIBLE : View.GONE);
                            return art != null;
                        }
                    });
            ComputerManagerService manager = new ComputerManagerService();
            screen.managerBinder = manager.new ComputerManagerBinder() {
                @Override public void startPolling(ComputerManagerListener listener) { callback = listener; }
                @Override public void stopPolling() { }
                @Override public String getUniqueId() { return "test"; }
                @Override public ComputerDetails getComputer(String uuid) { return pc; }
                @Override public void invalidateStateForComputer(String uuid) {
                    assertEquals(pc.uuid, uuid);
                    checks++;
                }
                @Override public ComputerManagerService.ApplistPoller createAppListPoller(ComputerDetails host) {
                    return manager.new ApplistPoller(host) {
                        @Override public void start() { starts++; }
                        @Override public void stop() { stops++; }
                        @Override public void pollNow() { polls++; }
                    };
                }
            };
            ReflectionHelpers.callInstanceMethod(screen, "startComputerUpdates");
            screen.getFragmentManager().beginTransaction()
                    .replace(R.id.appFragmentContainer, new com.limelight.ui.AdapterFragment()).commitNow();
            grid = screen.findViewById(R.id.fragmentView);
        }

        void answer(String xml) {
            pc.rawAppList = xml;
            callback.notifyAppListUpdated(pc, true);
            shadowOf(Looper.getMainLooper()).idle();
        }

        void offerWork() {
            pc.caps = NativeApiFixtures.NATIVE_CAPS;
            ReflectionHelpers.callStaticMethod(KnownCapabilities.class, "record",
                    ReflectionHelpers.ClassParameter.from(String.class, pc.uuid),
                    ReflectionHelpers.ClassParameter.from(String.class,
                            "{\"api_version\":1,\"host\":{\"name\":\"Studio PC\",\"version\":\"8.0.0\",\"unique_id\":\"studio\"},"
                            + "\"features\":[\"library\",\"workstation.workspaces.v1\"],"
                            + "\"permissions\":{\"list\":true,\"view\":true,\"launch\":true,\"host_control\":true}}"));
            answer(PAIRED);
            assertTrue(screen.findViewById(R.id.shell_work).isShown());
        }

        void offline(boolean wakeable) {
            pc.state = ComputerDetails.State.OFFLINE;
            pc.macAddress = wakeable ? "02:00:00:00:00:01" : null;
            callback.notifyComputerUpdated(pc);
            shadowOf(Looper.getMainLooper()).idle();
        }

        void press() {
            assertTrue(screen.findViewById(R.id.library_retry).isShown());
            assertTrue(screen.findViewById(R.id.library_retry).performClick());
        }
    }

    static void press(Library screen, int key) {
        assertTrue(screen.dispatchKeyEvent(new KeyEvent(KeyEvent.ACTION_DOWN, key)));
        screen.dispatchKeyEvent(new KeyEvent(KeyEvent.ACTION_UP, key));
        shadowOf(Looper.getMainLooper()).idle();
    }

    @Test @Config(qualifiers = "w393dp-h851dp-port-notnight-xhdpi")
    public void aPairedPcShowsNamedActionsAndEachMenuWithoutStartingAnything() {
        try (var controller = library()) {
            Library screen = controller.get();
            Feed feed = new Feed(screen);
            feed.pc.caps = NativeApiFixtures.NATIVE_CAPS;
            feed.answer(PAIRED.replace("Remote Monitor", "Écran du salon"));
            ScreenShots.fit(screen, 786, 1702);
            assertEquals(1, feed.grid.getNumColumns());
            View first = feed.grid.getChildAt(0);
            View second = feed.grid.getChildAt(1);
            assertEquals(screen.getString(R.string.library_play), ((TextView) first.findViewById(R.id.library_item_state)).getText());
            assertEquals("Écran du salon", ((TextView) second.findViewById(R.id.library_item_title)).getText().toString());
            assertEquals(screen.getString(R.string.role_view_only), ((TextView) second.findViewById(R.id.grid_role)).getText());
            assertFalse(second.findViewById(R.id.library_item_state).isShown());
            View more = first.findViewById(R.id.grid_more);
            assertTrue(more.getWidth() >= 96 && more.getHeight() >= 96);
            assertEquals(screen.getString(R.string.library_more_for, "Desktop"), more.getContentDescription());
            assertTrue(more.performClick());
            android.app.Dialog game = ShadowDialog.getLatestDialog();
            assertNotNull(sheetRow(game, screen.getString(R.string.library_play)));
            game.dismiss();
            shadowOf(Looper.getMainLooper()).idle();
            assertTrue(screen.findViewById(R.id.library_options).performClick());
            android.app.Dialog options = ShadowDialog.getLatestDialog();
            assertNotNull(sheetRow(options, screen.getString(R.string.library_show_hidden)));
            assertNull(sheetRow(options, screen.getString(R.string.library_refresh)));
            options.dismiss();
            int starts = feed.starts;
            assertTrue(screen.findViewById(R.id.library_refresh).performClick());
            assertEquals(starts + 1, feed.starts);
            feed.answer(PAIRED);
            assertNull(shadowOf(screen).getNextStartedActivity());
        }
    }

    @Test @Config(qualifiers = "w393dp-h851dp-port-xhdpi")
    public void refreshCanCrossBetweenRowsAndPostersWithoutRecyclingTheWrongLayout() {
        try (var controller = library()) {
            Library screen = controller.get();
            Feed feed = new Feed(screen);
            for (int count : new int[] {2, 10, 4}) {
                feed.answer(catalogue(count));
                ScreenShots.fit(screen, 786, 1702);
                boolean rows = count < 10;
                assertEquals(rows, feed.grid.getNumColumns() == 1);
                assertEquals(rows, feed.grid.getChildAt(0).findViewById(R.id.library_item_title) != null);
                assertTrue(screen.findViewById(R.id.home_search).performClick());
                android.widget.EditText search = screen.findViewById(R.id.home_search_field);
                search.setText("Racing");
                ScreenShots.fit(screen, 786, 1702);
                assertEquals(1, feed.grid.getCount());
                assertEquals(rows, feed.grid.getChildAt(0).findViewById(R.id.library_item_title) != null);
                assertTrue(screen.findViewById(R.id.home_search_close).performClick());
                assertFalse(search.isShown());
                assertFalse(screen.isFinishing());
                assertEquals(count, feed.grid.getCount());
            }
        }
    }

    @Test @Config(qualifiers = "w960dp-h540dp-land-television-night-xhdpi")
    public void aRemoteReachesSearchResultsAndOpensTheLastRowsMenu() {
        try (var controller = library()) {
            Library screen = controller.get();
            Feed feed = new Feed(screen);
            feed.offerWork();
            ScreenShots.fit(screen, 1920, 1080);
            assertTrue(screen.findViewById(R.id.home_search).requestFocusFromTouch());
            press(screen, KeyEvent.KEYCODE_DPAD_CENTER);
            assertTrue(screen.findViewById(R.id.home_search_bar).isShown());
            assertTrue(screen.findViewById(R.id.home_search_field).hasFocus());
            press(screen, KeyEvent.KEYCODE_DPAD_DOWN);
            assertTrue(feed.grid.isFocused());
            press(screen, KeyEvent.KEYCODE_DPAD_RIGHT);
            assertEquals(1, feed.grid.getSelectedItemPosition());
            press(screen, KeyEvent.KEYCODE_DPAD_RIGHT);
            assertTrue(((AdaptiveGridView) feed.grid).isActionMarked());
            shadowOf(Looper.getMainLooper()).idleFor(Duration.ofMillis(32));
            String hint = ((TextView) screen.findViewById(R.id.library_focus_status)).getText().toString();
            assertTrue(hint, hint.contains(screen.getString(R.string.console_hint_options)));
            assertFalse(hint, hint.contains(screen.getString(R.string.library_play)));
            press(screen, KeyEvent.KEYCODE_DPAD_CENTER);
            android.app.Dialog menu = ShadowDialog.getLatestDialog();
            assertTrue(menu.isShowing());
            menu.dismiss();
            assertTrue(screen.findViewById(R.id.shell_work).performClick());
            assertEquals("studio", shadowOf(screen).getNextStartedActivity().getStringExtra(ConsoleHomeActivity.EXTRA_WORK_PC));
        } finally {
            KnownCapabilities.forget("studio");
        }
    }

    @Test public void initialLoadAndResumeTimeoutThenRetryRebinds() {
        try (var controller = library()) {
            Library screen = controller.get();
            assertTrue(screen.loadingApps);
            controller.pause();
            shadowOf(Looper.getMainLooper()).idleFor(Duration.ofSeconds(18));
            assertTrue(screen.loadingApps);
            controller.resume();
            shadowOf(Looper.getMainLooper()).idleFor(Duration.ofSeconds(16));
            assertFalse(screen.loadingApps);
            assertEquals(R.string.applist_load_failed, screen.libraryStatus);
            screen.findViewById(R.id.library_retry).performClick();
            assertEquals(2, screen.binds);
            assertTrue(screen.loadingApps);
            assertTrue(screen.findViewById(R.id.console_empty_hosts).performClick());
            Intent intent = shadowOf(screen).getNextStartedActivity();
            assertEquals(PcView.class.getName(), intent.getComponent().getClassName());
            assertTrue(intent.getBooleanExtra(HomeSettings.EXTRA_STAY, false));
        }
    }

    @Test public void noCacheDisconnectReconnectionMalformedReplyThenEmptyNeedsManualRefresh() {
        try (var controller = library()) {
            Library screen = controller.get();
            Feed feed = new Feed(screen);
            feed.offline(false);
            assertEquals(screen.getString(R.string.console_pc_off_title),
                    ((TextView) screen.findViewById(R.id.app_list_status)).getText().toString());
            assertEquals(screen.getString(R.string.console_pc_off_body),
                    ((TextView) screen.findViewById(R.id.console_empty_body)).getText().toString());
            feed.press();
            assertEquals(1, feed.checks);
            feed.pc.state = ComputerDetails.State.ONLINE;
            feed.callback.notifyComputerUpdated(feed.pc);
            assertTrue("the PC still owes us an app list", screen.loadingApps);
            feed.answer("<root><broken>");
            assertEquals(R.string.applist_load_failed, screen.libraryStatus);
            feed.press();
            assertEquals(1, feed.polls);
            feed.answer(EMPTY);
            assertEquals(R.string.library_no_apps, screen.libraryStatus);
            assertTrue(screen.findViewById(R.id.console_empty_body).isShown());
            int before = feed.starts;
            feed.press();
            assertEquals(before + 1, feed.starts);
            assertEquals("no second request queued on the new poller", 1, feed.polls);
            feed.answer(AppViewLifecycleTest.LIBRARY);
            assertFalse(screen.findViewById(R.id.library_status_panel).isShown());
            assertEquals(3, feed.grid.getCount());
            assertNull(shadowOf(screen).getNextStartedActivity());
        }
    }

    @Test public void refreshingAnUnchangedEmptyListGetsAFreshReplyWithoutAnErrorOrLaunch() {
        try (var controller = library()) {
            Library screen = controller.get();
            Feed feed = new Feed(screen);
            feed.answer(EMPTY);
            ComputerManagerService.ApplistPoller previous = screen.poller;
            feed.press();
            assertTrue(screen.loadingApps);
            assertTrue("the old native poller would suppress the same XML", screen.poller != previous);
            assertEquals(2, feed.starts);
            assertEquals(1, feed.stops);
            assertEquals(0, feed.polls);
            feed.answer(EMPTY);
            shadowOf(Looper.getMainLooper()).idleFor(Duration.ofSeconds(16));
            assertFalse(screen.loadingApps);
            assertEquals(R.string.library_no_apps, screen.libraryStatus);
            assertTrue(screen.findViewById(R.id.library_retry).isShown());
            assertNull(shadowOf(screen).getNextStartedActivity());
        }
    }

    @Test public void renewedAccessClearsTheBannerWithAnUnchangedLibrary() {
        try (var controller = library()) {
            Library screen = controller.get();
            Feed feed = new Feed(screen);
            feed.answer(AppViewLifecycleTest.LIBRARY);
            feed.pc.pairState = PairingManager.PairState.NOT_PAIRED;
            feed.pc.hostLastFailure = ComputerDetails.ACCESS_ENDED;
            feed.answer(AppViewLifecycleTest.LIBRARY);
            assertEquals(R.string.device_access_ended, screen.libraryStatus);
            feed.pc.pairState = PairingManager.PairState.PAIRED;
            feed.pc.hostLastFailure = null;
            feed.answer(AppViewLifecycleTest.LIBRARY);
            assertEquals(0, screen.libraryStatus);
            assertFalse(screen.isFinishing());
        }
    }

    @Test public void restoredPermissionAndLateRepliesRespectTheCurrentScreenAndSearch() {
        try (var controller = library()) {
            Library screen = controller.get();
            Feed feed = new Feed(screen);
            feed.pc.permission = 0;
            feed.answer(EMPTY);
            assertEquals(R.string.applist_permission_required, screen.libraryStatus);
            feed.press();
            assertEquals(1, feed.checks);
            assertEquals(0, feed.polls);
            feed.pc.permission = ComputerDetails.PERMISSION_LIST;
            feed.answer(AppViewLifecycleTest.LIBRARY);
            screen.openLibrarySearch();
            android.widget.EditText search = screen.findViewById(R.id.home_search_field);
            search.setText("Racing");
            assertEquals(1, feed.grid.getCount());
            feed.offline(false);
            assertTrue(screen.findViewById(R.id.library_status_banner).isShown());
            assertFalse(screen.findViewById(R.id.library_status_panel).isShown());
            assertEquals("Racing", search.getText().toString());
            assertTrue(search.hasFocus());
            ComputerManagerListener old = feed.callback;
            controller.pause().resume();
            feed.pc.state = ComputerDetails.State.ONLINE;
            old.notifyAppListUpdated(feed.pc, true);
            assertEquals(R.string.library_offline, screen.libraryStatus);
            feed.answer(AppViewLifecycleTest.LIBRARY);
            assertEquals(0, screen.libraryStatus);
            assertEquals("Racing", search.getText().toString());
            assertEquals(1, feed.grid.getCount());
            assertNull(shadowOf(screen).getNextStartedActivity());
        }
    }

    @Test public void aWakeChoiceRechecksTheLivePairingAndSetting() throws InterruptedException {
        try (var controller = library()) {
            Library screen = controller.get();
            Feed feed = new Feed(screen);
            feed.offline(true);
            assertEquals(screen.getString(R.string.console_empty_wake_pc),
                    ((TextView) screen.findViewById(R.id.library_retry)).getText().toString());
            feed.pc.pairState = PairingManager.PairState.NOT_PAIRED;
            feed.press();
            assertEquals(1, feed.checks);
            feed.pc.pairState = PairingManager.PairState.PAIRED;
            PreferenceManager.getDefaultSharedPreferences(screen).edit()
                    .putBoolean(PreferenceConfiguration.WAKE_ON_LAN_PREF_STRING, false).commit();
            try {
                feed.press();
                assertEquals(2, feed.checks);
                assertEquals(1, screen.wake.getCount());
            } finally {
                PreferenceManager.getDefaultSharedPreferences(screen).edit()
                        .remove(PreferenceConfiguration.WAKE_ON_LAN_PREF_STRING).commit();
            }
            feed.offline(true);
            feed.press();
            assertTrue(screen.wake.await(5, TimeUnit.SECONDS));
            assertNull(shadowOf(screen).getNextStartedActivity());
        }
    }
}
