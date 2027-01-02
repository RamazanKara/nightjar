package com.limelight.console;

import static org.junit.Assert.assertEquals;
import static org.junit.Assert.assertFalse;
import static org.junit.Assert.assertNotSame;
import static org.junit.Assert.assertNull;
import static org.junit.Assert.assertSame;
import static org.junit.Assert.assertTrue;
import static org.robolectric.Shadows.shadowOf;

import android.app.Application;
import android.content.Context;
import android.content.Intent;
import android.content.ServiceConnection;
import android.os.Build;
import android.preference.PreferenceManager;
import android.view.View;

import com.limelight.PcViewLifecycleTest;
import com.limelight.R;
import com.limelight.nativeapi.ConsoleSnapshot;
import com.limelight.nativeapi.NativeApiFixtures;
import com.limelight.nvstream.http.ComputerDetails;
import com.limelight.preferences.GlPreferences;

import org.junit.After;
import org.junit.Before;
import org.junit.Rule;
import org.junit.Test;
import org.junit.rules.TemporaryFolder;
import org.junit.runner.RunWith;
import org.robolectric.Robolectric;
import org.robolectric.RobolectricTestRunner;
import org.robolectric.RuntimeEnvironment;
import org.robolectric.android.controller.ActivityController;
import org.robolectric.annotation.Config;

import java.io.File;
import java.util.ArrayList;
import java.util.Collections;
import java.util.List;

/** A game's page under the shell bar: it belongs to Home, so Home in the bar is the page it came from. */
@RunWith(RobolectricTestRunner.class)
@Config(sdk = 28, application = Application.class, shadows = PcViewLifecycleTest.NoNativeMoonBridge.class,
        instrumentedPackages = "com.limelight.nvstream.jni")
public class GameDetailShellTest {
    public static class Detail extends GameDetailActivity {
        @Override public boolean bindService(Intent intent, ServiceConnection connection, int flags) {
            return false;
        }
    }

    @Rule public TemporaryFolder temporary = new TemporaryFolder();

    private Context context;

    @Before
    public void setUp() throws Exception {
        context = RuntimeEnvironment.getApplication();
        PreferenceManager.getDefaultSharedPreferences(context).edit().clear().commit();
        GlPreferences gl = GlPreferences.readPreferences(context);
        gl.savedFingerprint = Build.FINGERPRINT;
        gl.glRenderer = "Test renderer";
        gl.writePreferences();
        File directory = new File(context.getFilesDir(), "console-library");
        assertTrue(directory.isDirectory() || directory.mkdirs());
        java.nio.file.Files.write(new File(directory, "tower.json").toPath(),
                "{\"fetched_ms\":1,\"library\":{\"revision\":\"r1\",\"games\":[{\"install_id\":\"i1\",\"app_id\":1,\"title\":\"Portal\"}]}}"
                        .getBytes(java.nio.charset.StandardCharsets.UTF_8));
    }

    @After
    public void tearDown() {
        PreferenceManager.getDefaultSharedPreferences(context).edit().clear().commit();
    }

    private ActivityController<Detail> detail() {
        Intent intent = new Intent(context, Detail.class)
                .putExtra(GameDetailActivity.EXTRA_HOST_UUID, "tower")
                .putExtra(GameDetailActivity.EXTRA_APP_ID, 11)
                .putExtra(GameDetailActivity.EXTRA_TITLE, "Portal")
                .putExtra(GameDetailActivity.EXTRA_HOST_NAME, "Tower");
        return Robolectric.buildActivity(Detail.class, intent).setup().visible();
    }

    @Test
    public void gameProfileWithoutAPcClosesBeforeRowsAreBound() {
        try (ActivityController<Detail> page = Robolectric.buildActivity(Detail.class).create()) {
            assertTrue(page.get().isFinishing());
        }
    }

    @Test
    public void aPhonesGamePageHasTheFrameTheWayBackAndItsRowsInOneGroup() {
        ActivityController<Detail> controller = detail();
        try {
            Detail page = controller.get();
            assertTrue("the bar marks Games, the page above", page.findViewById(R.id.shell_home).isSelected());
            assertEquals("the page is no place to search", View.GONE, page.findViewById(R.id.home_search).getVisibility());
            View back = page.findViewById(R.id.shell_back);
            assertEquals(View.VISIBLE, back.getVisibility());
            float density = page.getResources().getDisplayMetrics().density;
            assertTrue("touch target >= 48dp", back.getLayoutParams().height >= Math.round(48 * density));
            assertTrue("touch target >= 48dp", back.getLayoutParams().width >= Math.round(48 * density));
            assertEquals("a phone's way back is the frame's", View.GONE, page.findViewById(R.id.detail_back).getVisibility());
            android.view.ViewParent rows = page.findViewById(R.id.detail_profile).getParent();
            for (int id : new int[] {R.id.detail_controller, R.id.detail_profile_choose, R.id.detail_quit_on_leave, R.id.detail_hide}) {
                assertSame(rows, page.findViewById(id).getParent());
            }
            View settings = page.findViewById(R.id.detail_profile);
            assertFalse("no settings before the game is known", settings.isShown() || settings.isEnabled());
            for (int id : new int[] {R.id.hero_play, R.id.detail_check, R.id.detail_favourite, R.id.detail_options, R.id.detail_end}) {
                assertFalse(page.findViewById(id).isEnabled());
            }
            settings.performClick();
            page.findViewById(R.id.detail_options).performClick();
            assertNull(org.robolectric.shadows.ShadowDialog.getLatestDialog());
            assertNull(shadowOf(page).getNextStartedActivity());
        } finally {
            controller.pause().stop().destroy();
        }
    }

    /** Folded, opened, turned or split, Android makes the page anew: it has its game before the PC has answered again. */
    @Test
    public void aPageMadeAnewHasItsGameFromTheFirstFrame() throws Exception {
        ActivityController<Detail> controller = detail();
        try {
            Detail page = loaded(controller);
            HostFeed feed = org.robolectric.util.ReflectionHelpers.getField(page, "feed");
            org.robolectric.util.ReflectionHelpers.setField(feed, "binder", new com.limelight.computers.ComputerManagerService().new ComputerManagerBinder() {
                @Override public String getUniqueId() { return "test-device"; }
                @Override public void stopPolling() { }
                @Override public void waitForPollingStopped() { }
            });
            feed.start(Collections.singletonList(towerRunning()));
            org.robolectric.util.ReflectionHelpers.setField(page, "model", running());
            page.render(running(), towerRunning());
            controller.recreate();
            Detail next = controller.get();
            assertNotSame(page, next);
            assertNull("no PC service has answered", org.robolectric.util.ReflectionHelpers.<HostFeed>getField(next, "feed").binder());
            assertEquals(next.getString(R.string.console_running_on, "Tower"), text(next, R.id.stage_status));
            View play = next.findViewById(R.id.hero_play);
            assertTrue(play.isShown() && play.isEnabled());
            assertEquals(next.getString(R.string.applist_menu_resume), text(next, R.id.hero_play));
            assertNull("used once", KeptHome.of(next).take(KeptHome.Detail.class));
        } finally {
            controller.pause().stop().destroy();
        }
    }

    @Test
    public void theWayBackClosesThePageInsteadOfStackingAnotherHome() {
        ActivityController<Detail> controller = detail();
        try {
            Detail page = controller.get();
            View back = page.findViewById(R.id.shell_back);
            back.performClick();
            assertEquals(android.view.HapticFeedbackConstants.VIRTUAL_KEY, shadowOf(back).lastHapticFeedbackPerformed());
            assertTrue(page.isFinishing());
            assertNull("Home is already underneath", shadowOf(page).getNextStartedActivity());
        } finally {
            controller.pause().stop().destroy();
        }
    }

    /** Portal, running on Tower for this device. */
    @Test
    @Config(sdk = 33, shadows = PluginHomeCase.NoTable.class, instrumentedPackages = "com.limelight.ui.PluginContext$Loader")
    public void gameProfileOnChosenPcLeavesOtherCopiesAlone() throws Exception {
        com.limelight.ui.PluginSession.choose(context, "use", "panorama", "");
        com.limelight.preferences.StreamProfiles.create(context, "Desk", new com.limelight.preferences.HostStreamProfile());
        String couch = com.limelight.preferences.StreamProfiles.create(context, "Couch", new com.limelight.preferences.HostStreamProfile());
        try (ActivityController<Detail> controller = detail()) {
            Detail page = loaded(controller);
            GameDetailModel model = running();
            org.robolectric.util.ReflectionHelpers.setField(page, "model", model);
            page.render(model, towerRunning());
            View row = page.findViewById(R.id.detail_game_profile);
            assertEquals(View.VISIBLE, row.getVisibility());
            row.performClick();
            android.app.Dialog sheet = org.robolectric.shadows.ShadowDialog.getLatestDialog();
            java.util.ArrayList<View> found = new java.util.ArrayList<>();
            sheet.getWindow().getDecorView().findViewsWithText(found, "Couch", View.FIND_VIEWS_WITH_TEXT);
            found.get(0).performClick();
            assertEquals(couch, com.limelight.preferences.AppStreamSettings.profile(context, "tower", model.source.appUuid,
                    model.source.stableId(), 11));
            page.listedUuid = "different";
            page.render(model, towerRunning());
            assertTrue(page.findViewById(R.id.detail_profile).getContentDescription().toString().contains("Couch"));
            assertNull(com.limelight.preferences.AppStreamSettings.profile(context, "loft", model.source.appUuid,
                    model.source.stableId(), 11));
            org.robolectric.Shadows.shadowOf(android.os.Looper.getMainLooper()).idle();
            row.performClick();
            sheet = org.robolectric.shadows.ShadowDialog.getLatestDialog();
            assertTrue(sheet.isShowing());
            GameDetailView views = org.robolectric.util.ReflectionHelpers.getField(page, "views");
            views.pcRemoved();
            assertFalse(sheet.isShowing());
        } finally {
            com.limelight.ui.PluginSession.choose(context, "own", "", "");
        }
    }

    /** A PC app list that writes the UUID in another case still shares one profile across Home, Game page and launch. */
    @Test
    @Config(sdk = 33, shadows = PluginHomeCase.NoTable.class, instrumentedPackages = "com.limelight.ui.PluginContext$Loader")
    public void gameProfileMatchesHomeAndStreamWhenPcListChangesUuidCase() throws Exception {
        com.limelight.ui.PluginSession.choose(context, "use", "panorama", "");
        com.limelight.preferences.StreamProfiles.create(context, "Desk", new com.limelight.preferences.HostStreamProfile());
        String couch = com.limelight.preferences.StreamProfiles.create(context, "Couch", new com.limelight.preferences.HostStreamProfile());
        android.content.SharedPreferences prefs = context.getSharedPreferences("AppStreamSettings", Context.MODE_PRIVATE);
        try (ActivityController<Detail> controller = detail()) {
            Detail page = loaded(controller);
            GameDetailModel model = running();
            page.listedUuid = "T-PORTAL";
            org.robolectric.util.ReflectionHelpers.setField(page, "model", model);
            page.render(model, towerRunning());
            View row = page.findViewById(R.id.detail_game_profile);
            assertEquals(View.VISIBLE, row.getVisibility());
            row.performClick();
            android.app.Dialog sheet = org.robolectric.shadows.ShadowDialog.getLatestDialog();
            java.util.ArrayList<View> found = new java.util.ArrayList<>();
            sheet.getWindow().getDecorView().findViewsWithText(found, "Couch", View.FIND_VIEWS_WITH_TEXT);
            found.get(0).performClick();

            GameProfilePicker homePicker = new GameProfilePicker(context);
            assertTrue(homePicker.bind("tower", model.source, model.source.stableId(), 11, "Portal"));
            assertEquals("Couch", homePicker.name);
            assertEquals(couch, com.limelight.preferences.AppStreamSettings.profile(context, "tower", "", "t-portal", 11));
            assertEquals(couch, com.limelight.preferences.AppStreamSettings.profile(context, "tower", "T-PORTAL", null, 11));
            assertEquals(couch, com.limelight.preferences.PreferenceConfiguration.readPreferences(
                    context, "tower", com.limelight.nvstream.http.HostCapabilities.UNKNOWN, "", "t-portal", 11,
                    "Portal", com.limelight.preferences.StreamLayers.Network.OTHER, null, null).layers.profileId);
            assertTrue(prefs.contains("profile/tower/uuid:t-portal"));
            assertFalse(prefs.contains("profile/tower/uuid:T-PORTAL"));

            // An old upper-case key saved earlier is still shown on both the Game page and Home.
            prefs.edit().clear().putString("profile/tower/uuid:T-PORTAL", couch + "\nT-PORTAL\nCouch").commit();
            page.render(model, towerRunning());
            assertEquals("Couch", line(row));
            assertTrue(page.findViewById(R.id.detail_profile).getContentDescription().toString().contains("Couch"));
            assertTrue(homePicker.bind("tower", model.source, model.source.stableId(), 11, "Portal"));
            assertEquals("Couch", homePicker.name);
        } finally {
            prefs.edit().clear().commit();
            context.getSharedPreferences("StreamProfiles", Context.MODE_PRIVATE).edit().clear().commit();
            com.limelight.ui.PluginSession.choose(context, "own", "", "");
        }
    }

    private GameDetailModel running() throws Exception {
        ConsoleRig rig = new ConsoleRig(temporary.newFolder());
        try {
            rig.transport.reply("tower", "library", NativeApiFixtures.ok(NativeApiFixtures.library("t1",
                    "{\"install_id\":\"t-portal\",\"app_id\":11,\"title\":\"Portal\",\"installed\":true,\"running\":true,"
                            + "\"store\":{\"source\":\"steam\",\"id\":\"400\"}}")));
            rig.transport.reply("tower", "session", NativeApiFixtures.ok(NativeApiFixtures.session(
                    "active", "you", "{\"id\":11,\"title\":\"Portal\"}", "[\"close_game\"]")));
            ConsoleSnapshot snapshot = rig.repository.refresh(
                    Collections.singletonList(NativeApiFixtures.nativeHost("tower", "Tower", true)));
            return GameDetailModel.of(snapshot, "tower", 11, "Portal", "Tower", true, true, true);
        } finally {
            rig.close();
        }
    }

    /** Portal on a PC without a library of its own, which says of each game whether it has HDR. */
    private GameDetailModel withHdr() throws Exception {
        ConsoleRig rig = new ConsoleRig(temporary.newFolder());
        try {
            rig.classicApps.put("tower", Collections.singletonList(new com.limelight.nvstream.http.NvApp("Portal", 11, true)));
            ConsoleSnapshot snapshot = rig.repository.refresh(
                    Collections.singletonList(NativeApiFixtures.classicHost("tower", "Tower")));
            return GameDetailModel.of(snapshot, "tower", 11, "Portal", "Tower", true, false, false);
        } finally {
            rig.close();
        }
    }

    /** Portal by its name alone: the PC lists no such game. */
    private GameDetailModel unlisted() throws Exception {
        ConsoleRig rig = new ConsoleRig(temporary.newFolder());
        try {
            return GameDetailModel.of(rig.repository.refresh(Collections.singletonList(NativeApiFixtures.classicHost("tower", "Tower"))),
                    "tower", 0, "Portal", "Tower", true, false, false);
        } finally {
            rig.close();
        }
    }

    private static ComputerDetails towerRunning() {
        ComputerDetails host = tower();
        host.runningGameId = 11;
        return host;
    }

    private static String text(Detail page, int id) {
        return ((android.widget.TextView) page.findViewById(id)).getText().toString();
    }

    @Test
    @Config(qualifiers = "w1280dp-h800dp-land")
    public void gamePageNamesTheLivePcEvenBeforeHomeHasRun() throws Exception {
        ActivityController<Detail> controller = detail();
        try {
            Detail page = loaded(controller);
            page.render(running(), towerRunning());
            assertEquals("Tower, " + page.getString(R.string.pc_status_online),
                    page.findViewById(R.id.home_pc).getContentDescription());
            assertTrue(page.findViewById(R.id.home_pc).performClick());
            assertEquals("Tower", text(page, R.id.host_row_name));
            assertFalse(page.isFinishing());
        } finally {
            controller.pause().stop().destroy();
        }
    }

    @Test
    public void pluginPcChoiceWithoutACopyLeavesHomeAlone() throws Exception {
        ActivityController<Detail> controller = detail();
        try {
            Detail page = loaded(controller);
            HomeHostFilter.set(page, "tower");
            HomeModel.HostCard picked = new HomeModel.HostCard("other", "Other PC", HomeModel.HostLine.GAMES, 0, true);
            for (GameDetailModel model : new GameDetailModel[]{null, running()}) {
                GamePcChoice.open(page, picked, model, null, java.util.Collections.emptyList(), Runnable::run);
                Intent library = shadowOf(page).getNextStartedActivity();
                assertEquals(com.limelight.AppView.class.getName(), library.getComponent().getClassName());
                assertEquals("other", library.getStringExtra(com.limelight.AppView.UUID_EXTRA));
                assertEquals("tower", HomeHostFilter.chosen(page));
                assertFalse(page.isFinishing());
            }
        } finally {
            controller.pause().stop().destroy();
        }
    }

    @Test
    public void aRunningGameSaysSoOverItsTitleAndOffersResumeAndQuit() throws Exception {
        ActivityController<Detail> controller = detail();
        try {
            Detail page = loaded(controller);
            page.render(running(), towerRunning());
            assertEquals(page.getString(R.string.console_running_on, "Tower"), text(page, R.id.stage_status));
            assertTrue("with the green dot", page.findViewById(R.id.stage_status_dot).isShown());
            assertEquals("the store stands under the title", "Steam", text(page, R.id.hero_line));
            assertEquals(page.getString(R.string.applist_menu_resume), text(page, R.id.hero_play));
            View end = page.findViewById(R.id.detail_end);
            assertTrue(end.isShown() && end.isEnabled());
            assertEquals(page.getString(R.string.applist_menu_quit), String.valueOf(end.getContentDescription()));

            ComputerDetails shared = new ComputerDetails(towerRunning());
            shared.caps = com.limelight.nvstream.http.TestHosts.quitTarget("none");
            page.render(running(), shared);
            assertEquals(page.getString(R.string.applist_menu_resume), text(page, R.id.hero_play));
            assertFalse("only the device that started it may quit it", end.isShown() || end.isEnabled());
            assertFalse(labels(options(page)).contains(page.getString(R.string.applist_menu_quit)));

            page.render(portal(",\"installed\":true"), tower());
            assertFalse("nothing runs, nothing to quit", end.isShown() || end.isEnabled());
            assertFalse(page.findViewById(R.id.stage_status_dot).isShown());

            page.render(withHdr(), tower());
            assertTrue("HDR stands under the title: " + text(page, R.id.hero_line),
                    text(page, R.id.hero_line).contains(page.getString(R.string.host_profile_hdr)));
        } finally {
            controller.pause().stop().destroy();
        }
    }

    /** Side by side in their own widths, the facts of a TV's page began wherever the ones before them ended. */
    @Test
    @Config(sdk = 33, qualifiers = "en-w960dp-h540dp-land-television-xhdpi")
    public void aLooksFactsStandInTwoEqualColumnsOnATelevision() throws Exception {
        com.limelight.ui.PluginSession.choose(context, "use", "almanac", "");
        ActivityController<Detail> controller = detail();
        try {
            Detail page = loaded(controller);
            page.render(portal(",\"installed\":true,\"playtime_minutes\":150,"
                    + "\"collections\":[\"Puzzle night\"],\"last_played\":1761300000"), tower());
            layOut(page, 1920);
            android.view.ViewGroup facts = page.findViewById(R.id.detail_facts);
            android.view.ViewGroup row = (android.view.ViewGroup) ((android.view.ViewGroup) facts.getChildAt(0)).getChildAt(0);
            assertEquals(2, row.getChildCount());
            assertEquals(row.getChildAt(0).getWidth(), row.getChildAt(1).getWidth(), 1);
            assertEquals("the second column ends with the page's", row.getWidth(), row.getChildAt(1).getRight(), 1);
        } finally {
            controller.pause().stop().destroy();
            com.limelight.ui.PluginSession.choose(context, "own", "", "");
        }
    }

    /**
     * The screen folds and opens again while somebody is far down the page. With keys the row with the focus is in sight after it, and
     * for a finger the row that stood at the top.
     */
    @Test
    @Config(sdk = 33, shadows = PluginHomeCase.NoTable.class, instrumentedPackages = "com.limelight.ui.PluginContext$Loader")
    public void foldingTheScreenKeepsTheRowInSight() throws Exception {
        int scrolled = 0;
        List<String> lost = new ArrayList<>();
        org.json.JSONObject facts = new org.json.JSONObject().put("summary", String.join(" ", Collections.nCopies(60, "Think with portals."))).put("rating", 92)
                .put("rating_count", 1500).put("release_year", 2007).put("publisher", "Valve").put("hastily", 3 * 3600).put("normally", 4 * 3600);
        for (int[] dp : new int[][] {{832, 750}, {750, 832}}) for (String look : new String[] {"own", "almanac", "high-score", "ledger", "panorama", "showcase"}) for (boolean book : new boolean[] {false, true}) for (boolean keys : new boolean[] {true, false}) {
            RuntimeEnvironment.setQualifiers("w" + dp[0] + "dp-h" + dp[1] + "dp-" + (dp[0] > dp[1] ? "land" : "port") + "-320dpi");
            com.limelight.ui.PluginSession.choose(context, "own".equals(look) ? "own" : "use", "own".equals(look) ? "" : look, "");
            ActivityController<Detail> controller = detail();
            try {
                Detail page = loaded(controller);
                page.render(portal(",\"installed\":true,\"playtime_minutes\":150,\"collections\":[\"Puzzle night\"],\"last_played\":1761300000"), tower());
                page.bindFactsForTest(facts);
                PluginHomeCase.lay(page);
                android.widget.ScrollView scroll = page.findViewById(R.id.detail_scroll);
                View row = null;
                if (keys) {
                    for (View next : scroll.getFocusables(View.FOCUS_DOWN)) if (next != scroll && next.isShown() && next.getHeight() > 0 && (row == null || PluginHomeCase.bounds(page, next).bottom > PluginHomeCase.bounds(page, row).bottom)) row = next;
                    assertTrue(row != null && row.requestFocus());
                } else {
                    scroll.scrollTo(0, 100_000);
                    android.graphics.Rect bar = PluginHomeCase.bounds(page, page.findViewById(R.id.shell_bar));
                    int head = com.limelight.ui.PageMetrics.of(page).phone() ? 0 : bar.bottom;
                    for (int part : new int[] {R.id.detail_rows, R.id.detail_about}) for (int i = 0; i < ((android.view.ViewGroup) page.findViewById(part)).getChildCount(); i++) {
                        View next = ((android.view.ViewGroup) page.findViewById(part)).getChildAt(i);
                        int top = PluginHomeCase.bounds(page, next).top;
                        if (next.isShown() && next.getHeight() > 0 && top >= head && (row == null || top < PluginHomeCase.bounds(page, row).top)) row = next;
                    }
                }
                PluginHomeCase.lay(page);
                if (scroll.getScrollY() > 0) scrolled++;
                String at = look + " " + dp[0] + (book ? " book" : " table") + (keys ? " with keys" : " with a finger");
                android.graphics.Rect hinge = book ? new android.graphics.Rect(dp[0] - 10, 0, dp[0] + 10, 2 * dp[1]) : new android.graphics.Rect(0, dp[1] - 10, 2 * dp[0], dp[1] + 10);
                inSight(page, row, at + " flat", lost);
                PluginHomeCase.fold(page, hinge, book);
                inSight(page, row, at + " half open", lost);
                PluginHomeCase.fold(page, null, book);
                inSight(page, row, at + " flat again", lost);
                if (keys) assertEquals(at + " " + page.getWindow().getDecorView().findFocus(), row, page.getWindow().getDecorView().findFocus());
            } finally {
                controller.pause().stop().destroy();
                com.limelight.ui.PluginSession.choose(context, "own", "", "");
            }
        }
        assertTrue(lost.size() + ":\n" + String.join("\n", lost), lost.isEmpty());
        assertTrue("pages that scroll: " + scrolled, scrolled > 12);
    }

    /** Showcase's first screen is as high as the page. Somebody who never left it sees it again after folding, with Play on it. */
    @Test
    @Config(sdk = 33, shadows = PluginHomeCase.NoTable.class, instrumentedPackages = "com.limelight.ui.PluginContext$Loader")
    public void foldingShowcaseAtItsStartKeepsTheFirstScreen() throws Exception {
        for (int[] dp : new int[][] {{832, 750}, {750, 832}}) for (boolean book : new boolean[] {false, true}) {
            RuntimeEnvironment.setQualifiers("w" + dp[0] + "dp-h" + dp[1] + "dp-" + (dp[0] > dp[1] ? "land" : "port") + "-320dpi");
            com.limelight.ui.PluginSession.choose(context, "use", "showcase", "");
            ActivityController<Detail> controller = detail();
            try {
                Detail page = loaded(controller);
                page.render(portal(",\"installed\":true,\"playtime_minutes\":150"), tower());
                PluginHomeCase.lay(page);
                android.widget.ScrollView scroll = page.findViewById(R.id.detail_scroll);
                assertEquals(0, scroll.getScrollY());
                PluginHomeCase.fold(page, book ? new android.graphics.Rect(dp[0] - 10, 0, dp[0] + 10, 2 * dp[1]) : new android.graphics.Rect(0, dp[1] - 10, 2 * dp[0], dp[1] + 10), book);
                PluginHomeCase.fold(page, null, book);
                assertEquals(dp[0] + (book ? " book" : " table"), 0, scroll.getScrollY());
            } finally {
                controller.pause().stop().destroy();
                com.limelight.ui.PluginSession.choose(context, "own", "", "");
            }
        }
    }

    private static void inSight(Detail page, View row, String at, List<String> lost) {
        android.graphics.Rect now = PluginHomeCase.bounds(page, row), all = PluginHomeCase.bounds(page, page.findViewById(R.id.detail_scroll));
        android.graphics.Rect bar = PluginHomeCase.bounds(page, page.findViewById(R.id.shell_bar));
        // Its own scroll is not a place.
        all.offset(0, page.findViewById(R.id.detail_scroll).getScrollY());
        // A phone has its bar at the foot.
        boolean foot = com.limelight.ui.PageMetrics.of(page).phone();
        if (now.height() == 0 || now.top < Math.max(all.top, foot ? 0 : bar.bottom) || now.bottom > (foot ? bar.top : all.bottom)) lost.add(at + ": row " + now + ", page " + all + ", bar " + bar);
    }

    /** Half open like a table, the stage with the largest letters may need more than its half: the page begins under it. */
    @Test
    @Config(sdk = 33, shadows = PluginHomeTest.NoTable.class, instrumentedPackages = "com.limelight.ui.PluginContext$Loader")
    @org.robolectric.annotation.GraphicsMode(org.robolectric.annotation.GraphicsMode.Mode.NATIVE)
    public void onATableThePageBeginsUnderAStageOfTheLargestLetters() throws Exception {
        for (int[] dp : new int[][] {{832, 750}, {360, 780}}) for (String look : new String[] {"own", "almanac", "high-score", "ledger", "panorama", "showcase"}) for (float letters : new float[] {1, 2}) {
            RuntimeEnvironment.setQualifiers("w" + dp[0] + "dp-h" + dp[1] + "dp-" + (dp[0] > dp[1] ? "land" : "port") + "-320dpi");
            RuntimeEnvironment.setFontScale(letters);
            com.limelight.ui.PluginSession.choose(context, "own".equals(look) ? "own" : "use", "own".equals(look) ? "" : look, "");
            ActivityController<Detail> controller = detail();
            try {
                Detail page = loaded(controller);
                page.render(running(), towerRunning());
                android.graphics.Rect hinge = new android.graphics.Rect(0, dp[1] - 10, 2 * dp[0], dp[1] + 10);
                Object layout = page.findViewById(android.R.id.content).getTag(R.id.adaptive_layout);
                androidx.core.util.Consumer<androidx.window.layout.WindowLayoutInfo> listener = org.robolectric.util.ReflectionHelpers.getField(layout, "listener");
                listener.accept(new androidx.window.layout.WindowLayoutInfo(Collections.singletonList(new androidx.window.layout.FoldingFeature() {
                    @Override public android.graphics.Rect getBounds() { return new android.graphics.Rect(hinge); }
                    @Override public boolean isSeparating() { return true; }
                    @Override public State getState() { return State.HALF_OPENED; }
                    @Override public Orientation getOrientation() { return Orientation.HORIZONTAL; }
                    @Override public OcclusionType getOcclusionType() { return OcclusionType.NONE; }
                })));
                assertEquals("own".equals(look) ? "" : look, com.limelight.ui.PluginSession.id());
                View decor = page.getWindow().getDecorView(), root = page.findViewById(R.id.detail_root);
                for (int i = 0; i < 4; i++) {
                    decor.measure(View.MeasureSpec.makeMeasureSpec(2 * dp[0], View.MeasureSpec.EXACTLY), View.MeasureSpec.makeMeasureSpec(2 * dp[1], View.MeasureSpec.EXACTLY));
                    decor.layout(0, 0, 2 * dp[0], 2 * dp[1]);
                    shadowOf(android.os.Looper.getMainLooper()).idle();
                }
                android.graphics.Rect rest = in(root, page.findViewById(R.id.detail_scroll));
                String at = dp[0] + " " + look + " " + letters + ", page " + rest;
                assertTrue(at, rest.top >= in(root, page.findViewById(android.R.id.content)).top + hinge.bottom);
                for (int id : new int[] {R.id.hero_play, R.id.detail_favourite, R.id.detail_options, R.id.detail_end}) {
                    android.graphics.Rect button = in(root, page.findViewById(id));
                    assertTrue(at + ", button " + button, button.height() > 0 && button.bottom <= rest.top);
                }
            } finally {
                controller.pause().stop().destroy();
                com.limelight.ui.PluginSession.choose(context, "own", "", "");
                RuntimeEnvironment.setFontScale(1);
            }
        }
    }

    private static android.graphics.Rect in(View root, View view) {
        int[] at = new int[2], from = new int[2];
        view.getLocationInWindow(at);
        root.getLocationInWindow(from);
        return new android.graphics.Rect(at[0] - from[0], at[1] - from[1], at[0] - from[0] + view.getWidth(), at[1] - from[1] + view.getHeight());
    }

    private static void expandControls(Detail page) {
        View expand = page.findViewById(R.id.detail_stream_controls);
        assertTrue(expand.isShown() && expand.isFocusable());
        assertFalse(page.findViewById(R.id.detail_controller).isShown());
        assertTrue(expand.performClick());
        assertTrue(page.findViewById(R.id.detail_controller).isShown());
    }

    @Test
    public void libraryFactsAndPlayTimeComeBeforeTheClosedControlsWithoutAnyKeys() throws Exception {
        ActivityController<Detail> controller = detail();
        try {
            Detail page = loaded(controller);
            GameDetailModel game = portal(",\"installed\":true,\"playtime_minutes\":150,"
                    + "\"collections\":[\"Puzzle night\"],\"last_played\":1761300000");
            page.render(game, tower());
            layOut(page);
            assertTrue(text(page, R.id.stage_status).contains("2.5"));
            assertTrue(page.findViewById(R.id.detail_about).isShown());
            java.util.ArrayList<View> found = new java.util.ArrayList<>();
            page.findViewById(R.id.detail_facts).findViewsWithText(found, "Puzzle night", View.FIND_VIEWS_WITH_TEXT);
            assertEquals(1, found.size());
            assertFalse(page.findViewById(R.id.detail_profile).isShown());
            expandControls(page);
            page.render(game, tower());
            assertTrue("a new reading preserves the choice", page.findViewById(R.id.detail_profile).isShown());
            assertTrue(page.findViewById(R.id.detail_stream_controls).performClick());
            assertFalse(page.findViewById(R.id.detail_profile).isShown());
        } finally {
            controller.pause().stop().destroy();
        }
    }

    /** A game that cannot be told has no Controller row, as it has no Stream settings: the main settings would change every game. */
    @Test
    public void theControllerRowNeverOpensTheMainSettings() throws Exception {
        ActivityController<Detail> controller = detail();
        try {
            Detail page = loaded(controller);
            View row = page.findViewById(R.id.detail_controller), settings = page.findViewById(R.id.detail_profile);
            page.render(portal(",\"installed\":true"), tower());
            expandControls(page);
            assertTrue(row.isShown() && row.isEnabled());
            page.render(unlisted(), tower());
            assertEquals(View.GONE, settings.getVisibility());
            assertEquals(View.GONE, row.getVisibility());
            row.performClick();
            assertNull(shadowOf(page).getNextStartedActivity());
        } finally {
            controller.pause().stop().destroy();
        }
    }

    @Test
    public void beforeTheGameIsKnownThePageOffersNoRows() {
        ActivityController<Detail> controller = detail();
        try {
            Detail page = controller.get();
            assertFalse(page.findViewById(R.id.detail_stream_controls).isShown());
            View row = page.findViewById(R.id.detail_controller);
            assertFalse(row.isShown() || row.isEnabled());
            assertEquals("no heading over nothing", View.INVISIBLE, page.findViewById(R.id.detail_rows).getVisibility());
            row.performClick();
            assertNull(shadowOf(page).getNextStartedActivity());
        } finally {
            controller.pause().stop().destroy();
        }
    }

    @Test
    @Config(qualifiers = "television")
    public void theBarTakesTheFocusOfALoadingPageOnlyForAKey() {
        for (boolean key : new boolean[] {true, false}) {
            ActivityController<Detail> controller = detail();
            try {
                Detail page = controller.get();
                View games = page.findViewById(R.id.shell_home);
                GameDetailView views = org.robolectric.util.ReflectionHelpers.getField(page, "views");
                views.setLoading(true);
                assertFalse(games.requestFocus());
                if (key) page.onUserInteraction();
                else views.setLoading(false);
                assertTrue("key " + key, games.requestFocus());
            } finally {
                controller.pause().stop().destroy();
            }
        }
    }

    @Test
    @Config(qualifiers = "television")
    public void onTelevisionThePageHasTheFramesBarAndDpadWalksItsActions() throws Exception {
        ActivityController<Detail> controller = detail();
        try {
            Detail page = loaded(controller);
            assertTrue("the frame is the same on every page (design/README.md)", page.findViewById(R.id.shell_home).isSelected());
            assertNull("a remote has a key for the way back", page.findViewById(R.id.shell_back));
            assertEquals(View.GONE, page.findViewById(R.id.detail_back).getVisibility());
            page.render(running(), towerRunning());
            int[] order = {R.id.hero_play, R.id.detail_favourite, R.id.detail_options, R.id.detail_end};
            for (int i = 0; i + 1 < order.length; i++) {
                View left = page.findViewById(order[i]), right = page.findViewById(order[i + 1]);
                assertSame("right of action " + i, right, HomeShellTest.focusAfter(page, left, View.FOCUS_RIGHT));
                assertSame("and back", left, HomeShellTest.focusAfter(page, right, View.FOCUS_LEFT));
            }
            View settings = page.findViewById(R.id.detail_stream_controls);
            for (int id : order) {
                assertSame("down from any action are the rows", settings, HomeShellTest.focusAfter(page, page.findViewById(id), View.FOCUS_DOWN));
            }
            assertSame("up from the first row is Play", page.findViewById(R.id.hero_play), HomeShellTest.focusAfter(page, settings, View.FOCUS_UP));
        } finally {
            controller.pause().stop().destroy();
        }
    }

    /**
     * German "Spiel beenden" beside Fortsetzen and the long star label did not fit the TV row, and the row squeezed it into a
     * circle with its label over four lines. Every action is one line high and inside the row, whatever it says.
     */
    @Test
    @Config(qualifiers = "de-w960dp-h540dp-land-television-xhdpi")
    @org.robolectric.annotation.GraphicsMode(org.robolectric.annotation.GraphicsMode.Mode.NATIVE)
    public void onTelevisionQuitGameStaysAOneLineButtonWhenTheRowIsFull() throws Exception {
        ActivityController<Detail> controller = detail();
        try {
            Detail page = loaded(controller);
            page.render(running(), towerRunning());
            View decor = page.getWindow().getDecorView();
            decor.measure(View.MeasureSpec.makeMeasureSpec(1920, View.MeasureSpec.EXACTLY),
                    View.MeasureSpec.makeMeasureSpec(1080, View.MeasureSpec.EXACTLY));
            decor.layout(0, 0, 1920, 1080);
            android.widget.Button end = page.findViewById(R.id.detail_end);
            assertEquals("Quit game keeps its word longest", page.getString(R.string.applist_menu_quit), end.getText().toString());
            assertTrue("wider than tall", end.getWidth() > 2 * end.getHeight());
            View row = (View) end.getParent();
            int before = -1;
            for (int id : new int[] {R.id.hero_play, R.id.detail_favourite, R.id.detail_options, R.id.detail_end}) {
                android.widget.Button action = page.findViewById(id);
                assertTrue("one line, not a squeezed circle", action.getLineCount() <= 1);
                assertEquals("as high as the others", end.getHeight(), action.getHeight());
                assertTrue("beside the last one", action.getLeft() > before);
                before = action.getRight();
            }
            assertTrue("inside the row", before <= row.getWidth());
        } finally {
            controller.pause().stop().destroy();
        }
    }

    /** Tower's library with Portal carrying {@code fields} (store, installed), read the way the page reads it. */
    private GameDetailModel portal(String fields) throws Exception {
        ConsoleRig rig = new ConsoleRig(temporary.newFolder());
        try {
            rig.transport.reply("tower", "library", NativeApiFixtures.ok(NativeApiFixtures.library("t1",
                    "{\"install_id\":\"t-portal\",\"app_id\":11,\"title\":\"Portal\"" + fields + "}")));
            rig.transport.reply("tower", "session", NativeApiFixtures.ok(NativeApiFixtures.IDLE));
            ConsoleSnapshot snapshot = rig.repository.refresh(
                    Collections.singletonList(NativeApiFixtures.nativeHost("tower", "Tower", true)));
            return GameDetailModel.of(snapshot, "tower", 11, "Portal", "Tower", true, true, true);
        } finally {
            rig.close();
        }
    }

    /** The page as its first reload leaves it: the cover loaders it makes once it knows this device's id. */
    private static Detail loaded(ActivityController<Detail> controller) {
        Detail page = controller.get();
        org.robolectric.util.ReflectionHelpers.setField(page, "covers", new CoverLoaders(page, "test-device", 200));
        return page;
    }

    private static ComputerDetails tower() {
        ComputerDetails computer = new ComputerDetails();
        computer.uuid = "tower";
        computer.name = "Tower";
        return computer;
    }

    @Test
    public void aGameNotInstalledOnTheHostSaysSoOverAnUnavailablePlay() throws Exception {
        ActivityController<Detail> controller = detail();
        try {
            Detail page = loaded(controller);
            page.render(portal(",\"installed\":false,\"store\":{\"source\":\"steam\",\"id\":\"400\"}"), tower());
            android.widget.TextView state = page.findViewById(R.id.stage_status);
            assertTrue(state.isShown());
            assertEquals("Not installed on Tower", state.getText().toString());
            assertEquals("a screen reader hears it when it changes", View.ACCESSIBILITY_LIVE_REGION_POLITE, state.getAccessibilityLiveRegion());
            assertTrue("the store is still said", text(page, R.id.hero_line).contains("Steam"));
            assertFalse(page.findViewById(R.id.hero_play).isEnabled());

            page.render(portal(",\"installed\":true"), tower());
            assertFalse(state.getText().toString().contains("Not installed"));
            assertTrue(page.findViewById(R.id.hero_play).isEnabled());
        } finally {
            controller.pause().stop().destroy();
        }
    }

    /** With one PC the line over the title is the store; without a store it says which PC has the game. */
    @Test
    @Config(qualifiers = "television")
    public void theLineOverTheTitleNamesTheStoreOrElseThePc() throws Exception {
        ActivityController<Detail> controller = detail();
        try {
            Detail page = loaded(controller);
            page.render(portal(",\"store\":{\"source\":\"steam\",\"id\":\"400\"}"), tower());
            assertEquals("Steam", text(page, R.id.stage_status));
            page.render(portal(""), tower());
            assertEquals("Tower", text(page, R.id.stage_status));
        } finally {
            controller.pause().stop().destroy();
        }
    }

    /** Held sideways the frame has its bar and the page its own way back, and a Play that cannot start is dimmed. */
    @Test
    @Config(qualifiers = "w800dp-h360dp-land")
    public void sidewaysThePageHasItsOwnWayBackAndADisabledPlayIsDimmed() throws Exception {
        ActivityController<Detail> controller = detail();
        try {
            Detail page = loaded(controller);
            page.render(portal(",\"store\":{\"source\":\"steam\",\"id\":\"400\"}"), tower());
            assertEquals(View.VISIBLE, page.findViewById(R.id.detail_back).getVisibility());
            assertEquals("Steam", text(page, R.id.stage_status));
            View play = page.findViewById(R.id.hero_play);
            assertTrue(play instanceof com.limelight.ui.GlassButton);
            assertTrue(page.findViewById(R.id.detail_favourite) instanceof com.limelight.ui.GlassButton);
            assertTrue(play.isEnabled());
            assertEquals(1f, play.getAlpha(), 0f);
            int enabledTextAlpha = android.graphics.Color.alpha(((android.widget.TextView) play).getCurrentTextColor());
            page.render(portal(",\"installed\":false,\"store\":{\"source\":\"steam\",\"id\":\"400\"}"), tower());
            assertFalse(play.isEnabled());
            assertEquals("disabled glass button uses muted surface + rim rather than raw view-alpha dimming",
                    1f, play.getAlpha(), 0f);
            assertTrue("disabled text ink is clearly muted",
                    android.graphics.Color.alpha(((android.widget.TextView) play).getCurrentTextColor()) < enabledTextAlpha);
        } finally {
            controller.pause().stop().destroy();
        }
    }

    /**
     * Parity with desktop's game page: the game's own "Quit the game when I leave the stream", until now only in the
     * library's long-press menu, is a switch row here. The row flips it, says what leaving now does, and reads as a switch.
     */
    @Test
    public void theGamesOwnQuitOnLeaveIsASwitchRowOnItsPage() throws Exception {
        context.getSharedPreferences("AppQuitOnLeave", Context.MODE_PRIVATE).edit().clear().commit();
        GameDetailModel model = portal(",\"installed\":true");
        ActivityController<Detail> controller = detail();
        try {
            Detail page = loaded(controller);
            page.render(model, tower());
            expandControls(page);
            View row = page.findViewById(R.id.detail_quit_on_leave);
            com.google.android.material.materialswitch.MaterialSwitch toggle =
                    page.findViewById(R.id.detail_quit_on_leave).findViewById(R.id.preference_switch);
            android.widget.TextView note = row.findViewById(android.R.id.summary);
            assertEquals(View.VISIBLE, row.getVisibility());
            assertFalse(toggle.isChecked());
            assertEquals(page.getString(R.string.library_quit_on_leave_off), note.getText().toString());
            android.view.accessibility.AccessibilityNodeInfo info = row.createAccessibilityNodeInfo();
            assertEquals(android.widget.Switch.class.getName(), String.valueOf(info.getClassName()));
            assertTrue(info.isCheckable());
            assertEquals(page.getString(R.string.settings_joined, page.getString(R.string.detail_quit_on_leave),
                    note.getText()), info.getContentDescription().toString());

            row.performClick();
            assertTrue(toggle.isChecked());
            assertTrue(com.limelight.preferences.AppQuitOnLeave.isEnabled(page, "tower", model.source.appUuid, 11));
            assertEquals(page.getString(R.string.library_quit_on_leave_on), note.getText().toString());
            assertTrue(row.createAccessibilityNodeInfo().isChecked());
            assertEquals(page.getString(R.string.settings_joined, page.getString(R.string.detail_quit_on_leave),
                    note.getText()), row.createAccessibilityNodeInfo().getContentDescription().toString());
            assertFalse(info.getContentDescription().toString().contains(note.getText()));

            row.performClick();
            assertFalse(com.limelight.preferences.AppQuitOnLeave.isEnabled(page, "tower", model.source.appUuid, 11));
        } finally {
            controller.pause().stop().destroy();
        }
    }

    @Test
    public void settingsOpensThisGamesOverridesEvenWithoutASharedProfile() throws Exception {
        GameDetailModel model = portal(",\"installed\":true");
        ActivityController<Detail> controller = detail();
        try {
            Detail page = loaded(controller);
            page.render(model, tower());
            assertEquals(View.GONE, page.findViewById(R.id.detail_profile_choose).getVisibility());
            expandControls(page);
            View row = page.findViewById(R.id.detail_profile);
            assertTrue(((android.widget.TextView) row.findViewById(android.R.id.summary)).getText().toString()
                    .contains(page.getString(R.string.game_uses_defaults)));
            assertTrue(row.isShown() && row.isFocusable());
            assertTrue(row.getContentDescription().toString().contains(page.getString(R.string.game_settings_action)));
            assertTrue(row.performClick());
            assertNull(assertOpensGameSettings(page, model).getStringExtra("focus_key"));
            assertFalse("a single way into stream settings", labels(options(page)).contains(page.getString(R.string.game_settings_action)));
            View controls = page.findViewById(R.id.detail_controller);
            assertEquals(android.widget.Button.class.getName(), controls.createAccessibilityNodeInfo().getClassName());
            assertEquals(page.getString(R.string.game_uses_defaults), line(controls));
            assertEquals(page.getString(R.string.settings_joined, page.getString(R.string.settings_section_controller),
                    page.getString(R.string.game_uses_defaults)), controls.getContentDescription().toString());
            // The Controller row opens the same settings at their Controller rows.
            assertTrue(controls.performClick());
            assertEquals("emulated_controller", assertOpensGameSettings(page, model).getStringExtra("focus_key"));

            com.limelight.preferences.HostStreamProfile own = new com.limelight.preferences.HostStreamProfile();
            own.emulatedController = "xbox";
            com.limelight.preferences.AppStreamSettings.save(page, "tower", model.source.appUuid, model.appId, own);
            page.render(model, tower());
            assertEquals(page.getString(R.string.game_uses_overrides), line(controls));
        } finally {
            controller.pause().stop().destroy();
        }
    }

    private static String line(View row) {
        return ((android.widget.TextView) row.findViewById(android.R.id.summary)).getText().toString();
    }

    private static Intent assertOpensGameSettings(Detail page, GameDetailModel model) {
        Intent next = shadowOf(page).getNextStartedActivity();
        assertEquals(com.limelight.preferences.HostStreamSettings.class.getName(), next.getComponent().getClassName());
        assertEquals("GAME", next.getStringExtra("mode"));
        assertEquals("tower", next.getStringExtra("host_uuid"));
        assertEquals(model.appId, next.getIntExtra("app_id", -1));
        assertEquals(model.source.appUuid, next.getStringExtra("app_uuid"));
        assertEquals(model.title, next.getStringExtra("app_name"));
        assertNull(shadowOf(page).getNextStartedActivity());
        return next;
    }

    /** The page's Options, opened with its button. */
    private static android.widget.ListView options(Detail page) {
        assertTrue(page.findViewById(R.id.detail_options).performClick());
        shadowOf(android.os.Looper.getMainLooper()).idle();
        return ((androidx.appcompat.app.AlertDialog) org.robolectric.shadows.ShadowDialog.getLatestDialog()).getListView();
    }

    private static java.util.List<String> labels(android.widget.ListView list) {
        java.util.List<String> labels = new java.util.ArrayList<>();
        for (int i = 0; i < list.getCount(); i++) labels.add(list.getItemAtPosition(i).toString());
        return labels;
    }

    private static void choose(Detail page, String label) {
        android.widget.ListView list = options(page);
        int at = labels(list).indexOf(label);
        assertTrue(label + " is in " + labels(list), at >= 0);
        list.performItemClick(null, at, list.getItemIdAtPosition(at));
        shadowOf(android.os.Looper.getMainLooper()).idle();
    }

    /** Another picture for the game is chosen in a sheet over its page. */
    @Test
    public void anotherPictureIsChosenFromTheOptions() throws Exception {
        ActivityController<Detail> controller = detail();
        try {
            Detail page = loaded(controller);
            page.render(running(), towerRunning());
            choose(page, page.getString(R.string.picture_choose));
            android.app.Dialog options = org.robolectric.shadows.ShadowDialog.getLatestDialog();
            for (int i = 0; i < 250 && !(options instanceof com.limelight.ui.ActionSheet); i++) {
                Thread.sleep(20);
                shadowOf(android.os.Looper.getMainLooper()).idle();
                options = org.robolectric.shadows.ShadowDialog.getLatestDialog();
            }
            assertTrue("the sheet", options instanceof com.limelight.ui.ActionSheet && options.isShowing());
            options.dismiss();
        } finally {
            controller.pause().stop().destroy();
        }
    }

    /** A TV's page is low: hiding a game is in its Options and not a row, everywhere else it is both. */
    @Test
    @Config(qualifiers = "television")
    public void onTelevisionOptionsHasEverythingTheRowsLeaveOut() throws Exception {
        ActivityController<Detail> controller = detail();
        try {
            Detail page = loaded(controller);
            page.render(running(), towerRunning());
            assertEquals(View.GONE, page.findViewById(R.id.detail_hide).getVisibility());
            java.util.List<String> labels = labels(options(page));
            assertEquals(page.getString(R.string.applist_menu_quit), labels.get(0));
            assertFalse(labels.contains(page.getString(R.string.game_settings_action)));
            assertEquals(page.getString(R.string.applist_menu_hide_app), labels.get(labels.size() - 1));
        } finally {
            controller.pause().stop().destroy();
        }
    }

    /** The page hides the game here, at once in its row and for good in the store that Home reads. */
    @Test
    public void hidingTheGameIsKeptForHomeAndCanBeTakenBack() throws Exception {
        ConsoleRig rig = new ConsoleRig(temporary.newFolder());
        ActivityController<Detail> controller = detail();
        try {
            rig.seedTower();
            ComputerDetails host = NativeApiFixtures.nativeHost("tower", "Tower", true);
            ConsoleSnapshot snapshot = rig.repository.refresh(Collections.singletonList(host));
            Detail page = loaded(controller);
            org.robolectric.util.ReflectionHelpers.setField(page, "repository", rig.repository);
            HostFeed feed = org.robolectric.util.ReflectionHelpers.getField(page, "feed");
            feed.update(host);
            page.render(GameDetailModel.of(snapshot, "tower", 11, "Portal", "Tower", true, true, true), host);
            expandControls(page);
            View row = page.findViewById(R.id.detail_hide);
            assertTrue(row.isShown());
            for (boolean hidden : new boolean[] {true, false}) {
                row.performClick();
                assertEquals(hidden, ((android.widget.CompoundButton) row.findViewById(R.id.preference_switch)).isChecked());
                org.robolectric.util.ReflectionHelpers.<java.util.concurrent.ExecutorService>getField(page, "worker")
                        .submit(() -> { }).get(5, java.util.concurrent.TimeUnit.SECONDS);
                for (ConsoleSnapshot.Source source : rig.repository.cached(Collections.singletonList(host)).host("tower").sources) {
                    assertEquals(source.title, hidden && source.appId == 11, source.hidden);
                }
            }
        } finally {
            controller.pause().stop().destroy();
            rig.close();
        }
    }

    /** A native library entry has no UUID: what this page saves must still reach a start from the PC's own list. */
    @Test
    public void aNativeLibraryGameIsSavedUnderTheUuidThePcsListGivesIt() throws Exception {
        GameDetailModel model = portal(",\"installed\":true");
        try (java.io.OutputStream out = com.limelight.utils.CacheHelper.openCacheFileForOutput(
                context.getCacheDir(), "applist", "tower")) {
            out.write(("<root status_code=\"200\"><App><AppTitle>Portal</AppTitle><ID>11</ID><UUID>T-PORTAL</UUID></App>"
                    + "<App><AppTitle>Plain</AppTitle><ID>12</ID></App></root>")
                    .getBytes(java.nio.charset.StandardCharsets.UTF_8));
        }
        com.limelight.nativeapi.CachedAppListSource list =
                new com.limelight.nativeapi.CachedAppListSource(context.getCacheDir());
        assertEquals("T-PORTAL", list.uuidOf(tower(), model.source.installId, 11));
        assertEquals("an id the host made up is not a UUID of its list", "", list.uuidOf(tower(), "made-up", 12));
        assertEquals("a list from before the game was added", "t-new", list.uuidOf(tower(), "t-new", 13));

        ComputerDetails launches = tower();
        launches.permission = ComputerDetails.PERMISSION_LIST | ComputerDetails.PERMISSION_LAUNCH;
        ActivityController<Detail> controller = detail();
        try {
            Detail page = loaded(controller);
            page.listedUuid = "T-PORTAL";
            context.getSharedPreferences("ControllerMapLayers", Context.MODE_PRIVATE).edit()
                    .putString("tower/uuid:T-PORTAL", "{\"pad\":{\"b96\":0}}").commit();
            com.limelight.preferences.AppQuitOnLeave.setEnabled(page, "tower", "T-PORTAL", 99, true);
            page.render(model, launches);
            expandControls(page);
            com.google.android.material.materialswitch.MaterialSwitch toggle =
                    page.findViewById(R.id.detail_quit_on_leave).findViewById(R.id.preference_switch);
            assertTrue("set in the PC's list, before the game's id moved", toggle.isChecked());
            page.findViewById(R.id.detail_quit_on_leave).performClick();
            assertFalse(com.limelight.preferences.AppQuitOnLeave.isEnabled(page, "tower", "T-PORTAL", 11));
            page.findViewById(R.id.detail_quit_on_leave).performClick();
            assertTrue(com.limelight.preferences.AppQuitOnLeave.isEnabled(page, "tower", "T-PORTAL", 11));
            assertTrue(page.findViewById(R.id.detail_profile).performClick());
            assertEquals("T-PORTAL", shadowOf(page).getNextStartedActivity().getStringExtra("app_stable_id"));
            View controls = page.findViewById(R.id.detail_controller);
            assertEquals(page.getString(R.string.game_uses_overrides), line(controls));
            assertTrue(controls.performClick());
            assertEquals("T-PORTAL", shadowOf(page).getNextStartedActivity().getStringExtra("app_stable_id"));
        } finally {
            context.getSharedPreferences("ControllerMapLayers", Context.MODE_PRIVATE).edit().clear().commit();
            context.getSharedPreferences("AppQuitOnLeave", Context.MODE_PRIVATE).edit().clear().commit();
            controller.pause().stop().destroy();
        }
    }

    /**
     * Android 7.1 and older take a next-focus target even when it is gone, and focus then stays put: Down from Favourite
     * must reach the rows under the buttons while Quit game is hidden, and Right must reach Quit game when it shows.
     */
    @Test
    @Config(sdk = 25)
    public void fromFavouriteDownReachesTheRowsBelowAndRightReachesQuitGameOnlyWhileItShows() throws Exception {
        GameDetailModel model = portal(",\"installed\":true");
        ActivityController<Detail> controller = detail();
        try {
            Detail page = loaded(controller);
            page.render(model, tower());
            View favourite = page.findViewById(R.id.detail_favourite), options = page.findViewById(R.id.detail_options);
            View end = page.findViewById(R.id.detail_end);
            View expand = page.findViewById(R.id.detail_stream_controls);
            View settings = page.findViewById(R.id.detail_profile), quitOnLeave = page.findViewById(R.id.detail_quit_on_leave);
            assertEquals(View.GONE, end.getVisibility());
            assertEquals(View.VISIBLE, quitOnLeave.getVisibility());
            layOut(page);
            for (View action : new View[] {favourite, options}) {
                assertEquals(View.NO_ID, action.getNextFocusDownId());
                assertEquals(View.NO_ID, action.getNextFocusRightId());
                assertSame(expand, action.focusSearch(View.FOCUS_DOWN));
            }
            expandControls(page);
            layOut(page);
            assertSame(settings, expand.focusSearch(View.FOCUS_DOWN));
            assertSame(page.findViewById(R.id.detail_controller), settings.focusSearch(View.FOCUS_DOWN));
            assertSame(quitOnLeave, page.findViewById(R.id.detail_controller).focusSearch(View.FOCUS_DOWN));

            page.render(running(), towerRunning());
            layOut(page);
            assertSame(options, favourite.focusSearch(View.FOCUS_RIGHT));
            assertSame(end, options.focusSearch(View.FOCUS_RIGHT));
            // This wide window puts the opt-in Steam action beside the stream controls.
            View lookup = end.focusSearch(View.FOCUS_DOWN);
            android.widget.TextView label = lookup.findViewById(android.R.id.title);
            assertEquals(page.getString(R.string.game_info_steam_get), label.getText().toString());
            assertSame(settings, lookup.focusSearch(View.FOCUS_DOWN));
            // Collapse the settings again. Left reaches the single button in the other column.
            expand.performClick();
            layOut(page);
            assertFalse(settings.isShown());
            assertSame(expand, lookup.focusSearch(View.FOCUS_LEFT));
            // A narrow window stacks the same action over the stream controls.
            layOut(page, 460);
            assertSame(lookup, end.focusSearch(View.FOCUS_DOWN));
            assertSame(expand, lookup.focusSearch(View.FOCUS_DOWN));
        } finally {
            controller.pause().stop().destroy();
        }
    }

    @Test
    public void aSavedAccountDoesNotHideTheChoiceToLoadSteamDetails() throws Exception {
        try (ActivityController<Detail> controller = detail()) {
            Detail page = loaded(controller);
            page.render(running(), towerRunning());
            page.bindFactsForTest(new org.json.JSONObject().put("summary", "Existing account"));
            assertEquals(View.VISIBLE, page.findViewById(R.id.detail_steam).getVisibility());
            page.bindFactsForTest(new org.json.JSONObject().put("nightjar_source", "steam").put("summary", "Store entry"));
            assertEquals(View.GONE, page.findViewById(R.id.detail_steam).getVisibility());
        }
    }

    /** With an IGDB key the page can always ask IGDB, and a key it refuses is said, not swallowed. */
    @Test
    public void withAKeyIgdbCanBeAskedAgainAndARefusedKeyIsSaid() throws Exception {
        GameInfo previous = org.robolectric.util.ReflectionHelpers.getStaticField(GameInfo.class, "instance");
        GameInfo.keyPrefs(context).edit().putString(GameInfo.KEY_IGDB_ID, "id").putString(GameInfo.KEY_IGDB_SECRET, "secret").commit();
        org.robolectric.util.ReflectionHelpers.setStaticField(GameInfo.class, "instance", new GameInfo(temporary.newFolder(),
                request -> new GameInfoModel.Reply(400, "", null), () -> GameInfo.keys(context), true));
        try (ActivityController<Detail> controller = detail()) {
            Detail page = loaded(controller);
            page.render(running(), towerRunning());
            android.view.View steam = action(page, R.string.game_info_steam_get), igdb = action(page, R.string.game_info_igdb_get);
            // Its own lookup ends without an answer: both sources are offered.
            for (int i = 0; i < 400 && igdb.getVisibility() != View.VISIBLE; i++) {
                Thread.sleep(5);
                org.robolectric.shadows.ShadowLooper.idleMainLooper();
            }
            assertEquals(View.VISIBLE, igdb.getVisibility());
            assertEquals(View.VISIBLE, steam.getVisibility());
            igdb.performClick();
            android.app.Dialog dialog = null;
            for (int i = 0; i < 400 && dialog == null; i++) {
                Thread.sleep(5);
                org.robolectric.shadows.ShadowLooper.idleMainLooper();
                dialog = org.robolectric.shadows.ShadowDialog.getLatestDialog();
            }
            assertTrue(dialog != null);
            assertEquals(page.getString(R.string.game_info_igdb_refused),
                    ((android.widget.TextView) dialog.findViewById(android.R.id.message)).getText().toString());
            dialog.dismiss();
            android.widget.TextView source = page.findViewById(R.id.detail_about_source);
            page.bindFactsForTest(new org.json.JSONObject().put("nightjar_source", "steam").put("summary", "Store entry").put("filled", true));
            assertEquals(View.GONE, steam.getVisibility());
            assertEquals(View.VISIBLE, igdb.getVisibility());
            assertEquals("Steam · IGDB.com", source.getText().toString());
            page.bindFactsForTest(new org.json.JSONObject().put("nightjar_source", "steam").put("publisher", "Its maker").put("filled", true));
            assertTrue("clear of the facts above", ((android.view.ViewGroup.MarginLayoutParams)
                    page.findViewById(R.id.detail_steam).getLayoutParams()).topMargin > 0);
            page.bindFactsForTest(new org.json.JSONObject().put("summary", "Its own"));
            assertEquals(View.VISIBLE, steam.getVisibility());
            assertEquals(View.GONE, igdb.getVisibility());
            assertEquals("IGDB.com", source.getText().toString());
        } finally {
            GameInfo.keyPrefs(context).edit().clear().commit();
            org.robolectric.util.ReflectionHelpers.setStaticField(GameInfo.class, "instance", previous);
        }
    }

    /** The row that asks a source for the game's info, by its name. */
    private static View action(Detail page, int name) {
        android.view.ViewGroup rows = (android.view.ViewGroup) ((android.view.ViewGroup) page.findViewById(R.id.detail_steam)).getChildAt(0);
        for (int i = 0; i < rows.getChildCount(); i++) {
            android.widget.TextView title = rows.getChildAt(i).findViewById(android.R.id.title);
            if (page.getString(name).contentEquals(title.getText())) return rows.getChildAt(i);
        }
        throw new AssertionError("no such row");
    }

    /** All of it anew, as the window does when something asks for it while it is laid out. */
    private static void layOut(Detail page) {
        layOut(page, 1080);
    }

    private static void layOut(Detail page, int width) {
        View decor = page.getWindow().getDecorView();
        forceLayout(decor);
        decor.measure(View.MeasureSpec.makeMeasureSpec(width, View.MeasureSpec.EXACTLY), View.MeasureSpec.makeMeasureSpec(4000, View.MeasureSpec.EXACTLY));
        decor.layout(0, 0, width, 4000);
    }

    private static void forceLayout(View view) {
        view.forceLayout();
        if (!(view instanceof android.view.ViewGroup)) return;
        for (int i = 0; i < ((android.view.ViewGroup) view).getChildCount(); i++) forceLayout(((android.view.ViewGroup) view).getChildAt(i));
    }

    /**
     * The row follows the library's long-press menu: without the launch permission every Disconnect would ask the PC to
     * quit and fail, and a page without the game's library entry has no UUID, so it would write a key the stream never reads.
     */
    @Test
    public void quitOnLeaveNeedsTheLaunchPermissionAndTheGamesLibraryEntry() throws Exception {
        context.getSharedPreferences("AppQuitOnLeave", Context.MODE_PRIVATE).edit().clear().commit();
        GameDetailModel model = portal(",\"installed\":true");
        GameDetailModel unlisted = GameDetailModel.of(ConsoleSnapshot.empty(), "tower", 11, "Portal", "Tower", true, true, true);
        assertNull(unlisted.source);
        ComputerDetails viewOnly = tower();
        viewOnly.permission = ComputerDetails.PERMISSION_LIST;
        ComputerDetails launches = tower();
        launches.permission = ComputerDetails.PERMISSION_LIST | ComputerDetails.PERMISSION_LAUNCH;
        assertFalse(GameDetailActivity.offersQuitOnLeave(model, viewOnly));
        assertFalse(GameDetailActivity.offersQuitOnLeave(unlisted, launches));
        assertFalse(GameDetailActivity.offersQuitOnLeave(model, null));
        assertTrue(GameDetailActivity.offersQuitOnLeave(model, launches));

        ActivityController<Detail> controller = detail();
        try {
            Detail page = loaded(controller);
            assertFalse(page.findViewById(R.id.detail_stream_controls).isShown());
            View row = page.findViewById(R.id.detail_quit_on_leave);
            page.render(model, viewOnly);
            expandControls(page);
            assertEquals(View.GONE, row.getVisibility());
            page.render(unlisted, tower());
            assertEquals(View.GONE, row.getVisibility());
            row.performClick();
            assertFalse("a hidden row writes nothing",
                    com.limelight.preferences.AppQuitOnLeave.isEnabled(page, "tower", null, 11));
            page.render(model, launches);
            assertEquals(View.VISIBLE, row.getVisibility());
        } finally {
            controller.pause().stop().destroy();
        }
    }
}
