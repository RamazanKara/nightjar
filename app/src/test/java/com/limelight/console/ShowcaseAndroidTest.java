/** Showcase on Android: poster grid under Your games, first-press Play, kept launch stage, game page facts row, and sideways phone TV stage. */
package com.limelight.console;

import static org.junit.Assert.assertEquals;
import static org.junit.Assert.assertFalse;
import static org.junit.Assert.assertNotNull;
import static org.junit.Assert.assertNull;
import static org.junit.Assert.assertTrue;
import static org.robolectric.Shadows.shadowOf;

import android.app.Application;
import android.content.Intent;
import android.graphics.Rect;
import android.os.Looper;
import android.preference.PreferenceManager;
import android.view.KeyEvent;
import android.view.View;
import android.view.ViewGroup;
import android.widget.LinearLayout;
import android.widget.TextView;

import androidx.appcompat.app.AppCompatActivity;
import androidx.core.view.ViewCompat;
import androidx.recyclerview.widget.RecyclerView;

import com.limelight.PcViewLifecycleTest;
import com.limelight.R;
import com.limelight.nativeapi.ConsoleSnapshot;
import com.limelight.nativeapi.NativeApiFixtures;
import com.limelight.nvstream.http.ComputerDetails;
import com.limelight.preferences.HostStreamProfile;
import com.limelight.preferences.StreamProfiles;
import com.limelight.ui.ConnectingRing;
import com.limelight.ui.ConnectingScreen;
import com.limelight.ui.CoverCard;
import com.limelight.ui.Motion;
import com.limelight.ui.PluginContext;
import com.limelight.ui.PluginSession;
import com.limelight.ui.ShellTopBar;

import org.junit.After;
import org.junit.Test;
import org.junit.runner.RunWith;
import org.robolectric.Robolectric;
import org.robolectric.RobolectricTestRunner;
import org.robolectric.RuntimeEnvironment;
import org.robolectric.android.controller.ActivityController;
import org.robolectric.annotation.Config;
import org.robolectric.annotation.GraphicsMode;
import org.robolectric.shadows.ShadowLooper;
import org.robolectric.util.ReflectionHelpers;

import java.util.ArrayList;
import java.util.Collections;
import java.util.List;
import java.util.concurrent.TimeUnit;
import java.util.concurrent.atomic.AtomicInteger;

@RunWith(RobolectricTestRunner.class)
@Config(sdk = 34, application = Application.class,
        shadows = {PcViewLifecycleTest.NoNativeMoonBridge.class, PluginHomeCase.NoTable.class},
        instrumentedPackages = {"com.limelight.nvstream.jni", "com.limelight.ui.PluginContext$Loader"})
public class ShowcaseAndroidTest extends PluginHomeCase {
    public static class StreamHost extends AppCompatActivity {
        @Override protected void onCreate(android.os.Bundle state) {
            setTheme(R.style.StreamTheme);
            super.onCreate(state);
        }
    }

    public static class FactsDetail extends GameDetailShellTest.Detail {
        @Override protected void lookUpFacts(GameInfo.Game game, java.util.function.Consumer<org.json.JSONObject> show) {
            try {
                show.accept(new org.json.JSONObject()
                        .put("summary", "Test chambers with portals.")
                        .put("release_year", 2011)
                        .put("aggregated_rating", 95.0)
                        .put("time_to_beat", new org.json.JSONObject().put("normally", "9")));
            } catch (org.json.JSONException e) {
                throw new IllegalStateException(e);
            }
        }
    }

    @After public void resetFontAndMotion() {
        RuntimeEnvironment.setFontScale(1f);
        PreferenceManager.getDefaultSharedPreferences(context).edit().remove(Motion.REDUCE_MOTION).commit();
    }

    /** Seeds Showcase Home with 12 games including 5 recently played and 2 favourites so "Your games" and "All games" both show. */
    private void seedShowcaseWithYours(HomeShellTest.Home home) throws Exception {
        ConsoleRig rig = new ConsoleRig(temporary.newFolder());
        try {
            ComputerDetails pc = NativeApiFixtures.nativeHost("tower", "Tower", true);
            long now = System.currentTimeMillis() / 1000L;
            String[] games = new String[12];
            for (int i = 0; i < games.length; i++) {
                games[i] = "{\"install_id\":\"t-" + (i + 1) + "\",\"app_id\":" + (i + 1)
                        + ",\"title\":\"Game " + (i + 1) + "\",\"installed\":true"
                        + (i < 5 ? ",\"last_played\":" + (now - (i + 1) * 3600L) : "") + "}";
            }
            rig.transport.reply("tower", "library", NativeApiFixtures.ok(NativeApiFixtures.library("r1", games)));
            rig.transport.reply("tower", "session", NativeApiFixtures.ok(NativeApiFixtures.IDLE));
            rig.repository.setFavourite("tower", "Tower", 4, "Game 4", true);
            rig.repository.setFavourite("tower", "Tower", 6, "Game 6", true);
            HomeModel next = HomeModel.of(rig.repository.refresh(Collections.singletonList(pc)), Collections.singleton("tower"));
            ReflectionHelpers.<HomeFocusManager>getField(home, "focus").submitKeepingFocus(next);
            ReflectionHelpers.<HomeChrome>getField(home, "chrome").onContent();
            lay(home);
        } finally {
            rig.close();
        }
    }

    /** Feature 1: Showcase opens in a poster grid with captions under Your games, preserving user-chosen Rows and keeping Panorama untouched. */
    @Test public void showcaseOpensWithYoursShelfAndPosterGridUnderneath() throws Exception {
        for (String size : new String[] {"w411dp-h960dp-port", "w750dp-h832dp-port", "w832dp-h750dp-land", "w1280dp-h800dp-land"}) {
            try (ActivityController<HomeShellTest.Home> controller = open("showcase", size)) {
                HomeShellTest.Home home = controller.get();
                seedShowcaseWithYours(home);
                RecyclerView list = list(home);
                assertTrue(size + " uses grid adapter", list.getAdapter() instanceof ConsoleHomeListAdapter);
                RecyclerView yours = list.findViewById(R.id.shelf_cards);
                assertNotNull(size + " has Your games shelf", yours);
                assertTrue(size + " Your games has wide covers", yours.getChildCount() > 0);
                View firstWide = yours.getChildAt(0).findViewById(R.id.console_cover_frame);
                assertTrue(size + " wide cover ratio", firstWide.getWidth() > firstWide.getHeight());

                // Scroll to the All games poster grid below Your games.
                list.scrollBy(0, root(home).getHeight() / 2);
                lay(home);
                List<View> posters = new ArrayList<>();
                for (View frame : shown(home, all(list, R.id.console_cover_frame))) {
                    if (!isIn(yours, frame)) posters.add(frame);
                }
                assertFalse(size + " has poster grid covers", posters.isEmpty());
                View poster = posters.get(0);
                assertTrue(size + " poster cover is taller than wide: " + poster.getWidth() + "x" + poster.getHeight(),
                        poster.getHeight() > poster.getWidth());
                View card = (View) poster.getParent();
                TextView caption = card.findViewById(R.id.console_title);
                assertNotNull(caption);
                assertEquals(size + " caption shown under cover", View.VISIBLE, caption.getVisibility());
            }
        }

        // Panorama must remain in Rows layout with no Showcase grid override.
        try (ActivityController<HomeShellTest.Home> controller = open("panorama", "w411dp-h960dp-port")) {
            assertTrue(list(controller.get()).getAdapter() instanceof ConsoleHomeAdapter);
        }
    }

    /** Feature 1 + D-pad: TV Showcase shows plain "Your games" heading, View beside "All games", and column-preserving handoff. */
    @Test public void tvShowcasePlainHeadingAndColumnPreservingHandoff() throws Exception {
        androidx.test.platform.app.InstrumentationRegistry.getInstrumentation().setInTouchMode(false);
        try (ActivityController<HomeShellTest.Home> controller = open("showcase", "w960dp-h540dp-land-television")) {
            HomeShellTest.Home home = controller.get();
            seedShowcaseWithYours(home);
            RecyclerView list = list(home);
            RecyclerView yours = list.findViewById(R.id.shelf_cards);
            assertNotNull("TV has Your games shelf", yours);
            View yoursRow = list.findContainingItemView(yours);
            assertNotNull(yoursRow);
            View yoursViewBtn = yoursRow.findViewById(R.id.console_view);
            assertTrue("Your games heading is plain on TV", yoursViewBtn == null || !yoursViewBtn.isShown());

            // Focus second card in Your games and press Down to enter All games below.
            View second = yours.getChildAt(1);
            assertNotNull(second);
            assertTrue(second.requestFocus());
            lay(home);
            int beforeCenterX = bounds(home, second).centerX();
            press(home, KeyEvent.KEYCODE_DPAD_DOWN);
            View afterDown = root(home).findFocus();
            assertNotNull(afterDown);
            assertFalse("Down leaves Your games shelf", isIn(yours, afterDown));

            // If we landed on the "All games" heading, one more Down enters a poster cover.
            if (afterDown.findViewById(R.id.console_cover_frame) == null) {
                press(home, KeyEvent.KEYCODE_DPAD_DOWN);
                afterDown = root(home).findFocus();
            }
            assertNotNull("landed on a poster card", afterDown.findViewById(R.id.console_cover_frame));
            assertTrue("TV poster card stays fully opaque (not faded out by fadeHeadings)", afterDown.getAlpha() >= 0.99f);
            assertTrue("View button is shown on All games header", list.findViewById(R.id.console_view).isShown());
            int colDelta = Math.abs(bounds(home, afterDown).centerX() - beforeCenterX);
            assertTrue("column preserved within a cover width: delta=" + colDelta, colDelta < afterDown.getWidth());

            // Press Up back to Your games (may stop on All games heading first).
            press(home, KeyEvent.KEYCODE_DPAD_UP);
            if (!isIn(yours, root(home).findFocus())) press(home, KeyEvent.KEYCODE_DPAD_UP);
            assertTrue("Up returns to Your games shelf", isIn(yours, root(home).findFocus()));
            assertEquals("Up returns to the same card", second.getContentDescription(), root(home).findFocus().getContentDescription());
        }
    }

    /** Feature 2: First press on a cover arms Play (inline on grid, stage Play on Your games), second launches, Back/outside dismisses. */
    @Test public void firstPressArmsPlaySecondLaunchesAndBackOrOutsideDismisses() throws Exception {
        androidx.test.platform.app.InstrumentationRegistry.getInstrumentation().setInTouchMode(true);
        try (ActivityController<HomeShellTest.Home> controller = open("showcase", "w411dp-h960dp-port")) {
            HomeShellTest.Home home = controller.get();
            seedShowcaseWithYours(home);
            ShowcaseCoverPlay coverPlay = ReflectionHelpers.getField(home, "coverPlay");
            assertNotNull(coverPlay);
            RecyclerView list = list(home);
            RecyclerView yours = list.findViewById(R.id.shelf_cards);
            assertNotNull(yours);

            // Tap a card in Your games while Stage Play is visible -> turns stage immediately, no duplicate inline Play on touch.
            View second = yours.getChildAt(1);
            String secondName = second.getContentDescription().toString().split(", ")[0];
            second.performClick();
            lay(home);
            assertEquals("first tap on Your games turns stage to that game",
                    secondName, ((TextView) stage(home).findViewById(R.id.hero_title)).getText().toString());
            assertFalse("touch tap on Your games uses stage Play without a duplicate cover overlay", coverPlay.hasActiveBack());

            // Scroll to the poster grid where Stage Play is scrolled off-screen, then tap a poster cover.
            list.scrollBy(0, root(home).getHeight());
            lay(home);
            View posterCard = null;
            for (View frame : shown(home, all(list, R.id.console_cover_frame))) {
                if (!isIn(yours, frame)) {
                    posterCard = (View) frame.getParent();
                    while (!posterCard.isFocusable()) posterCard = (View) posterCard.getParent();
                    break;
                }
            }
            assertNotNull("poster card visible", posterCard);
            CoverCard cover = (CoverCard) posterCard;
            assertFalse(cover.isCoverPlayArmed());

            posterCard.performClick();
            lay(home);
            assertTrue("first press brings inline Play onto poster cover", cover.isCoverPlayArmed());
            assertTrue("TalkBack announces Play when armed",
                    posterCard.getContentDescription().toString().startsWith(home.getString(R.string.library_play)));

            // Back takes Play off the cover.
            assertTrue("Back consumes dismissal", coverPlay.onBackPressed());
            assertFalse("Play taken off cover", cover.isCoverPlayArmed());
            assertFalse(coverPlay.hasActiveBack());

            // Arm again and verify outside touch takes Play off the cover.
            posterCard.performClick();
            lay(home);
            assertTrue("re-armed on poster cover", cover.isCoverPlayArmed());
            long now = android.os.SystemClock.uptimeMillis();
            android.view.MotionEvent outside = android.view.MotionEvent.obtain(now, now,
                    android.view.MotionEvent.ACTION_DOWN, 1f, 1f, 0);
            home.dispatchTouchEvent(outside);
            outside.recycle();
            assertFalse("outside tap takes Play off cover", cover.isCoverPlayArmed());
        }

        // TV D-pad: first press on a poster arms Play, Back dismisses and keeps focus on the cover, D-pad move dismisses.
        androidx.test.platform.app.InstrumentationRegistry.getInstrumentation().setInTouchMode(false);
        try (ActivityController<HomeShellTest.Home> controller = open("showcase", "w960dp-h540dp-land-television")) {
            HomeShellTest.Home home = controller.get();
            seedShowcaseWithYours(home);
            ShowcaseCoverPlay coverPlay = ReflectionHelpers.getField(home, "coverPlay");
            RecyclerView list = list(home);
            RecyclerView yours = list.findViewById(R.id.shelf_cards);
            View second = yours.getChildAt(1);
            assertTrue(second.requestFocus());
            lay(home);
            // Move down into the All games poster grid.
            press(home, KeyEvent.KEYCODE_DPAD_DOWN);
            if (root(home).findFocus().findViewById(R.id.console_cover_frame) == null) {
                press(home, KeyEvent.KEYCODE_DPAD_DOWN);
            }
            View focusedPoster = root(home).findFocus();
            assertTrue("focused view is a CoverCard", focusedPoster instanceof CoverCard);
            CoverCard tvCover = (CoverCard) focusedPoster;
            focusedPoster.performClick();
            lay(home);
            assertTrue("TV first press brings Play onto poster cover", tvCover.isCoverPlayArmed());
            assertTrue("TV Back takes Play off cover", coverPlay.onBackPressed());
            assertFalse("TV Play taken off cover", tvCover.isCoverPlayArmed());
            assertEquals("TV Back keeps focus on the cover", focusedPoster, root(home).findFocus());
            // Re-arm and move D-pad right -> disarms cleanly.
            focusedPoster.performClick();
            lay(home);
            assertTrue(tvCover.isCoverPlayArmed());
            press(home, KeyEvent.KEYCODE_DPAD_RIGHT);
            assertFalse("moving D-pad focus dismisses armed cover Play", tvCover.isCoverPlayArmed());
        }
    }

    /** Feature 5: Sideways phone gets compact TV stage, icon-only top bar, plain heading; low non-touch window gets horizontal strip. */
    @Test public void sidewaysPhoneUsesSlimTvStageAndLowNonTouchUsesStrip() throws Exception {
        StreamProfiles.create(context, "Desk", new HostStreamProfile());
        StreamProfiles.create(context, "Couch", new HostStreamProfile());

        // Sideways phone (852x393 touch handheld): slim stage + icon-only ShellTopBar + plain Your games heading.
        try (ActivityController<HomeShellTest.Home> controller = open("showcase", "w852dp-h393dp-land")) {
            HomeShellTest.Home home = controller.get();
            PluginStage plugin = ((GameStage) stage(home)).plugin;
            assertTrue("sideways phone is slim", plugin.isSlim());
            assertFalse("touch sideways phone is not strip", plugin.isStrip());
            ShellTopBar bar = home.findViewById(R.id.shell_top);
            assertNotNull(bar);
            assertTrue("top bar is slim on sideways phone", bar.isSlim());
            assertEquals("app name hidden (0 width) on sideways phone", 0, bar.findViewById(R.id.shell_name).getWidth());
            View play = stage(home).findViewById(R.id.hero_play);
            assertTrue("Play fits cleanly on sideways phone", bounds(home, play).bottom <= root(home).getHeight());
        }

        // Low non-touch window (e.g. desktop / Chromebook 720x360): horizontal STRIP keeping profile width and Down to games.
        androidx.test.platform.app.InstrumentationRegistry.getInstrumentation().setInTouchMode(false);
        RuntimeEnvironment.setQualifiers("w720dp-h360dp-land-420dpi-notouch");
        PluginSession.choose(context, "use", "showcase", "");
        try (ActivityController<HomeShellTest.Home> controller = Robolectric.buildActivity(HomeShellTest.Home.class).setup().visible()) {
            HomeShellTest.Home home = controller.get();
            ComputerDetails pc = NativeApiFixtures.nativeHost("tower", "Tower", true);
            showHosts(home, 14, pc);
            ReflectionHelpers.<HomeChrome>getField(home, "chrome").onContent();
            lay(home);
            PluginStage plugin = ((GameStage) stage(home)).plugin;
            assertTrue("low non-touch window uses strip", plugin.isStrip());
            View play = stage(home).findViewById(R.id.hero_play);
            View title = stage(home).findViewById(R.id.hero_title);
            assertTrue("strip places Play to the right of title", bounds(home, play).left >= bounds(home, title).left);
            View profile = stage(home).findViewById(R.id.hero_profile);
            if (profile != null && profile.getVisibility() == View.VISIBLE) {
                assertTrue("profile pill keeps full label width in strip", profile.getWidth() > profile.getHeight());
            }
            assertTrue(play.requestFocus());
            press(home, KeyEvent.KEYCODE_DPAD_DOWN);
            assertNotNull("Down from strip reaches games", root(home).findFocus().findViewById(R.id.console_cover_frame));
        }
    }

    /** Feature 4: Game detail opens with full-viewport art, Play, one row of up to 5 short facts, chevron; About & Options one screen lower. */
    @GraphicsMode(GraphicsMode.Mode.NATIVE)
    @Test public void gameDetailOpensWithFactsRowAndSecondScreenOnlyInShowcase() throws Exception {
        ConsoleRig rig = new ConsoleRig(temporary.newFolder());
        try {
            long nowSec = System.currentTimeMillis() / 1000L;
            long threeDaysAgoSec = nowSec - 3L * 24L * 3600L;
            rig.transport.reply("tower", "library", NativeApiFixtures.ok(NativeApiFixtures.library("t1",
                    "{\"install_id\":\"t-portal\",\"app_id\":11,\"title\":\"Portal 2\",\"installed\":true,"
                            + "\"playtime_minutes\":210,\"last_played\":" + threeDaysAgoSec + ","
                            + "\"store\":{\"source\":\"steam\",\"id\":\"620\"}}")));
            rig.transport.reply("tower", "session", NativeApiFixtures.ok(NativeApiFixtures.IDLE));
            ComputerDetails pc = NativeApiFixtures.nativeHost("tower", "Tower", true);
            ConsoleSnapshot snap = rig.repository.refresh(Collections.singletonList(pc));
            GameDetailModel detailModel = GameDetailModel.of(snap, "tower", 11, "Portal 2", "Tower", true, true, true);

            // Showcase on tablet/phone: facts row + chevron on first screen, About & Options pushed one screen lower.
            for (String look : new String[] {"showcase", "panorama"}) {
                RuntimeEnvironment.setQualifiers("w832dp-h750dp-land-420dpi");
                PluginSession.choose(context, "use", look, "");
                Intent intent = new Intent(context, FactsDetail.class)
                        .putExtra(GameDetailActivity.EXTRA_HOST_UUID, "tower")
                        .putExtra(GameDetailActivity.EXTRA_APP_ID, 11)
                        .putExtra(GameDetailActivity.EXTRA_TITLE, "Portal 2")
                        .putExtra(GameDetailActivity.EXTRA_HOST_NAME, "Tower");
                try (ActivityController<FactsDetail> controller = Robolectric.buildActivity(FactsDetail.class, intent).setup().visible()) {
                    FactsDetail page = controller.get();
                    ReflectionHelpers.setField(page, "covers", new CoverLoaders(page, "test-device", 200));
                    page.render(detailModel, pc);
                    ShadowLooper.idleMainLooper(200, TimeUnit.MILLISECONDS);
                    lay(page);

                    View factsRow = page.findViewById(R.id.detail_front_facts);
                    View moreCue = page.findViewById(R.id.detail_front_more);
                    View about = page.findViewById(R.id.detail_about);
                    if ("showcase".equals(look)) {
                        assertNotNull("Showcase has front facts row", factsRow);
                        assertEquals("Showcase shows front facts row", View.VISIBLE, factsRow.getVisibility());
                        assertTrue("Showcase populates short facts", ((LinearLayout) factsRow).getChildCount() >= 3);
                        assertNotNull("Showcase has downward chevron", moreCue);
                        assertEquals(View.VISIBLE, moreCue.getVisibility());
                        // About sits at or below the first screen height.
                        int viewport = page.findViewById(R.id.detail_scroll).getHeight();
                        assertTrue("About sits one screen lower: top=" + about.getTop() + " viewport=" + viewport,
                                about.getTop() >= viewport - 2);
                    } else {
                        assertTrue("Panorama has no Showcase front facts row", factsRow == null || factsRow.getVisibility() != View.VISIBLE);
                    }
                }
            }
        } finally {
            PluginSession.choose(context, "own", "", "");
            rig.close();
        }
    }

    /** Feature 4 helper: playedDay uses Today / Yesterday / N days ago cleanly. */
    @Test public void showcasePlayedDayUsesShortLocalizedLabels() {
        long nowSec = System.currentTimeMillis() / 1000L;
        assertEquals(context.getString(R.string.console_day_today), ShowcaseGameFront.playedDay(context, nowSec - 60L, nowSec));
        assertEquals(context.getString(R.string.console_day_yesterday), ShowcaseGameFront.playedDay(context, nowSec - 25L * 3600L, nowSec));
        assertEquals(context.getResources().getQuantityString(R.plurals.console_day_days_ago, 4, 4),
                ShowcaseGameFront.playedDay(context, nowSec - 4L * 24L * 3600L, nowSec));
        assertNull(ShowcaseGameFront.playedDay(context, 0L, nowSec));
    }

    /** Feature 3: Showcase kept launch stage keeps artwork, name and round Play with turning ring, reduced-motion arc, amber waiting, and round Try again on failure. */
    @Test public void showcaseLaunchKeepsStageRingAndRoundRetry() {
        PluginSession.choose(context, "use", "showcase", "");
        ActivityController<StreamHost> controller = Robolectric.buildActivity(StreamHost.class).setup();
        StreamHost host = controller.get();
        int fallbackPlayPx = Math.round(80 * host.getResources().getDisplayMetrics().density);

        AtomicInteger cancelled = new AtomicInteger();
        ConnectingScreen screen = ConnectingScreen.show(host, "Portal 2", "Tower", "Starting", null, cancelled::incrementAndGet);
        assertNotNull(screen);
        ShadowLooper.idleMainLooper();
        android.app.Dialog dialog = screen.dialog();
        assertTrue(dialog.isShowing());
        ConnectingRing ring = dialog.findViewById(R.id.conn_ring);
        assertTrue("Showcase ring is turning", screen.isRingTurning());
        assertEquals("Ring outer size is Play + 2*(air+stroke)",
                ConnectingRing.showcaseOuterSize(host, fallbackPlayPx), ring.getLayoutParams().width);
        assertEquals("No step bars in Showcase launch", View.GONE, dialog.findViewById(R.id.conn_steps).getVisibility());

        // 1s OK grace prevents immediate cancel on Enter/DPAD_CENTER, while Back cancels right away.
        View cancel = dialog.findViewById(R.id.conn_cancel);
        assertFalse("Cancel is not focusable during 1s grace", cancel.isFocusable());
        ShadowLooper.idleMainLooper(800, TimeUnit.MILLISECONDS);
        assertFalse("Still inside 1s grace at 800ms", cancel.isFocusable());
        ShadowLooper.idleMainLooper(300, TimeUnit.MILLISECONDS);
        assertTrue("Cancel becomes focusable after 1s grace", cancel.isFocusable());

        // Launch curtain waiting switches ring to steady amber (not turning).
        screen.showCurtain("Waiting", "Sign in to Steam", null, () -> { });
        ShadowLooper.idleMainLooper();
        assertFalse("Waiting curtain stops turning ring for steady amber", ring.isTurning());

        dialog.onBackPressed();
        ShadowLooper.idleMainLooper();
        assertEquals("Back cancels launch", 1, cancelled.get());

        // Reduced motion: static progress arc instead of turning ring.
        PreferenceManager.getDefaultSharedPreferences(host).edit().putString(Motion.REDUCE_MOTION, Motion.REDUCE).commit();
        ConnectingScreen reduced = ConnectingScreen.show(host, "Portal 2", "Tower", "Starting", null, () -> { });
        ShadowLooper.idleMainLooper();
        assertFalse("Reduced motion stops ring rotation", reduced.isRingTurning());
        reduced.dismiss();

        // Failed start: round Try again in Play's place, clear of top-start Back.
        AtomicInteger retried = new AtomicInteger();
        ConnectingScreen failed = ConnectingScreen.failure(host, "Portal 2", "Tower", null,
                "Couldn't connect", "Host refused stream", new ConnectingScreen.Failure() {
                    @Override public void onTryAgain() { retried.incrementAndGet(); }
                    @Override public void onBack() { }
                    @Override public CharSequence testNetwork() { return "OK"; }
                });
        failed.showFailure();
        ShadowLooper.idleMainLooper();
        android.app.Dialog failDialog = failed.dialog();
        View retry = failDialog.findViewById(R.id.conn_retry);
        assertEquals("Round Try again keeps Play's square diameter", fallbackPlayPx, retry.getLayoutParams().width);
        assertEquals(fallbackPlayPx, retry.getLayoutParams().height);
        android.graphics.drawable.GradientDrawable retryShape = ReflectionHelpers.getField(retry, "shape");
        assertTrue("Try again uses circular corner radius", retryShape.getCornerRadius() >= fallbackPlayPx / 2f);
        retry.performClick();
        ShadowLooper.idleMainLooper();
        assertEquals("Try again triggers callback", 1, retried.get());
        controller.pause().stop().destroy();
    }

    /** Edge cases: Opened Fold (2184x1968 aspect) and large font keep Play on first screen with clean alignment. */
    @GraphicsMode(GraphicsMode.Mode.NATIVE)
    @Test public void showcaseFitsOpenedFoldAndLargeFont() throws Exception {
        for (float scale : new float[] {1f, 1.3f, 2f}) {
            RuntimeEnvironment.setFontScale(scale);
            for (String size : new String[] {"w750dp-h832dp-port", "w832dp-h750dp-land"}) {
                try (ActivityController<HomeShellTest.Home> controller = open("showcase", size)) {
                    HomeShellTest.Home home = controller.get();
                    Rect play = bounds(home, stage(home).findViewById(R.id.hero_play));
                    assertTrue(size + " font " + scale + " Play visible: " + play,
                            play.height() > 0 && play.bottom <= root(home).getHeight());
                    assertFalse(size + " has Your games covers",
                            shown(home, all(list(home), R.id.console_cover_frame)).isEmpty());
                }
            }
        }
    }

    /** Showcase Home stage has Star (left), Play (center), Options (right, tune icon), >=48dp touch targets, Star fill/toggle, and D-pad Left/Right across all forms; other looks untouched. */
    @GraphicsMode(GraphicsMode.Mode.NATIVE)
    @Test public void showcaseStageHasStarPlayOptionsAcrossForms() throws Exception {
        androidx.test.platform.app.InstrumentationRegistry.getInstrumentation().setInTouchMode(false);
        String[] sizes = {
                "w411dp-h960dp-port",
                "w852dp-h393dp-land",
                "w750dp-h832dp-port",
                "w832dp-h750dp-land",
                "w800dp-h1280dp-port",
                "w1280dp-h800dp-land",
                "w832dp-h468dp-land",
                "w960dp-h540dp-land-television",
        };
        for (String size : sizes) {
            try (ActivityController<HomeShellTest.Home> controller = open("showcase", size)) {
                HomeShellTest.Home home = controller.get();
                seedShowcaseWithYours(home);
                if (size.contains("television")) {
                    RecyclerView yours = list(home).findViewById(R.id.shelf_cards);
                    if (yours != null && yours.getChildCount() > 0) yours.getChildAt(0).requestFocus();
                    ShadowLooper.idleMainLooper(300, TimeUnit.MILLISECONDS);
                    lay(home);
                }
                View stage = home.findViewById(R.id.home_stage);
                assertNotNull(size + " has stage", stage);
                com.google.android.material.button.MaterialButton star = stage.findViewById(R.id.hero_favourite);
                View play = stage.findViewById(R.id.hero_play);
                com.google.android.material.button.MaterialButton options = stage.findViewById(R.id.hero_more);
                assertNotNull(size + " has Star button on Showcase stage", star);
                assertEquals(size + " Star visible", View.VISIBLE, star.getVisibility());
                assertEquals(size + " Options visible", View.VISIBLE, options.getVisibility());

                Rect starR = bounds(home, star), playR = bounds(home, play), optR = bounds(home, options);
                assertTrue(size + " Star left of Play: " + starR + " vs " + playR, starR.right < playR.left);
                assertTrue(size + " Play left of Options: " + playR + " vs " + optR, playR.right < optR.left);
                assertTrue(size + " Star smaller than Play", starR.width() < playR.width());
                assertEquals(size + " Star and Options same size", starR.width(), optR.width());

                int minTouchPx = Math.round(48f * home.getResources().getDisplayMetrics().density) - 1;
                assertTrue(size + " Star touch width >= 48dp: " + starR.width(), starR.width() >= minTouchPx);
                assertTrue(size + " Star touch height >= 48dp: " + starR.height(), starR.height() >= minTouchPx);
                assertTrue(size + " Options touch width >= 48dp: " + optR.width(), optR.width() >= minTouchPx);
                assertTrue(size + " Options touch height >= 48dp: " + optR.height(), optR.height() >= minTouchPx);

                // D-pad Left/Right moves Star <-> Play <-> Options cleanly.
                assertTrue(size + " focus Play", play.requestFocus());
                lay(home);
                press(home, KeyEvent.KEYCODE_DPAD_LEFT);
                assertEquals(size + " Left from Play goes to Star", star, root(home).findFocus());
                press(home, KeyEvent.KEYCODE_DPAD_RIGHT);
                assertEquals(size + " Right from Star goes to Play", play, root(home).findFocus());
                press(home, KeyEvent.KEYCODE_DPAD_RIGHT);
                assertEquals(size + " Right from Play goes to Options", options, root(home).findFocus());
                press(home, KeyEvent.KEYCODE_DPAD_LEFT);
                assertEquals(size + " Left from Options goes to Play", play, root(home).findFocus());

                // Star fills when toggled to favourite and reflects favourite state.
                boolean before = star.isSelected();
                star.performClick();
                lay(home);
                assertEquals(size + " Star toggles selected/filled state", !before, star.isSelected());
                assertEquals(size + " Star icon reflects filled state",
                        !before ? R.drawable.ic_star_filled : R.drawable.ic_star,
                        shadowOf(star.getIcon()).getCreatedFromResId());
                assertEquals(size + " Options icon matches game detail tune icon",
                        R.drawable.ic_tune, shadowOf(options.getIcon()).getCreatedFromResId());
            }
        }

        // Only Showcase gets the Star button on Home's stage; Panorama and Almanac stay untouched.
        for (String other : new String[] {"panorama", "almanac"}) {
            try (ActivityController<HomeShellTest.Home> controller = open(other, "w411dp-h960dp-port")) {
                assertNull(other + " must not have hero_favourite",
                        controller.get().findViewById(R.id.home_stage).findViewById(R.id.hero_favourite));
            }
        }
    }

    /** Retroid (1920x1080 landscape), phone (upright & sideways), and TV: moving D-pad down onto the first row or heading never slides stage status or title under the top bar. */
    @GraphicsMode(GraphicsMode.Mode.NATIVE)
    @Test public void stageTitleAndStatusStayBelowTopBarWhenFocusingFirstRow() throws Exception {
        androidx.test.platform.app.InstrumentationRegistry.getInstrumentation().setInTouchMode(false);
        com.limelight.ui.InputSource.remember(com.limelight.ui.InputSource.PAD);
        try {
            // 1. Retroid sideways (832x468dp), sideways phone (852x393dp), upright phone (411x960dp), TV (960x540dp) in default Showcase grid.
            String[] sizes = {"w832dp-h468dp-land", "w852dp-h393dp-land", "w411dp-h960dp-port", "w960dp-h540dp-land-television"};
            for (String size : sizes) {
                // With "Your games": Down from Play lands on a card in Your games; stage status & title must stay completely below the top bar.
                try (ActivityController<HomeShellTest.Home> controller = open("showcase", size)) {
                    HomeShellTest.Home home = controller.get();
                    seedShowcaseWithYours(home);
                    if (size.contains("television")) {
                        RecyclerView yours = list(home).findViewById(R.id.shelf_cards);
                        if (yours != null && yours.getChildCount() > 0) yours.getChildAt(0).requestFocus();
                        ShadowLooper.idleMainLooper(300, TimeUnit.MILLISECONDS);
                        lay(home);
                    }
                    View stage = home.findViewById(R.id.home_stage);
                    assertNotNull(size, stage);
                    assertTrue(size + " focus Play", stage.findViewById(R.id.hero_play).requestFocus());
                    lay(home);
                    press(home, KeyEvent.KEYCODE_DPAD_DOWN);
                    ShadowLooper.idleMainLooper(400, TimeUnit.MILLISECONDS);
                    lay(home);
                    assertStageBelowTopBar(home, size + " grid yours=true");
                }
                // Without "Your games": focusing the "All games" heading directly under the stage keeps stage status & title completely below the top bar.
                try (ActivityController<HomeShellTest.Home> controller = open("showcase", size)) {
                    HomeShellTest.Home home = controller.get();
                    if (size.contains("television")) {
                        View firstCover = list(home).findViewById(R.id.console_cover_frame);
                        if (firstCover != null) {
                            View card = (View) firstCover.getParent();
                            while (!card.isFocusable()) card = (View) card.getParent();
                            card.requestFocus();
                        }
                        ShadowLooper.idleMainLooper(300, TimeUnit.MILLISECONDS);
                        lay(home);
                    }
                    View stage = home.findViewById(R.id.home_stage);
                    assertNotNull(size, stage);
                    assertTrue(size + " focus Play", stage.findViewById(R.id.hero_play).requestFocus());
                    lay(home);
                    View sectionTitle = list(home).findViewById(R.id.section_title);
                    if (sectionTitle != null && sectionTitle.getParent() instanceof View && ((View) sectionTitle.getParent()).isFocusable()) {
                        assertTrue(((View) sectionTitle.getParent()).requestFocus());
                        ShadowLooper.idleMainLooper(400, TimeUnit.MILLISECONDS);
                        lay(home);
                        assertStageBelowTopBar(home, size + " grid all-games header");
                    }
                }
            }

            // 2. Retroid sideways in user-chosen Rows layout (reproducing beta 3's Library 9 > heading focus).
            android.content.SharedPreferences showcasePrefs = context.getSharedPreferences(
                    com.limelight.ui.PluginStore.VIEW_PREFIX + "showcase", android.content.Context.MODE_PRIVATE);
            showcasePrefs.edit().putString(HomeView.KEY_LAYOUT, "rows").commit();
            try (ActivityController<HomeShellTest.Home> controller = open("showcase", "w832dp-h468dp-land")) {
                HomeShellTest.Home home = controller.get();
                View stage = home.findViewById(R.id.home_stage);
                assertTrue(stage.findViewById(R.id.hero_play).requestFocus());
                lay(home);
                // Move down onto the first shelf (heading or card).
                press(home, KeyEvent.KEYCODE_DPAD_DOWN);
                ShadowLooper.idleMainLooper(400, TimeUnit.MILLISECONDS);
                lay(home);
                assertStageBelowTopBar(home, "retroid rows first press");
                // Also focus the shelf heading directly ("Library N >") as on Retroid beta 3.
                View head = list(home).findViewById(R.id.shelf_head);
                if (head != null && head.isFocusable()) {
                    assertTrue(head.requestFocus());
                    ShadowLooper.idleMainLooper(400, TimeUnit.MILLISECONDS);
                    lay(home);
                    assertStageBelowTopBar(home, "retroid rows heading focus");
                }
            } finally {
                showcasePrefs.edit().clear().commit();
            }
        } finally {
            com.limelight.ui.InputSource.remember(com.limelight.ui.InputSource.NONE);
        }
    }

    private static void assertStageBelowTopBar(HomeShellTest.Home home, String label) {
        View stage = home.findViewById(R.id.home_stage);
        View bar = home.findViewById(R.id.shell_top);
        int barBottom = bar != null && bar.isShown() && bar.getHeight() > 0 ? bounds(home, bar).bottom : 0;
        View status = stage.findViewById(R.id.stage_status);
        View title = stage.findViewById(R.id.hero_title);
        if (status != null && status.isShown() && status.getHeight() > 0) {
            assertTrue(label + ": stage status top " + bounds(home, status).top + " slid under top bar bottom " + barBottom,
                    bounds(home, status).top >= barBottom);
        }
        assertTrue(label + ": stage title top " + bounds(home, title).top + " slid under top bar bottom " + barBottom,
                bounds(home, title).top >= barBottom);
    }

    /** Idle CPU guard: once settled, Showcase Home and Game Detail request no further layout passes at rest. */
    @GraphicsMode(GraphicsMode.Mode.NATIVE)
    @Test public void settledShowcaseRequestsNoIdleLayoutWork() throws Exception {
        for (String size : new String[] {"w411dp-h960dp-port", "w960dp-h540dp-land-television"}) {
            try (ActivityController<HomeShellTest.Home> controller = open("showcase", size)) {
                HomeShellTest.Home home = controller.get();
                seedShowcaseWithYours(home);
                if (size.contains("television")) {
                    RecyclerView yours = list(home).findViewById(R.id.shelf_cards);
                    if (yours != null && yours.getChildCount() > 0) yours.getChildAt(0).requestFocus();
                }
                ShadowLooper.idleMainLooper(500, TimeUnit.MILLISECONDS);
                lay(home);
                View homeStage = home.findViewById(R.id.home_stage);
                assertNotNull(size + " has home stage", homeStage);
                assertFalse(size + " settled Showcase stage is not requesting layout", homeStage.isLayoutRequested());
                assertFalse(size + " settled Showcase list is not requesting layout", list(home).isLayoutRequested());
                // Another measure/layout pass at rest leaves no dirty layout flag.
                lay(home);
                assertFalse(size + " repeated measure at rest keeps stage clean", homeStage.isLayoutRequested());
            }
        }

        ConsoleRig rig = new ConsoleRig(temporary.newFolder());
        try {
            long nowSec = System.currentTimeMillis() / 1000L;
            rig.transport.reply("tower", "library", NativeApiFixtures.ok(NativeApiFixtures.library("t1",
                    "{\"install_id\":\"t-portal\",\"app_id\":11,\"title\":\"Portal 2\",\"installed\":true,"
                            + "\"playtime_minutes\":210,\"last_played\":" + (nowSec - 86400L) + ","
                            + "\"store\":{\"source\":\"steam\",\"id\":\"620\"}}")));
            rig.transport.reply("tower", "session", NativeApiFixtures.ok(NativeApiFixtures.IDLE));
            ComputerDetails pc = NativeApiFixtures.nativeHost("tower", "Tower", true);
            ConsoleSnapshot snap = rig.repository.refresh(Collections.singletonList(pc));
            GameDetailModel detailModel = GameDetailModel.of(snap, "tower", 11, "Portal 2", "Tower", true, true, true);
            RuntimeEnvironment.setQualifiers("w832dp-h750dp-land-420dpi");
            PluginSession.choose(context, "use", "showcase", "");
            Intent intent = new Intent(context, FactsDetail.class)
                    .putExtra(GameDetailActivity.EXTRA_HOST_UUID, "tower")
                    .putExtra(GameDetailActivity.EXTRA_APP_ID, 11)
                    .putExtra(GameDetailActivity.EXTRA_TITLE, "Portal 2")
                    .putExtra(GameDetailActivity.EXTRA_HOST_NAME, "Tower");
            try (ActivityController<FactsDetail> controller = Robolectric.buildActivity(FactsDetail.class, intent).setup().visible()) {
                FactsDetail page = controller.get();
                ReflectionHelpers.setField(page, "covers", new CoverLoaders(page, "test-device", 200));
                page.render(detailModel, pc);
                ShadowLooper.idleMainLooper(500, TimeUnit.MILLISECONDS);
                lay(page);
                View detailStage = page.findViewById(R.id.detail_stage);
                LinearLayout factsRow = page.findViewById(R.id.detail_front_facts);
                View firstFactBefore = factsRow.getChildAt(0);
                assertNotNull(firstFactBefore);
                assertFalse("settled Showcase Game Detail stage is not requesting layout", detailStage.isLayoutRequested());
                // Re-measuring with identical facts & width must NOT rebuild fact children or re-dirty layout!
                lay(page);
                assertEquals("facts row keeps existing children at rest without rebuilding", firstFactBefore, factsRow.getChildAt(0));
                assertFalse("repeated measure on Game Detail leaves stage clean", detailStage.isLayoutRequested());
            }
        } finally {
            PluginSession.choose(context, "own", "", "");
            rig.close();
        }
    }
}
