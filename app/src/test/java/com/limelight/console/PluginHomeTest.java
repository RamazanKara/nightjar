/** What client/plugins/README.md promises of every look: one page edge, one grid, nothing on the fold and the same place after it. */
package com.limelight.console;

import static org.junit.Assert.assertEquals;
import static org.junit.Assert.assertFalse;
import static org.junit.Assert.assertNotNull;
import static org.junit.Assert.assertNull;
import static org.junit.Assert.assertTrue;
import static org.robolectric.Shadows.shadowOf;

import android.app.Application;
import android.graphics.Rect;
import android.os.Looper;
import android.view.View;
import android.view.ViewGroup;
import android.widget.TextView;

import androidx.recyclerview.widget.RecyclerView;

import com.limelight.PcViewLifecycleTest;
import com.limelight.R;
import com.limelight.nativeapi.NativeApiFixtures;
import com.limelight.preferences.HostStreamProfile;
import com.limelight.preferences.StreamProfiles;
import com.limelight.ui.PluginSession;

import org.junit.Test;
import org.junit.runner.RunWith;
import org.robolectric.RobolectricTestRunner;
import org.robolectric.RuntimeEnvironment;
import org.robolectric.android.controller.ActivityController;
import org.robolectric.annotation.Config;
import org.robolectric.util.ReflectionHelpers;

import java.util.ArrayList;
import java.util.List;

@RunWith(RobolectricTestRunner.class)
@Config(sdk = 33, application = Application.class,
        shadows = {PcViewLifecycleTest.NoNativeMoonBridge.class, PluginHomeCase.NoTable.class},
        instrumentedPackages = {"com.limelight.nvstream.jni", "com.limelight.ui.PluginContext$Loader"})
public class PluginHomeTest extends PluginHomeCase {
    /** A cover screen, a foldable opened upright and sideways, a flip's small screen, two halves of a split and a tablet. */
    private static final String[] FLAT = {"w411dp-h960dp-port", "w750dp-h832dp-port", "w832dp-h750dp-land", "w379dp-h419dp-port",
            "w375dp-h832dp-port", "w750dp-h416dp-land", "w1280dp-h800dp-land"};

    @Test public void everyLookKeepsOnePageEdgeAndOneGridAtEverySize() throws Exception {
        for (String size : FLAT) for (String look : LOOKS) {
            try (ActivityController<HomeShellTest.Home> controller = open(look, size)) {
                HomeShellTest.Home home = controller.get();
                String at = look + " " + size;
                int width = root(home).getWidth();
                int margin = com.limelight.ui.PageMetrics.of(home).marginPx();
                RecyclerView list = list(home);
                List<Rect> edges = new ArrayList<>();
                for (View heading : shown(home, all(list, R.id.section_title))) edges.add(bounds(home, heading));
                for (View cover : shown(home, all(list, R.id.console_cover_frame))) edges.add(bounds(home, cover));
                assertTrue(at + " shows games", edges.size() > 1);
                int left = Integer.MAX_VALUE;
                for (Rect edge : edges) left = Math.min(left, edge.left);
                assertEquals(at + " starts at the margin", margin, left, 1);
                Rect play = bounds(home, stage(home).findViewById(R.id.hero_play));
                assertTrue(at + " Play on the first screen " + play, play.bottom <= bounds(home, home.findViewById(R.id.glass_host)).bottom);
                assertTrue(at + " Play inside the margins", play.left >= margin - 1 && play.right <= width - margin + 1);
                // Wide pages have whole columns, a list has its times there: something ends at the other margin.
                boolean ends = false;
                for (Rect edge : edges) ends |= Math.abs(edge.right - (width - margin)) <= 2;
                assertTrue(at + " a column ends at the margin " + (width - margin) + " " + edges, ends || "ledger".equals(look) || home.getResources().getConfiguration().screenWidthDp < 700);
            }
        }
    }

    @Test public void theButtonAtAHeadingsEndEndsWhereTheCoversDo() throws Exception {
        for (String size : new String[] {"w411dp-h960dp-port", "w832dp-h750dp-land", "w960dp-h540dp-land-television"}) for (String look : LOOKS) {
            try (ActivityController<HomeShellTest.Home> controller = open(look, size)) {
                HomeShellTest.Home home = controller.get();
                View button = home.findViewById(R.id.console_view);
                if ("showcase".equals(look) && size.contains("television") && (button == null || !button.isShown())) {
                    // On TV, Showcase's "Your games" heading is plain text and View sits beside "All games" below the fold.
                    list(home).scrollBy(0, root(home).getHeight() / 2);
                    lay(home);
                    button = home.findViewById(R.id.console_view);
                }
                assertNotNull(look + " " + size, button);
                assertTrue(look + " " + size, button.isShown());
                int margin = com.limelight.ui.PageMetrics.of(home).marginPx();
                Rect target = bounds(home, button);
                // A bare slider ends at its ink. The other looks have a visible field.
                int end = button.getParent() instanceof HomeStrip
                        ? target.centerX() + com.limelight.ui.PageMetrics.of(home).px(8)
                        : target.right - button.getPaddingEnd();
                assertEquals(look + " " + size, root(home).getWidth() - margin, end, 1);
            }
        }
    }

    @Test public void aBookHasTheStageOnOnePageAndTheGamesOnTheOther() throws Exception {
        for (String look : LOOKS) {
            try (ActivityController<HomeShellTest.Home> controller = open(look, "w750dp-h832dp-port")) {
                HomeShellTest.Home home = controller.get();
                int width = root(home).getWidth(), height = root(home).getHeight();
                fold(home, new Rect(width / 2 - 10, 0, width / 2 + 10, height), true);
                Rect stage = bounds(home, stage(home).findViewById(R.id.stage_words)), play = bounds(home, stage(home).findViewById(R.id.hero_play));
                assertTrue(look + " words on the left page " + stage, stage.right <= width / 2 - 10);
                assertTrue(look + " Play on the left page " + play, play.right <= width / 2 - 10 && play.width() > 0);
                List<View> covers = shown(home, all(list(home), R.id.console_cover_frame));
                assertTrue(look + " games on the right page", !covers.isEmpty());
                assertTrue(look + " the stage ends over the bar at the foot", bounds(home, stage(home)).bottom <= bounds(home, home.findViewById(R.id.shell_bottom)).top);
                for (View cover : covers) assertTrue(look + " a cover on the fold " + bounds(home, cover), bounds(home, cover).left >= width / 2 + 10);
                // Flat again, the stage stands over the games.
                fold(home, null, true);
                assertTrue(look + " flat", bounds(home, stage(home)).right > width / 2 + 10);
            }
        }
    }

    /** The largest letters may need more than the upper half: the games then begin under the stage, not on its buttons. */
    @org.robolectric.annotation.GraphicsMode(org.robolectric.annotation.GraphicsMode.Mode.NATIVE)
    @Test public void onATableTheGamesBeginUnderAStageOfTheLargestLetters() throws Exception {
        for (String size : new String[] {"w832dp-h750dp-land", "w360dp-h780dp-port"}) for (String look : LOOKS) for (float letters : new float[] {1, 2}) {
            RuntimeEnvironment.setFontScale(letters);
            try (ActivityController<HomeShellTest.Home> controller = open(look, size)) {
                HomeShellTest.Home home = controller.get();
                int width = root(home).getWidth(), height = root(home).getHeight();
                fold(home, new Rect(0, height / 2 - 10, width, height / 2 + 10), false);
                Rect stage = bounds(home, stage(home)), play = bounds(home, stage(home).findViewById(R.id.hero_play)), games = bounds(home, list(home));
                String at = size + " " + look + " " + letters + ": stage " + stage + ", Play " + play + ", games " + games;
                assertTrue(at, play.height() > 0 && play.bottom <= stage.bottom);
                assertTrue(at, games.top >= stage.bottom);
                assertTrue(at, games.top >= height / 2 + 10);
                assertTrue("a row of games still fits, " + at, height - games.top >= height / 5);
            } finally {
                RuntimeEnvironment.setFontScale(1);
            }
        }
    }

    @Test public void theBarOfATrialStandsWholeOnTheGamesPageOfABook() throws Exception {
        for (String look : LOOKS) {
            RuntimeEnvironment.setQualifiers("w750dp-h832dp-port-420dpi");
            PluginSession.choose(context, "try", look, "");
            assertTrue(look, PluginSession.trial());
            try (ActivityController<HomeShellTest.Home> controller = org.robolectric.Robolectric.buildActivity(HomeShellTest.Home.class).setup().visible()) {
                HomeShellTest.Home home = controller.get();
                showHosts(home, 14, NativeApiFixtures.nativeHost("tower", "Tower", true));
                lay(home);
                int width = root(home).getWidth(), height = root(home).getHeight(), margin = com.limelight.ui.PageMetrics.of(home).marginPx();
                View bar = ReflectionHelpers.getField(ReflectionHelpers.getField(home, "trial"), "bar");
                assertEquals("flat, from margin to margin", new Rect(margin, 0, width - margin, 1), across(bounds(home, bar)));
                fold(home, new Rect(width / 2 - 10, 0, width / 2 + 10, height), true);
                assertEquals(look + " half open, on the games' page alone", new Rect(width / 2 + 10 + margin, 0, width - margin, 1), across(bounds(home, bar)));
            } finally {
                PluginSession.choose(context, "own", "", "");
            }
        }
    }

    /** With keys or a controller, as in Nightjar's own look: up from any game to Play and on to the bar, and down again to that game. */
    @Test public void everyGameLeadsUpToPlayAndTheBarAndBack() throws Exception {
        for (String size : new String[] {"w832dp-h750dp-land", "w1280dp-h800dp-land", "w750dp-h832dp-port", "w411dp-h960dp-port"}) for (String look : new String[] {"own", "almanac", "high-score", "ledger", "panorama", "showcase"}) {
            // Ledger's line stands at the foot of a phone, under the games.
            if ("ledger".equals(look) && size.endsWith("port")) continue;
            for (int n = 0; n < 4; n++) {
                try (ActivityController<HomeShellTest.Home> controller = open(look, size)) {
                    HomeShellTest.Home home = controller.get();
                    View stage = stage(home), play = stage.findViewById(R.id.hero_play);
                    List<View> row = new ArrayList<>();
                    for (View cover : shown(home, all(list(home), R.id.console_cover_frame))) {
                        if (!isIn(stage, cover) && (row.isEmpty() || Math.abs(bounds(home, cover).top - bounds(home, row.get(0)).top) < 4)) row.add(cover);
                    }
                    if (n >= row.size()) continue;
                    View game = row.get(n);
                    while (!game.isFocusable()) game = (View) game.getParent();
                    assertTrue(game.requestFocus());
                    lay(home);
                    String at = look + " " + size + " game " + n;
                    CharSequence name = root(home).findFocus().getContentDescription();
                    walk(home, android.view.KeyEvent.KEYCODE_DPAD_UP, 3, at, () -> root(home).findFocus() == play, play, stage);
                    walk(home, android.view.KeyEvent.KEYCODE_DPAD_UP, 2, at, () -> !isIn(list(home), root(home).findFocus()), null, stage);
                    walk(home, android.view.KeyEvent.KEYCODE_DPAD_DOWN, 2, at, () -> root(home).findFocus() == play, play, stage);
                    walk(home, android.view.KeyEvent.KEYCODE_DPAD_DOWN, 2, at,
                            () -> root(home).findFocus() != play && !(root(home).findFocus().getParent() instanceof HomeStrip), null, stage);
                    assertEquals(at, name, root(home).findFocus().getContentDescription());
                }
            }
        }
    }

    /**
     * A look whose artwork is the ground of the whole page shows the game the player rests at. The games under it keep their place,
     * whatever its name needs. Every other look keeps the game to continue.
     */
    @org.robolectric.annotation.GraphicsMode(org.robolectric.annotation.GraphicsMode.Mode.NATIVE)
    @Test public void showcaseTurnsToTheGameThePlayerRestsAt() throws Exception {
        for (String look : new String[] {"showcase", "panorama", "almanac"}) for (String size : new String[] {"w411dp-h960dp-port", "w360dp-h780dp-port", "w750dp-h832dp-port", "w832dp-h750dp-land", "w1280dp-h800dp-land", "w379dp-h419dp-port", "w852dp-h393dp-land"}) for (boolean half : new boolean[] {false, true}) {
            if (half && !size.startsWith("w750")) continue;
            androidx.test.platform.app.InstrumentationRegistry.getInstrumentation().setInTouchMode(false);
            try (ActivityController<HomeShellTest.Home> controller = open(look, size)) {
                HomeShellTest.Home home = controller.get();
                if ("showcase".equals(look)) seedShowcaseYours(home);
                int width = root(home).getWidth(), height = root(home).getHeight();
                if (half) fold(home, new Rect(0, height / 2 - 10, width, height / 2 + 10), false);
                String at = look + " " + size + (half ? " half open" : "");
                boolean turns = "showcase".equals(look) || "panorama".equals(look);
                String first = title(home);
                int high = stage(home).getHeight();
                java.util.Set<String> names = new java.util.HashSet<>();
                String before = title(home);
                long moved = android.os.SystemClock.uptimeMillis();
                assertTrue(at, firstCard(home).requestFocus());
                for (int n = 0; n < 5; n++) {
                    String name = named(root(home).findFocus());
                    shadowOf(Looper.getMainLooper()).idleFor(java.time.Duration.ofMillis(60));
                    // A picture that arrives fades in, and its frames move this clock on: the rest may be over already, but never sooner.
                    if (!before.equals(title(home)))
                        assertTrue(at + " not at once", android.os.SystemClock.uptimeMillis() - moved >= HomeAmbience.REST_MS);
                    shadowOf(Looper.getMainLooper()).idleFor(java.time.Duration.ofMillis(200));
                    lay(home);
                    assertEquals(at + " game " + n, turns ? name : first, title(home));
                    assertEquals(at + " as high with " + name, high, stage(home).getHeight());
                    names.add(name);
                    before = title(home);
                    moved = android.os.SystemClock.uptimeMillis();
                    press(home, android.view.KeyEvent.KEYCODE_DPAD_RIGHT);
                }
                assertTrue(at + " " + names, names.size() >= 4);
                // The last press still has its rest ahead: without it the next lines would see the game change.
                shadowOf(Looper.getMainLooper()).idleFor(java.time.Duration.ofMillis(2 * HomeAmbience.REST_MS));
                // A new read of the PCs, or the page after a turn of the screen, keeps the game.
                String now = title(home);
                if ("showcase".equals(look)) seedShowcaseYours(home);
                else showHosts(home, 14, NativeApiFixtures.nativeHost("tower", "Tower", true));
                lay(home);
                assertEquals(at + " after a new read", now, title(home));
            }
        }
    }

    private void seedShowcaseYours(HomeShellTest.Home home) throws Exception {
        ConsoleRig rig = new ConsoleRig(temporary.newFolder());
        try {
            com.limelight.nvstream.http.ComputerDetails pc = NativeApiFixtures.nativeHost("tower", "Tower", true);
            long now = System.currentTimeMillis() / 1000L;
            String[] games = new String[14];
            for (int i = 0; i < games.length; i++) {
                String title = i == 0 ? "Portal" : "Game " + i;
                // Keep Game 1 as the newest played so heroLead stays consistent with showHosts()'s alphabetical lead.
                long played = i == 1 ? now : now - (i + 2) * 3600L;
                games[i] = "{\"install_id\":\"tower-g" + i + "\",\"app_id\":" + (i + 1)
                        + ",\"title\":\"" + title + "\",\"installed\":true"
                        + (i < 6 ? ",\"last_played\":" + played : "") + "}";
            }
            rig.transport.reply("tower", "library", NativeApiFixtures.ok(NativeApiFixtures.library("r1", games)));
            rig.transport.reply("tower", "session", NativeApiFixtures.ok(NativeApiFixtures.IDLE));
            HomeModel next = HomeModel.of(rig.repository.refresh(java.util.Collections.singletonList(pc)),
                    java.util.Collections.singleton("tower"));
            ReflectionHelpers.<HomeFocusManager>getField(home, "focus").submitKeepingFocus(next);
            ReflectionHelpers.<HomeChrome>getField(home, "chrome").onContent();
            lay(home);
        } finally {
            rig.close();
        }
    }

    /** A finger moves a shelf and no focus: Panorama turns to the first whole game; Showcase keeps its stage until tapped. */
    @Test public void showcaseTurnsToTheShelfAFingerMoved() throws Exception {
        for (String look : new String[] {"showcase", "panorama"}) {
            try (ActivityController<HomeShellTest.Home> controller = open(look, "w411dp-h960dp-port")) {
                HomeShellTest.Home home = controller.get();
                if ("showcase".equals(look)) seedShowcaseYours(home);
                RecyclerView shelf = null;
                for (View row : shown(home, all(list(home), R.id.shelf_cards))) if (shelf == null) shelf = (RecyclerView) row;
                assertNotNull(look, shelf);
                String first = title(home);
                float y = shelf.getHeight() / 2f;
                long down = android.os.SystemClock.uptimeMillis();
                for (int i = 0; i <= 10; i++) {
                    int action = i == 0 ? android.view.MotionEvent.ACTION_DOWN : i == 10 ? android.view.MotionEvent.ACTION_UP : android.view.MotionEvent.ACTION_MOVE;
                    android.view.MotionEvent event = android.view.MotionEvent.obtain(down, down + i * 40L, action, 900 - Math.min(i, 9) * 70, y, 0);
                    shelf.dispatchTouchEvent(event);
                    event.recycle();
                }
                for (int i = 0; i < 40; i++) shadowOf(Looper.getMainLooper()).idleFor(java.time.Duration.ofMillis(16));
                lay(home);
                if ("showcase".equals(look)) {
                    assertEquals("Showcase keeps the stage game on touch swipe", first, title(home));
                    continue;
                }
                View whole = null, nearest = null;
                for (int i = 0; i < shelf.getChildCount(); i++) {
                    View card = shelf.getChildAt(i);
                    if (nearest == null || Math.abs(card.getLeft() - shelf.getPaddingLeft()) < Math.abs(nearest.getLeft() - shelf.getPaddingLeft())) {
                        nearest = card;
                    }
                    if (card.getLeft() < shelf.getPaddingLeft() || card.getRight() > shelf.getWidth() - shelf.getPaddingRight()) continue;
                    if (whole == null || card.getLeft() < whole.getLeft()) whole = card;
                }
                View chosen = whole != null ? whole : nearest;
                assertNotNull(look, chosen);
                assertEquals(look, named(chosen), title(home));
                assertFalse(look, first.equals(title(home)));
            }
        }
    }

    private static String title(HomeShellTest.Home home) {
        return ((TextView) stage(home).findViewById(R.id.hero_title)).getText().toString();
    }

    /** The name a card says first. */
    private static String named(View card) {
        return card.getContentDescription().toString().split(", ")[0];
    }

    private static View firstCard(HomeShellTest.Home home) {
        for (View cover : shown(home, all(list(home), R.id.console_cover_frame))) {
            if (isIn(stage(home), cover)) continue;
            View card = cover;
            while (!card.isFocusable()) card = (View) card.getParent();
            return card;
        }
        throw new AssertionError("no game");
    }

    /** Presses {@code key} until it is {@code there}. On the way nothing on the stage but {@code play} has the focus. */
    private static void walk(HomeShellTest.Home home, int key, int most, String at, java.util.function.BooleanSupplier there, View play, View stage) {
        for (int i = 0; i < most && !there.getAsBoolean(); i++) {
            press(home, key);
            View now = root(home).findFocus();
            assertNotNull(at, now);
            assertTrue(at + " passes " + now, play == null || now == play || !isIn(stage, now));
        }
        assertTrue(at + " ends on " + root(home).findFocus(), there.getAsBoolean());
    }

    private static Rect across(Rect bounds) {
        return new Rect(bounds.left, 0, bounds.right, 1);
    }

    /** The keyboard of the search takes room below: the stage is measured again at the width it had. */
    @Test public void playKeepsItsWidthWhenTheStageGetsLessRoom() throws Exception {
        for (String look : LOOKS) {
            try (ActivityController<HomeShellTest.Home> controller = open(look, "w750dp-h832dp-port")) {
                HomeShellTest.Home home = controller.get();
                int width = root(home).getWidth(), height = root(home).getHeight();
                fold(home, new Rect(width / 2 - 10, 0, width / 2 + 10, height), true);
                View play = stage(home).findViewById(R.id.hero_play);
                Rect before = bounds(home, play);
                ReflectionHelpers.callInstanceMethod(home.findViewById(R.id.glass_host), "setSafeArea", ReflectionHelpers.ClassParameter.from(int.class, 0),
                        ReflectionHelpers.ClassParameter.from(int.class, 0), ReflectionHelpers.ClassParameter.from(int.class, 0),
                        ReflectionHelpers.ClassParameter.from(int.class, height / 4));
                lay(home);
                Rect after = bounds(home, play);
                assertEquals(look + " as wide as before", before.width(), after.width());
                assertEquals(look, before.left, after.left);
            }
        }
    }

    @Test public void onATableTheStageStandsOverTheFoldAndTheGamesUnderIt() throws Exception {
        for (String look : LOOKS) {
            try (ActivityController<HomeShellTest.Home> controller = open(look, "w832dp-h750dp-land")) {
                HomeShellTest.Home home = controller.get();
                int width = root(home).getWidth(), height = root(home).getHeight();
                fold(home, new Rect(0, height / 2 - 10, width, height / 2 + 10), false);
                Rect play = bounds(home, stage(home).findViewById(R.id.hero_play));
                assertTrue(look + " Play in the upper half " + play, play.bottom <= height / 2 - 10 && play.height() > 0);
                List<View> covers = shown(home, all(list(home), R.id.console_cover_frame));
                assertTrue(look + " games in the lower half", !covers.isEmpty());
                for (View cover : covers) assertTrue(look + " a cover on the fold " + bounds(home, cover), bounds(home, cover).top >= height / 2 + 10);
            }
        }
    }

    @org.robolectric.annotation.GraphicsMode(org.robolectric.annotation.GraphicsMode.Mode.NATIVE)
    @Test public void everyTabsIconStandsInTheMiddleOfItsMarker() throws Exception {
        for (float text : new float[] {1, 1.3f, 2}) {
            RuntimeEnvironment.setFontScale(text);
            try (ActivityController<HomeShellTest.Home> controller = open("almanac", "w411dp-h960dp-port")) {
                HomeShellTest.Home home = controller.get();
                float marker = 0;
                List<Float> middles = new ArrayList<>();
                for (com.limelight.ui.ShellBar.Destination tab : com.limelight.ui.ShellBar.Destination.values()) {
                    com.google.android.material.button.MaterialButton item = home.findViewById(tab.buttonId);
                    if (item == null || !item.isShown()) continue;
                    middles.add(item.getTop() + item.getPaddingTop() + item.getIcon().getBounds().exactCenterY());
                    marker = item.getTop() + ReflectionHelpers.<Float>callInstanceMethod(item, "iconMiddle");
                }
                assertTrue(middles.size() >= 3);
                for (float middle : middles) assertEquals(text + " " + middles + " " + marker, marker, middle, 1);
                for (float middle : middles) assertEquals(text + " in one line", middles.get(0), middle, 0.1f);
            } finally {
                RuntimeEnvironment.setFontScale(1);
            }
        }
    }

    @Test public void ledgersLineStandsUnderTheGamesNearTheThumbs() throws Exception {
        for (String size : new String[] {"w411dp-h960dp-port", "w750dp-h832dp-port"}) {
            try (ActivityController<HomeShellTest.Home> controller = open("ledger", size)) {
                HomeShellTest.Home home = controller.get();
                Rect play = bounds(home, stage(home).findViewById(R.id.hero_play)), tabs = bounds(home, home.findViewById(R.id.shell_bottom));
                assertTrue(size + " right over the destinations " + play + " " + tabs, play.bottom <= tabs.top && tabs.top - play.bottom < root(home).getHeight() / 8);
                Rect games = bounds(home, list(home));
                assertTrue(size + " the games end over it " + games, games.bottom <= bounds(home, stage(home)).top + 1);
            }
        }
        // Without destinations at the foot, and where the page is low, the line leads the page.
        for (String size : new String[] {"w1280dp-h800dp-land", "w379dp-h419dp-port"}) {
            try (ActivityController<HomeShellTest.Home> controller = open("ledger", size)) {
                HomeShellTest.Home home = controller.get();
                Rect play = bounds(home, stage(home).findViewById(R.id.hero_play));
                List<View> headings = shown(home, all(list(home), R.id.section_title));
                assertTrue(size, !headings.isEmpty());
                for (View heading : headings) assertTrue(size + " " + play, bounds(home, heading).top >= play.bottom);
            }
        }
    }

    @Test public void downFromTheStageGoesToAGameAndSidewaysNeverToTheDestinations() throws Exception {
        for (String look : LOOKS) for (boolean half : new boolean[] {false, true}) {
            try (ActivityController<HomeShellTest.Home> controller = open(look, "w832dp-h750dp-land")) {
                HomeShellTest.Home home = controller.get();
                int width = root(home).getWidth(), height = root(home).getHeight();
                if (half) fold(home, new Rect(0, height / 2 - 10, width, height / 2 + 10), false);
                String at = look + " half open " + half;
                View from = stage(home).findViewById(R.id.hero_play);
                assertTrue(at, from.requestFocus());
                for (int i = 0; i < 2 && (isIn(stage(home), root(home).findFocus()) || root(home).findFocus().getParent() instanceof HomeStrip); i++) press(home, android.view.KeyEvent.KEYCODE_DPAD_DOWN);
                View now = root(home).findFocus();
                assertNotNull(at + " on a game, not on " + home.getResources().getResourceName(now.getId() == View.NO_ID ? android.R.id.content : now.getId()),
                        now.findViewById(R.id.console_cover_frame));
            }
        }
        try (ActivityController<HomeShellTest.Home> controller = open("ledger", "w411dp-h960dp-port")) {
            HomeShellTest.Home home = controller.get();
            View row = shown(home, all(list(home), R.id.console_cover_frame)).get(1);
            while (!row.isFocusable()) row = (View) row.getParent();
            assertTrue(row.requestFocus());
            press(home, android.view.KeyEvent.KEYCODE_DPAD_LEFT);
            assertEquals("left stays in the list", row, root(home).findFocus());
            press(home, android.view.KeyEvent.KEYCODE_DPAD_RIGHT);
            assertEquals("right goes to Play", stage(home).findViewById(R.id.hero_play), root(home).findFocus());
        }
    }

    @Test public void theTrialBarIsWholeAndLeavesPlayAloneAtEverySize() throws Exception {
        for (String size : FLAT) for (String look : LOOKS) {
            try (ActivityController<HomeShellTest.Home> controller = open(look, size)) {
                HomeShellTest.Home home = controller.get();
                PluginSession.choose(home, "try", "almanac".equals(look) ? "panorama" : "almanac", "");
                controller.recreate();
                home = controller.get();
                lay(home);
                TextView keep = words(root(home), home.getString(R.string.plugin_keep)), back = words(root(home), home.getString(R.string.plugin_back));
                String at = look + " " + size;
                for (TextView button : new TextView[] {keep, back}) {
                    assertNotNull(at, button);
                    Rect place = bounds(home, button);
                    assertTrue(at + " whole " + place, place.left >= 0 && place.top >= 0 && place.right <= root(home).getWidth() && place.bottom <= root(home).getHeight());
                    assertTrue(at + " says all of it", button.getLayout().getEllipsisCount(button.getLineCount() - 1) == 0);
                }
                // It ends where the page's own content ends.
                View bar = keep;
                while (((View) bar.getParent()).getId() != android.R.id.content) bar = (View) bar.getParent();
                int margin = com.limelight.ui.PageMetrics.of(home).marginPx(), width = root(home).getWidth();
                if (home.getResources().getConfiguration().screenWidthDp < 860) {
                    assertEquals(at, margin, bounds(home, bar).left);
                    assertEquals(at, width - margin, bounds(home, bar).right);
                }
                PluginSession.choose(home, "own", "", "");
            }
        }
    }

    private static TextView words(View in, String words) {
        if (in instanceof TextView && words.contentEquals(((TextView) in).getText())) return (TextView) in;
        if (in instanceof ViewGroup) for (int i = 0; i < ((ViewGroup) in).getChildCount(); i++) {
            TextView found = words(((ViewGroup) in).getChildAt(i), words);
            if (found != null) return found;
        }
        return null;
    }

    @Test public void aDialogStandsInOneHalf() throws Exception {
        try (ActivityController<HomeShellTest.Home> controller = open("almanac", "w750dp-h832dp-port")) {
            HomeShellTest.Home home = controller.get();
            int width = root(home).getWidth(), height = root(home).getHeight();
            android.app.Dialog dialog = new com.limelight.ui.NavigationDialogBuilder(home).setTitle("End the game?").setPositiveButton("End", null).show();
            shadowOf(Looper.getMainLooper()).idle();
            int free = dialog.getWindow().getAttributes().width;
            fold(home, new Rect(width / 2 - 10, 0, width / 2 + 10, height), true);
            android.view.WindowManager.LayoutParams at = dialog.getWindow().getAttributes();
            int middle = width / 2 + at.x;
            assertTrue("not on the fold", middle - at.width / 2 >= width / 2 + 9 && middle + at.width / 2 <= width + 1);
            fold(home, null, true);
            assertEquals(free, dialog.getWindow().getAttributes().width);
            assertEquals(0, dialog.getWindow().getAttributes().x);
            dialog.dismiss();
        }
    }

    /** Its PC never answers: what the page shows is what it was given. */
    public static class Quiet extends HomeShellTest.Home {
        @Override void loadLibrary(String uniqueId) { }
    }

    @Test public void openingTheScreenKeepsTheGamesAndTheFocus() throws Exception {
        try (ActivityController<? extends HomeShellTest.Home> controller = open("almanac", "w411dp-h960dp-port", Quiet.class)) {
            serve(controller.get());
            show(controller.get());
            lay(controller.get());
            // Somebody has used the keys: the page is no longer at its start.
            press(controller.get(), android.view.KeyEvent.KEYCODE_DPAD_DOWN);
            RecyclerView list = list(controller.get());
            View card = shown(controller.get(), all(list, R.id.console_cover_frame)).get(1);
            while (!card.isFocusable()) card = (View) card.getParent();
            assertTrue(card.requestFocus());
            HomeFocusManager.Place before = ((HomeFocusManager) ReflectionHelpers.getField(controller.get(), "focus")).place();
            assertNotNull(before);
            RuntimeEnvironment.setQualifiers("w750dp-h832dp-port-420dpi");
            controller.recreate();
            HomeShellTest.Home home = controller.get();
            serve(home);
            lay(home);
            // The list finds the card again within a few frames.
            for (int i = 0; i < 6; i++) { shadowOf(Looper.getMainLooper()).idleFor(java.time.Duration.ofMillis(17)); lay(home); }
            assertTrue("the games are there without an answer from a PC", !all(list(home), R.id.console_cover_frame).isEmpty());
            HomeFocusManager.Place after = ((HomeFocusManager) ReflectionHelpers.getField(home, "focus")).place();
            assertNotNull(after);
            assertEquals("on Play " + after.play, before.key, after.key);
            assertTrue(after.focused);
            assertNull("used once", KeptHome.of(home).take(KeptHome.Page.class));
            // The PC's own answer comes a moment later: the same games, and the focus stays where it is.
            assertFalse("Play waits for the focus", (boolean) ReflectionHelpers.getField(home, "focusPending"));
            View held = root(home).findFocus();
            show(home);
            lay(home);
            assertEquals(held, root(home).findFocus());
        }
    }

    @Test public void aNameUnderASmallCoverHasTwoLinesAndEveryCardOfARowIsAsHigh() throws Exception {
        for (String look : new String[] {"almanac", "high-score"}) for (String size : new String[] {"w853dp-h533dp-land", "w411dp-h960dp-port"}) {
            try (ActivityController<HomeShellTest.Home> controller = open(look, size)) {
                HomeShellTest.Home home = controller.get();
                int width = 0, alone = 0;
                java.util.Map<Integer, Integer> rows = new java.util.HashMap<>();
                for (View frame : shown(home, all(list(home), R.id.console_cover_frame))) {
                    View card = (View) frame.getParent();
                    TextView name = card.findViewById(R.id.console_title);
                    // The stage's own cover has its name beside it.
                    if (name == null) continue;
                    String at = look + " " + size + " " + name.getText();
                    Integer high = rows.putIfAbsent(bounds(home, card).top, card.getHeight());
                    if (high != null) assertEquals(at, (int) high, card.getHeight());
                    boolean said = card.findViewById(R.id.console_badge).getVisibility() == View.VISIBLE;
                    width = frame.getWidth();
                    if (width >= 150 * home.getResources().getDisplayMetrics().density) continue;
                    assertEquals(at, said ? 1 : 2, name.getMaxLines());
                    if (!said) alone++;
                }
                assertTrue(look + " " + size + " has small covers", alone > 0 || width >= 150 * home.getResources().getDisplayMetrics().density);
            }
        }
    }

    /** Home gets the games of {@link #showHosts} the way a PC's answer reaches it. */
    private void show(HomeShellTest.Home home) {
        ReflectionHelpers.callInstanceMethod(home, "apply", ReflectionHelpers.ClassParameter.from(com.limelight.nativeapi.ConsoleSnapshot.class, snapshot),
                ReflectionHelpers.ClassParameter.from(HomeModel.class, model), ReflectionHelpers.ClassParameter.from(boolean.class, false),
                ReflectionHelpers.ClassParameter.from(boolean.class, true));
    }

    /** On a low page the words and buttons need more height than the picture was given: it ends where they do. */
    @Test public void aPictureIsAsHighAsTheWordsBesideIt() throws Exception {
        for (String look : new String[] {"almanac", "high-score"}) {
            try (ActivityController<HomeShellTest.Home> controller = open(look, "w853dp-h480dp-land")) {
                HomeShellTest.Home home = controller.get();
                GameStage stage = (GameStage) stage(home);
                Rect picture = bounds(home, stage.cover()), play = bounds(home, stage.findViewById(R.id.hero_play)), title = bounds(home, stage.findViewById(R.id.hero_title));
                int edge = Math.round(8 * home.getResources().getDisplayMetrics().density);
                assertTrue(look + " " + picture + " " + play, picture.bottom >= play.bottom - edge);
                assertTrue(look + " " + picture + " " + title, picture.top <= title.top);
            }
        }
    }

    /** The words give up lines before Play leaves the first screen, or the half a stage has of a folded one. */
    @Test @org.robolectric.annotation.GraphicsMode(org.robolectric.annotation.GraphicsMode.Mode.NATIVE) public void aLongNameLeavesPlayOnTheFirstScreen() throws Exception {
        for (String look : new String[] {"almanac", "high-score", "ledger", "panorama", "showcase"}) {
            for (String size : new String[] {"w832dp-h750dp-land", "w379dp-h419dp-port", "w320dp-h640dp-port"}) {
                boolean table = size.startsWith("w832");
                RuntimeEnvironment.setFontScale(table ? 1.3f : 2);
                try (ActivityController<HomeShellTest.Home> controller = open(look, size)) {
                    HomeShellTest.Home home = controller.get();
                    int height = root(home).getHeight(), middle = height / 2;
                    if (table) fold(home, new Rect(0, middle, root(home).getWidth(), middle), false);
                    GameStage stage = (GameStage) stage(home);
                    stage.setTitle("The Lantern Keepers of the Long Northern Winter");
                    stage.setFacts("Steam · Adventure · Role-playing · 42 h", 0);
                    lay(home);
                    View tabs = home.findViewById(R.id.shell_bottom);
                    int foot = table ? middle : tabs != null && tabs.isShown() ? bounds(home, tabs).top : height;
                    Rect play = bounds(home, stage.play());
                    assertTrue(look + " " + size + ": " + play + " over " + foot, play.bottom <= foot);
                    if (table) assertTrue(look + ": " + bounds(home, stage) + " over " + foot, bounds(home, stage).bottom <= foot + 1);
                    if (stage.cover().isShown()) assertTrue(look + " " + size + ": " + bounds(home, stage.cover()), stage.cover().getHeight() >= 40 * home.getResources().getDisplayMetrics().density);
                }
            }
        }
        RuntimeEnvironment.setFontScale(1);
    }

    /** A TV's rows end well over the button hints, a name's second line included, and none is cut there. */
    @Test @org.robolectric.annotation.GraphicsMode(org.robolectric.annotation.GraphicsMode.Mode.NATIVE) public void rowsEndOverATelevisionsHints() throws Exception {
        for (String look : new String[] {"almanac", "high-score", "ledger", "panorama", "showcase"}) {
            try (ActivityController<HomeShellTest.Home> controller = open(look, "w960dp-h540dp-land-television")) {
                HomeShellTest.Home home = controller.get();
                int words = root(home).getHeight() - HomeHints.foot(com.limelight.ui.PageMetrics.of(home), home.findViewById(R.id.home_hints));
                int air = Math.round(7 * home.getResources().getDisplayMetrics().density);
                RecyclerView list = list(home);
                int end = bounds(home, list).top + (list.getClipBounds() == null ? list.getHeight() : list.getClipBounds().bottom), rows = 0;
                for (int id : new int[] {R.id.console_cover_frame, R.id.console_title}) for (View part : shown(home, all(list, id))) {
                    Rect at = bounds(home, part);
                    View row = list.findContainingItemView(part);
                    if (at.top >= end || row != null && row.getAlpha() < .01f) continue;
                    rows++;
                    assertTrue(look + ": " + at + " over " + words, at.bottom <= words - air);
                    assertTrue(look + ": " + at + " cut at " + end, at.bottom <= end);
                }
                assertTrue(look, rows > 0);
            }
        }
    }

    /** With three buttons beside it Play still stands in the middle: on a narrow phone they have a row under it. */
    @Test public void aRoundPlayStaysInTheMiddleOfANarrowPhone() throws Exception {
        for (String size : new String[] {"w320dp-h676dp-port", "w411dp-h960dp-port", "w832dp-h750dp-land"}) {
            try (ActivityController<HomeShellTest.Home> controller = open("showcase", size)) {
                HomeShellTest.Home home = controller.get();
                GameStage stage = (GameStage) stage(home);
                for (int id : new int[] {R.id.detail_favourite, R.id.detail_options}) stage.addAction(id, R.drawable.ic_star, "One", "One");
                stage.requestLayout();
                lay(home);
                Rect play = bounds(home, stage.play());
                assertTrue(size + ": " + play, Math.abs(play.centerX() - root(home).getWidth() / 2) <= 1);
                for (int id : new int[] {R.id.detail_favourite, R.id.detail_options}) {
                    Rect button = bounds(home, stage.findViewById(id));
                    assertTrue(size + ": " + button, button.left >= 0 && button.right <= root(home).getWidth() && !Rect.intersects(button, play));
                }
            }
        }
    }

    @Test public void panoramaKeepsAWayBackToAHiddenRunningGame() throws Exception {
        ConsoleRig rig = new ConsoleRig(temporary.newFolder());
        try (ActivityController<HomeShellTest.Home> controller = open("panorama", "w411dp-h960dp-port")) {
            HomeShellTest.Home home = controller.get();
            ConsoleHomeAdapter shelves = ReflectionHelpers.getField(home, "shelves");
            rig.seedTower();
            HomeModel before = rig.towerModel();
            rig.repository.setHidden(before.copiesOf(before.library.get(0)), true);
            rig.transport.reply("tower", "session", NativeApiFixtures.ok(NativeApiFixtures.session("streaming", "other_device",
                    "{\"install_id\":\"t-portal\",\"app_id\":11,\"title\":\"Portal\"}", "[]")));
            HomeModel hidden = rig.towerModel();
            assertEquals(1, hidden.library.size());
            shelves.submit(hidden);
            lay(home);
            assertEquals("Portal", named(firstCard(home)));
            assertEquals("Portal", title(home));
        } finally {
            rig.close();
        }
    }

    @Test public void oneStepInPanoramaKeepsTheSameCovers() throws Exception {
        androidx.test.platform.app.InstrumentationRegistry.getInstrumentation().setInTouchMode(false);
        try (ActivityController<HomeShellTest.Home> controller = open("panorama", "w411dp-h960dp-port")) {
            HomeShellTest.Home home = controller.get();
            View first = firstCard(home);
            assertTrue(first.requestFocus());
            lay(home);
            RecyclerView row = (RecyclerView) first.getParent();
            View second = row.getLayoutManager().findViewByPosition(1);
            assertNotNull(second);
            RecyclerView.AdapterDataObserver observer = new RecyclerView.AdapterDataObserver() {
                @Override public void onChanged() { throw new AssertionError("Reloaded the row"); }
                @Override public void onItemRangeChanged(int at, int count) { throw new AssertionError("Rebound covers"); }
            };
            row.getAdapter().registerAdapterDataObserver(observer);
            press(home, android.view.KeyEvent.KEYCODE_DPAD_RIGHT);
            shadowOf(Looper.getMainLooper()).idleFor(java.time.Duration.ofMillis(240));
            lay(home);
            row.getAdapter().unregisterAdapterDataObserver(observer);
            assertEquals(first, row.getLayoutManager().findViewByPosition(0));
            assertEquals(second, root(home).findFocus());
            assertEquals(named(second), title(home));
        }
    }

    @Test public void panoramaGameProfileStaysWithTheGameAndReturnsFocusToPlay() throws Exception {
        StreamProfiles.create(context, "Desk", new HostStreamProfile());
        try (ActivityController<HomeShellTest.Home> controller = open("panorama", "w393dp-h852dp-port")) {
            assertFalse(stage(controller.get()).findViewById(R.id.hero_profile).isShown());
        }
        String longName = "Living room, 120 fps";
        StreamProfiles.create(context, longName, new HostStreamProfile());
        for (String size : new String[]{"w393dp-h852dp-port", "w750dp-h832dp-port", "w960dp-h540dp-land-television"}) {
            try (ActivityController<HomeShellTest.Home> controller = open("panorama", size)) {
                HomeShellTest.Home home = controller.get();
                androidx.test.platform.app.InstrumentationRegistry.getInstrumentation().setInTouchMode(false);
                View play = stage(home).findViewById(R.id.hero_play);
                TextView profile = stage(home).findViewById(R.id.hero_profile);
                assertTrue(profile.isShown());
                assertTrue(play.requestFocus());
                press(home, android.view.KeyEvent.KEYCODE_DPAD_RIGHT);
                assertTrue(size, profile.hasFocus());
                profile.performClick();
                android.app.Dialog sheet = org.robolectric.shadows.ShadowDialog.getLatestDialog();
                View menu = sheet.getWindow().getDecorView();
                assertNotNull(words(menu, home.getString(R.string.profiles_manage)));
                assertNotNull(words(menu, home.getString(R.string.ui_mode_auto)));
                words(menu, longName).performClick();
                lay(home);
                assertTrue(size, play.isFocused());
                assertEquals(longName, profile.getText().toString());
                assertTrue(profile.getContentDescription().toString().contains(longName));
                Rect a = bounds(home, play), b = bounds(home, profile);
                assertEquals(size, a.top, b.top, 1);
                assertEquals(size, a.bottom, b.bottom, 1);
                assertTrue(size + a + b, a.right < b.left && b.right < bounds(home, stage(home).findViewById(R.id.hero_more)).left);
                assertEquals(size, a.left, bounds(home, firstCard(home).findViewById(R.id.console_cover_frame)).left, 1);
                profile.requestFocus();
                profile.performClick();
                org.robolectric.shadows.ShadowDialog.getLatestDialog().cancel();
                lay(home);
                assertTrue(play.isFocused());
                assertEquals(longName, profile.getText().toString());
            }
        }
    }

    /** Play and the first poster share a margin. The game has one title, and its card keeps its spoken name. */
    @Test public void panoramaKeepsPlayAndThePostersWithinReach() throws Exception {
        for (String size : FLAT) {
            try (ActivityController<HomeShellTest.Home> controller = open("panorama", size)) {
                HomeShellTest.Home home = controller.get();
                Rect play = bounds(home, stage(home).findViewById(R.id.hero_play));
                View card = firstCard(home);
                Rect poster = bounds(home, card.findViewById(R.id.console_cover_frame));
                assertEquals(size, play.left, poster.left, 1);
                assertEquals(size, poster.width() * 1.5, poster.height(), 2);
                assertFalse(card.findViewById(R.id.console_title).isShown());
                assertEquals(title(home), named(card));
                assertTrue(size, poster.top >= play.bottom);
                if (size.startsWith("w411")) assertTrue(play.top > root(home).getHeight() / 2);
            }
        }
    }

    @Test public void panoramaSwitchesRowsAndKeepsTheGridAndViewButtonsInReach() throws Exception {
        RuntimeEnvironment.setFontScale(1.3f);
        ConsoleRig rig = new ConsoleRig(temporary.newFolder());
        try (ActivityController<HomeShellTest.Home> controller = open("panorama", "w320dp-h676dp-port")) {
            HomeShellTest.Home home = controller.get();
            ConsoleHomeAdapter shelves = ReflectionHelpers.getField(home, "shelves");
            rig.seedTower();
            rig.repository.setFavourite("tower", "Tower", 12, "Zelda", true);
            shelves.submit(rig.towerModel());
            lay(home);
            HomeStrip strip = shelves.shownStrip();
            View all = strip.findViewById(R.id.home_all), stars = strip.findViewById(R.id.home_favourites);
            assertTrue(all.isSelected());
            assertEquals(View.GONE, strip.findViewById(R.id.home_everything).getVisibility());
            assertTrue(stars.requestFocus());
            stars.performClick();
            lay(home);
            assertEquals(stars, root(home).findFocus());
            assertTrue(stars.isSelected());
            assertEquals("Zelda", title(home));
            assertEquals("Zelda", named(firstCard(home)));
            assertEquals(1, shown(home, all(list(home), R.id.console_cover_frame)).size());
            all.performClick();
            lay(home);
            assertTrue(all.isSelected());
            assertEquals(2, shown(home, all(list(home), R.id.console_cover_frame)).size());
            // The grid appears as soon as the games no longer fit, even with both labels at a large text size.
            String[] games = new String[12];
            games[0] = NativeApiFixtures.game("t-zelda", 12, "Zelda", null, false);
            for (int i = 1; i < games.length; i++) games[i] = NativeApiFixtures.game("game-" + i, 20 + i, "Game " + i, null, false);
            rig.transport.reply("tower", "library", NativeApiFixtures.ok(NativeApiFixtures.library("t2", games)));
            shelves.submit(rig.towerModel());
            lay(home);
            assertTrue(strip.findViewById(R.id.home_everything).isShown());
            ((TextView) all).setText("Alle Spiele");
            ((TextView) stars).setText("Favoriten");
            lay(home);
            int side = home.getResources().getDimensionPixelSize(R.dimen.touch_target);
            int end = 0;
            for (View button : new View[]{all, stars, strip.findViewById(R.id.home_everything), strip.findViewById(R.id.console_view)}) {
                Rect rect = bounds(home, button);
                assertTrue(home.getResources().getResourceEntryName(button.getId()) + " " + rect + ", previous " + end + ", target " + side,
                        rect.left >= end && rect.width() >= side && rect.right <= root(home).getWidth());
                end = rect.right;
            }
        } finally {
            HomeStrip.choose(false);
            RuntimeEnvironment.setFontScale(1);
            rig.close();
        }
    }

    /** Home's bar has one button more. Where that costs the app's name its room, the other pages leave it out too: no tab moves. */
    @Test public void theTabsStandInOnePlaceOnEveryPage() throws Exception {
        try (ActivityController<HomeShellTest.Home> controller = open("ledger", "w832dp-h750dp-land")) {
            View bar = controller.get().findViewById(R.id.shell_top), split = bar.findViewById(R.id.home_split);
            java.util.Set<Integer> places = new java.util.HashSet<>();
            for (int width = 700; width < 2600; width += 20) {
                split.setVisibility(View.VISIBLE);
                int home = tabsAt(bar, width);
                split.setVisibility(View.GONE);
                assertEquals("in " + width, home, tabsAt(bar, width));
                places.add(home);
            }
            assertTrue("with the name and without it: " + places, places.size() > 1);
        }
    }

    private static int tabsAt(View bar, int width) {
        bar.measure(View.MeasureSpec.makeMeasureSpec(width, View.MeasureSpec.EXACTLY), View.MeasureSpec.makeMeasureSpec(168, View.MeasureSpec.EXACTLY));
        bar.layout(0, 0, width, 168);
        return bar.findViewById(R.id.shell_bar).getLeft();
    }

    /** High Score's picture ends the line. Its left edge is the one of a cover under it, also with the player's own size of covers. The
     *  pixels that whole covers leave over are spread along the row, so two of them may lie between. */
    @Test public void aWidePictureBeginsWhereACoverUnderItDoes() throws Exception {
        for (String size : new String[] {"w750dp-h832dp-port", "w832dp-h750dp-land", "w1280dp-h800dp-land"}) {
            for (HomeView.Size covers : new HomeView.Size[] {HomeView.Size.MEDIUM, HomeView.Size.SMALL}) {
                HomeView before = PluginViews.read(context, false);
                PluginSession.choose(context, "use", "high-score", "");
                PluginViews.save(context, before, new HomeView(before.layout, before.group, covers));
                try (ActivityController<HomeShellTest.Home> controller = open("high-score", size)) {
                    HomeShellTest.Home home = controller.get();
                    Rect picture = bounds(home, ((GameStage) stage(home)).cover());
                    int left = picture.left;
                    ViewGroup cards = home.findViewById(R.id.shelf_cards);
                    List<Integer> lefts = new ArrayList<>();
                    for (int i = 0; i < cards.getChildCount(); i++) lefts.add(bounds(home, cards.getChildAt(i).findViewById(R.id.console_cover_frame)).left);
                    assertTrue(size + " " + covers + ": " + picture + " " + lefts, lefts.stream().anyMatch(at -> Math.abs(at - left) <= 2));
                }
            }
        }
    }

    @org.robolectric.annotation.GraphicsMode(org.robolectric.annotation.GraphicsMode.Mode.NATIVE)
    @Test public void aTableSaysWholeWhenAGameWasLastPlayed() throws Exception {
        for (float letters : new float[] {1, 1.15f, 1.3f}) for (String size : new String[] {"w620dp-h900dp-port", "w750dp-h832dp-port", "w832dp-h750dp-land"}) {
            RuntimeEnvironment.setFontScale(letters);
            try (ActivityController<HomeShellTest.Home> controller = open("ledger", "de-" + size)) {
                HomeShellTest.Home home = controller.get();
                ViewGroup row = null;
                for (View frame : shown(home, all(list(home), R.id.console_cover_frame))) {
                    if (((ViewGroup) frame.getParent()).getChildCount() > 5) row = (ViewGroup) frame.getParent();
                }
                TextView played = (TextView) row.getChildAt(row.getChildCount() - 2);
                String words = home.getResources().getQuantityString(R.plurals.console_list_played_days, 12, 12);
                if (letters == 1 && !size.startsWith("w620")) assertEquals(size, View.VISIBLE, played.getVisibility());
                float needs = played.getPaint().measureText(words);
                // Without columns this stands under the name.
                if (played.getVisibility() == View.VISIBLE) assertTrue(size + " " + letters + ": " + needs + " in " + played.getWidth(), needs <= played.getWidth());
            } finally {
                RuntimeEnvironment.setFontScale(1);
            }
        }
    }

    @Test public void aTablesNamesStayOnOneLineAndItsValuesBeginTogether() throws Exception {
        try (ActivityController<HomeShellTest.Home> controller = open("ledger", "w411dp-h960dp-port")) {
            com.limelight.ui.PageMetrics metrics = com.limelight.ui.PageMetrics.of(controller.get());
            List<android.widget.LinearLayout> rows = new ArrayList<>();
            for (String name : new String[] {"Kritikerbewertung", "Spielzeit"}) {
                android.widget.LinearLayout row = new android.widget.LinearLayout(controller.get());
                for (String word : new String[] {name, "Lantern Row\nInteractive"}) {
                    TextView text = new TextView(controller.get());
                    text.setTypeface(android.graphics.Typeface.MONOSPACE);
                    text.setText(word);
                    row.addView(text);
                }
                rows.add(row);
            }
            PluginFacts body = new PluginFacts(controller.get(), rows, metrics);
            int width = metrics.px(331);
            body.measure(View.MeasureSpec.makeMeasureSpec(width, View.MeasureSpec.EXACTLY), View.MeasureSpec.makeMeasureSpec(0, View.MeasureSpec.UNSPECIFIED));
            body.layout(0, 0, width, body.getMeasuredHeight());
            for (android.widget.LinearLayout row : rows) {
                assertEquals(1, ((TextView) row.getChildAt(0)).getLineCount());
                assertTrue(((TextView) row.getChildAt(1)).getLineCount() > 1);
                assertEquals("the name stands on its value's first line", row.getChildAt(1).getTop() + row.getChildAt(1).getBaseline(),
                        row.getChildAt(0).getTop() + row.getChildAt(0).getBaseline());
                assertEquals(rows.get(0).getChildAt(1).getLeft(), row.getChildAt(1).getLeft());
                assertEquals(width, row.getChildAt(1).getRight());
            }
        }
    }

    /** The PC service answers here: Home knows its games from it. */
    private static void serve(HomeShellTest.Home home) {
        HostFeed feed = ReflectionHelpers.getField(home, "feed");
        ReflectionHelpers.setField(feed, "binder", new com.limelight.computers.ComputerManagerService().new ComputerManagerBinder() {
            @Override public String getUniqueId() { return "0123456789ABCDEF"; }
            @Override public void stopPolling() { }
            @Override public void waitForPollingStopped() { }
        });
    }


    @Test public void panoramaKeepsViewWhenOnlyAHiddenSessionRemains() throws Exception {
        ConsoleRig rig = new ConsoleRig(temporary.newFolder());
        try (ActivityController<HomeShellTest.Home> controller = open("panorama", "w1280dp-h800dp-land")) {
            HomeShellTest.Home home = controller.get();
            ConsoleHomeAdapter shelves = ReflectionHelpers.getField(home, "shelves");
            rig.seedTower();
            HomeModel before = rig.towerModel();
            for (HomeModel.GameCard card : before.library) rig.repository.setHidden(before.copiesOf(card), true);
            rig.transport.reply("tower", "session", NativeApiFixtures.ok(NativeApiFixtures.session("streaming", "other_device",
                    "{\"install_id\":\"t-portal\",\"app_id\":11,\"title\":\"Portal\"}", "[]")));
            HomeModel hidden = rig.towerModel();
            assertTrue(hidden.library.isEmpty());
            shelves.submit(hidden);
            lay(home);
            assertEquals("Portal", named(firstCard(home)));
            assertNotNull(shelves.shownStrip());
            assertTrue(shelves.shownStrip().findViewById(R.id.console_view).isShown());
        } finally {
            rig.close();
        }
    }

    @Test public void panoramaRefreshesTheTvStageWhilePlayKeepsFocus() throws Exception {
        ConsoleRig rig = new ConsoleRig(temporary.newFolder());
        try (ActivityController<HomeShellTest.Home> controller = open("panorama", "w960dp-h540dp-land-television")) {
            HomeShellTest.Home home = controller.get();
            androidx.test.platform.app.InstrumentationRegistry.getInstrumentation().setInTouchMode(false);
            com.limelight.nvstream.http.ComputerDetails pc = NativeApiFixtures.nativeHost("tower", "Tower", true);
            HostFeed feed = ReflectionHelpers.getField(home, "feed");
            feed.update(pc);
            ConsoleHomeAdapter shelves = ReflectionHelpers.getField(home, "shelves");
            HomeAmbience ambience = ReflectionHelpers.getField(home, "ambience");
            // Finish opening the fixture's fourteen games before choosing one for the TV stage.
            shadowOf(Looper.getMainLooper()).idleFor(java.time.Duration.ofMillis(240));
            TextView play = null;
            for (boolean live : new boolean[]{false, true, false}) {
                pc.runningGameId = live ? 11 : 0;
                rig.transport.reply("tower", "library", NativeApiFixtures.ok(NativeApiFixtures.library(live ? "live" : "idle",
                        NativeApiFixtures.game("t-portal", 11, "Portal", null, live))));
                rig.transport.reply("tower", "session", NativeApiFixtures.ok(live ? NativeApiFixtures.session("streaming", "you",
                        "{\"install_id\":\"t-portal\",\"app_id\":11,\"title\":\"Portal\"}", "[]") : NativeApiFixtures.IDLE));
                snapshot = rig.repository.refresh(java.util.Collections.singletonList(pc));
                model = HomeModel.of(snapshot, java.util.Collections.singleton("tower"));
                show(home);
                // Only the initial choice selects a card. Stream return and quit must update
                // the same button on the next frame without another focus event.
                if (play == null) ambience.refresh(shelves.itemAt(shelves.firstCard()));
                ambience.doFrame(0);
                lay(home);
                if (play == null) {
                    play = stage(home).findViewById(R.id.hero_play);
                    assertTrue(play.requestFocus());
                    ReflectionHelpers.setField(home, "atStart", false);
                    ReflectionHelpers.setField(home, "focusPending", false);
                }
                assertTrue(play.hasFocus());
                assertEquals("Portal", title(home));
                assertEquals(home.getString(live ? R.string.applist_menu_resume : R.string.library_play), play.getText().toString());
            }
        } finally {
            rig.close();
        }
    }

    @Test public void panoramaReadsTheFactBeforePlayAndNamesTheLibraryButton() throws Exception {
        try (ActivityController<HomeShellTest.Home> controller = open("panorama", "w411dp-h960dp-port")) {
            GameStage stage = (GameStage) stage(controller.get());
            View fact = ReflectionHelpers.getField(stage.plugin, "fact");
            assertTrue(stage.indexOfChild(stage.findViewById(R.id.stage_words)) < stage.indexOfChild(fact));
            assertTrue(stage.indexOfChild(fact) < stage.indexOfChild(stage.findViewById(R.id.stage_actions)));
            ConsoleHomeAdapter shelves = ReflectionHelpers.getField(controller.get(), "shelves");
            View library = shelves.shownStrip().findViewById(R.id.home_everything);
            assertEquals(controller.get().getString(R.string.library_open), library.getContentDescription());
        }
    }

    @org.robolectric.annotation.GraphicsMode(org.robolectric.annotation.GraphicsMode.Mode.NATIVE)
    @Test public void panoramaFitsTheWordsAtDoubleSizeAndReachesBothEndCovers() throws Exception {
        RuntimeEnvironment.setFontScale(2f);
        try (ActivityController<HomeShellTest.Home> controller = open("panorama", "w320dp-h676dp-port")) {
            HomeShellTest.Home home = controller.get();
            ConsoleHomeAdapter shelves = ReflectionHelpers.getField(home, "shelves");
            HomeStrip strip = shelves.shownStrip();
            float dp = home.getResources().getDisplayMetrics().density;
            for (int id : new int[]{R.id.home_all, R.id.home_favourites}) {
                TextView word = strip.findViewById(id);
                word.setVisibility(View.VISIBLE);
                lay(home);
                assertTrue(word.getHeight() >= Math.round(48 * dp));
                assertEquals(0, word.getLayout().getEllipsisCount(0));
                assertTrue(word.getTotalPaddingTop() + word.getLayout().getLineBottom(0) + Math.round(4 * dp) <= word.getHeight());
            }
            View tune = strip.findViewById(R.id.console_view);
            assertEquals(root(home).getWidth() - com.limelight.ui.PageMetrics.of(home).marginPx(),
                    bounds(home, tune).centerX() + Math.round(8 * dp), 1);
            RecyclerView cards = list(home).findViewById(R.id.shelf_cards);
            int last = cards.getAdapter().getItemCount() - 1;
            assertTrue(last > 2);
            for (int end : new int[]{last, 0}) {
                cards.scrollToPosition(end);
                lay(home);
                View card = cards.getLayoutManager().findViewByPosition(end);
                assertNotNull(card);
                assertTrue(card.getLeft() >= 0 && card.getRight() <= cards.getWidth());
            }
        } finally {
            RuntimeEnvironment.setFontScale(1f);
        }
    }

    @Test public void panoramaOnlyWritesAnUncoveredGamesNameOnce() throws Exception {
        try (ActivityController<HomeShellTest.Home> controller = open("panorama", "w1280dp-h800dp-land")) {
            HomeShellTest.Home home = controller.get();
            ConsoleHomeAdapter shelves = ReflectionHelpers.getField(home, "shelves");
            for (HomeView.Group group : new HomeView.Group[]{HomeView.Group.NONE, HomeView.Group.STORE, HomeView.Group.NONE}) {
                shelves.setGroup(group);
                shelves.submit(model);
                lay(home);
                View card = firstCard(home);
                View tile = card.findViewById(R.id.console_cover_text);
                boolean caption = card.findViewById(R.id.console_title).isShown();
                assertEquals(group == HomeView.Group.STORE, caption);
                for (String name : new String[]{"Desktop", "Portal"}) {
                    boolean written = ReflectionHelpers.callInstanceMethod(tile, "writes",
                            ReflectionHelpers.ClassParameter.from(String.class, name));
                    assertEquals(!caption, written);
                }
            }
        }
    }

    @Test public void panoramaFoldScrollsImmediatelyUnderReducedMotion() {
        android.content.SharedPreferences prefs = android.preference.PreferenceManager.getDefaultSharedPreferences(context);
        String key = com.limelight.ui.Motion.REDUCE_MOTION;
        String old = prefs.getString(key, null);
        try {
            prefs.edit().putString(key, com.limelight.ui.Motion.REDUCE).commit();
            ConsoleHomeAdapter.FoldGrid grid = new ConsoleHomeAdapter.FoldGrid(context, 2, () -> false);
            class Row extends RecyclerView {
                boolean moved;
                Row(android.content.Context ctx) { super(ctx); }
                @Override public void scrollBy(int x, int y) { moved = true; }
            }
            Row row = new Row(context);
            row.layout(0, 0, 300, 200);
            row.setLayoutManager(grid);
            View card = new View(context);
            card.layout(300, 0, 400, 100);
            grid.requestChildRectangleOnScreen(row, card, new Rect(0, 0, 100, 100), false, false);
            assertTrue(row.moved);
        } finally {
            prefs.edit().putString(key, old).commit();
        }
    }

    @Test
    @org.robolectric.annotation.GraphicsMode(org.robolectric.annotation.GraphicsMode.Mode.NATIVE)
    public void panoramaGameProfileUsesTheDefaultWordForBothRows() throws Exception {
        StreamProfiles.create(context, "A", new HostStreamProfile());
        StreamProfiles.create(context, "Desk", new HostStreamProfile());
        RuntimeEnvironment.setFontScale(1.3f);
        try {
            for (String language : new String[] {"de", "ru", "pl"}) {
                try (ActivityController<HomeShellTest.Home> controller = open("panorama", language + "-w360dp-h780dp-port")) {
                    HomeShellTest.Home home = controller.get();
                    androidx.test.platform.app.InstrumentationRegistry.getInstrumentation().setInTouchMode(false);
                    lay(home);
                    View play = stage(home).findViewById(R.id.hero_play);
                    TextView profile = stage(home).findViewById(R.id.hero_profile);
                    Rect a = bounds(home, play), b = bounds(home, profile);
                    assertEquals(language, 0, profile.getLayout().getEllipsisCount(0));
                    boolean below = b.top >= a.bottom;
                    if ("ru".equals(language)) assertTrue(language + a + b, below);
                    if (below) {
                        assertEquals(a.left, b.left);
                        assertEquals(bounds(home, stage(home).findViewById(R.id.hero_more)).right, b.right);
                        assertEquals(a.height(), b.height());
                    }
                    profile.performClick();
                    android.app.Dialog sheet = org.robolectric.shadows.ShadowDialog.getLatestDialog();
                    words(sheet.getWindow().getDecorView(), "Desk").performClick();
                    lay(home);
                    assertEquals(below, bounds(home, profile).top >= bounds(home, play).bottom);
                    profile.performClick();
                    sheet = org.robolectric.shadows.ShadowDialog.getLatestDialog();
                    words(sheet.getWindow().getDecorView(), home.getString(R.string.ui_mode_auto)).performClick();
                    // The two labels depend only on whether this library has favourites.
                    ConsoleHomeAdapter shelves = ReflectionHelpers.getField(home, "shelves");
                    assertFalse(shelves.shownStrip().findViewById(R.id.home_all).isShown());
                    ConsoleRig rig = new ConsoleRig(temporary.newFolder());
                    try {
                        rig.seedTower();
                        rig.repository.setFavourite("tower", "Tower", 12, "Zelda", true);
                        shelves.submit(rig.towerModel());
                        lay(home);
                        View button = stage(home).findViewById(R.id.hero_profile);
                        assertTrue(button.isShown());
                        for (int id : new int[]{R.id.home_all, R.id.home_favourites}) {
                            View label = shelves.shownStrip().findViewById(id);
                            assertTrue(language, label.isShown());
                            assertTrue(language, bounds(home, label).top >= bounds(home, button).bottom);
                        }
                    } finally {
                        rig.close();
                    }
                }
            }
        } finally {
            RuntimeEnvironment.setFontScale(1);
        }
    }

    @Test
    @org.robolectric.annotation.GraphicsMode(org.robolectric.annotation.GraphicsMode.Mode.NATIVE)
    public void panoramaGameProfileWalksBothRowsAndCovers() throws Exception {
        StreamProfiles.create(context, "A", new HostStreamProfile());
        StreamProfiles.create(context, "B", new HostStreamProfile());
        RuntimeEnvironment.setFontScale(1.3f);
        try (ActivityController<HomeShellTest.Home> controller = open("panorama", "ru-w360dp-h780dp-port")) {
            HomeShellTest.Home home = controller.get();
            androidx.test.platform.app.InstrumentationRegistry.getInstrumentation().setInTouchMode(false);
            View stage = stage(home), play = stage.findViewById(R.id.hero_play), profile = stage.findViewById(R.id.hero_profile);
            assertTrue(bounds(home, profile).top >= bounds(home, play).bottom);
            assertTrue("Play is focusable after touch", play.requestFocusFromTouch());
            lay(home);
            assertTrue(play.hasFocus());
            press(home, android.view.KeyEvent.KEYCODE_DPAD_DOWN);
            assertTrue(profile.hasFocus());
            walk(home, android.view.KeyEvent.KEYCODE_DPAD_DOWN, 2, "covers",
                    () -> root(home).findFocus().findViewById(R.id.console_cover_frame) != null, null, stage);
            walk(home, android.view.KeyEvent.KEYCODE_DPAD_UP, 2, "profile", profile::hasFocus, null, stage);
            press(home, android.view.KeyEvent.KEYCODE_DPAD_UP);
            assertTrue(play.hasFocus());
        } finally {
            RuntimeEnvironment.setFontScale(1);
        }
    }

    @Test public void panoramaGameProfileWaitsForOnePc() throws Exception {
        StreamProfiles.create(context, "A", new HostStreamProfile());
        StreamProfiles.create(context, "B", new HostStreamProfile());
        try (ActivityController<HomeShellTest.Home> controller = open("panorama", "w393dp-h852dp-port")) {
            HomeShellTest.Home home = controller.get();
            showHosts(home, 1, true, NativeApiFixtures.nativeHost("tower", "Tower", true),
                    NativeApiFixtures.nativeHost("loft", "Loft", true));
            ReflectionHelpers.<HomeChrome>getField(home, "chrome").onContent();
            lay(home);
            TextView play = stage(home).findViewById(R.id.hero_play);
            assertEquals(home.getString(R.string.console_hint_open), play.getText().toString());
            assertFalse(stage(home).findViewById(R.id.hero_profile).isShown());
        }
    }

    @Test public void panoramaGameProfileRefreshesAfterManagement() throws Exception {
        StreamProfiles.create(context, "Desk", new HostStreamProfile());
        String couch = StreamProfiles.create(context, "Couch", new HostStreamProfile());
        try (ActivityController<HomeShellTest.Home> controller = open("panorama", "w393dp-h852dp-port")) {
            HomeShellTest.Home home = controller.get();
            TextView button = stage(home).findViewById(R.id.hero_profile);
            button.performClick();
            android.app.Dialog menu = org.robolectric.shadows.ShadowDialog.getLatestDialog();
            words(menu.getWindow().getDecorView(), "Couch").performClick();
            controller.pause();
            StreamProfiles.rename(context, couch, "Room");
            controller.resume();
            lay(home);
            button = stage(home).findViewById(R.id.hero_profile);
            assertEquals("Room", button.getText().toString());
        }
    }

    @Test public void panoramaGameProfileFollowsRefreshAndClosesWhenRemoved() throws Exception {
        StreamProfiles.create(context, "A", new HostStreamProfile());
        StreamProfiles.create(context, "Desk", new HostStreamProfile());
        try (ActivityController<HomeShellTest.Home> controller = open("panorama", "w393dp-h852dp-port")) {
            HomeShellTest.Home home = controller.get();
            ConsoleHomeAdapter shelves = ReflectionHelpers.getField(home, "shelves");
            HomeStage hero = ReflectionHelpers.getField(shelves, "stage");
            HomeModel.GameCard old = hero.game();
            TextView button = stage(home).findViewById(R.id.hero_profile);
            button.performClick();
            android.app.Dialog sheet = org.robolectric.shadows.ShadowDialog.getLatestDialog();
            HomeModel.GameCard fresh = new HomeModel.GameCard(old.key, "Renamed", old.hostUuid, old.hostName, old.appId,
                    old.badge, old.source, old.hostCount, old.favourite);
            hero.show(fresh, true, false);
            assertTrue(sheet.isShowing());
            words(sheet.getWindow().getDecorView(), "Desk").performClick();
            lay(home);
            assertEquals("Desk", button.getText().toString());
            button.performClick();
            sheet = org.robolectric.shadows.ShadowDialog.getLatestDialog();
            View play = stage(home).findViewById(R.id.hero_play);
            View stale = words(sheet.getWindow().getDecorView(), "A");
            shelves.submit(HomeModel.empty());
            lay(home);
            assertFalse(sheet.isShowing());
            assertFalse(play.isFocused());
            stale.performClick();
            hero.show(fresh, true, false);
            assertEquals("Desk", button.getText().toString());
        }
    }

    @Test public void panoramaGameProfileAndMoreWalkTheirSharedLowerRow() throws Exception {
        StreamProfiles.create(context, "A", new HostStreamProfile());
        StreamProfiles.create(context, "Desk", new HostStreamProfile());
        try (ActivityController<HomeShellTest.Home> controller = open("panorama", "w960dp-h540dp-land-television")) {
            HomeShellTest.Home home = controller.get();
            View stage = stage(home), play = stage.findViewById(R.id.hero_play);
            View profile = stage.findViewById(R.id.hero_profile), more = stage.findViewById(R.id.hero_more);
            assertTrue(profile.requestFocusFromTouch());
            // Exercise the non-phone two-row layout independently of system font metrics.
            for (int key : new int[]{android.view.KeyEvent.KEYCODE_DPAD_RIGHT, android.view.KeyEvent.KEYCODE_DPAD_LEFT,
                    android.view.KeyEvent.KEYCODE_DPAD_RIGHT, android.view.KeyEvent.KEYCODE_DPAD_DOWN}) {
                profile.offsetTopAndBottom(play.getBottom() + 8 - profile.getTop());
                more.offsetTopAndBottom(profile.getTop() - more.getTop());
                press(home, key);
                if (key == android.view.KeyEvent.KEYCODE_DPAD_RIGHT) assertTrue(more.hasFocus());
                else if (key == android.view.KeyEvent.KEYCODE_DPAD_LEFT) assertTrue(profile.hasFocus());
                else assertFalse(profile.hasFocus() || more.hasFocus());
            }
        }
    }
}
