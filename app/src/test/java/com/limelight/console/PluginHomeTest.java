/** What client/plugins/README.md promises of every look: one page edge, one grid, nothing on the fold and the same place after it. */
package com.limelight.console;

import static org.junit.Assert.assertEquals;
import static org.junit.Assert.assertFalse;
import static org.junit.Assert.assertNotNull;
import static org.junit.Assert.assertNull;
import static org.junit.Assert.assertTrue;
import static org.robolectric.Shadows.shadowOf;

import android.app.Application;
import android.content.Context;
import android.graphics.Rect;
import android.os.Looper;
import android.view.View;
import android.view.ViewGroup;
import android.widget.TextView;

import androidx.core.util.Consumer;
import androidx.recyclerview.widget.RecyclerView;
import androidx.window.layout.FoldingFeature;
import androidx.window.layout.WindowLayoutInfo;

import com.limelight.PcViewLifecycleTest;
import com.limelight.R;
import com.limelight.nativeapi.NativeApiFixtures;
import com.limelight.nvstream.http.ComputerDetails;
import com.limelight.ui.GlassHost;
import com.limelight.ui.PluginSession;

import org.json.JSONObject;
import org.junit.After;
import org.junit.Test;
import org.junit.runner.RunWith;
import org.robolectric.RobolectricTestRunner;
import org.robolectric.RuntimeEnvironment;
import org.robolectric.android.controller.ActivityController;
import org.robolectric.annotation.Config;
import org.robolectric.annotation.Implementation;
import org.robolectric.annotation.Implements;
import org.robolectric.util.ReflectionHelpers;

import java.util.ArrayList;
import java.util.Collections;
import java.util.List;

@RunWith(RobolectricTestRunner.class)
@Config(sdk = 33, application = Application.class,
        shadows = {PcViewLifecycleTest.NoNativeMoonBridge.class, PluginHomeTest.NoTable.class},
        instrumentedPackages = {"com.limelight.nvstream.jni", "com.limelight.ui.PluginContext$Loader"})
public class PluginHomeTest extends HomeShellCase {
    private static final String[] LOOKS = {"almanac", "high-score", "ledger", "pebble", "showcase"};
    /** A cover screen, a foldable opened upright and sideways, a flip's small screen, two halves of a split and a tablet. */
    private static final String[] FLAT = {"w411dp-h960dp-port", "w750dp-h832dp-port", "w832dp-h750dp-land", "w379dp-h419dp-port",
            "w375dp-h832dp-port", "w750dp-h416dp-land", "w1280dp-h800dp-land"};

    /** The JVM has no resource tables made at run time: a look keeps Nightjar's colours here, and its own layout. */
    @Implements(className = "com.limelight.ui.PluginContext$Loader", isInAndroidSdk = false)
    public static final class NoTable {
        @Implementation protected static void install(Context context, JSONObject look, boolean controls) { }
    }

    @After public void ownLook() {
        PluginSession.choose(context, "own", "", "");
    }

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
                assertTrue(look + " " + size, button.isShown());
                int margin = com.limelight.ui.PageMetrics.of(home).marginPx();
                assertEquals(look + " " + size, root(home).getWidth() - margin, bounds(home, button).right - button.getPaddingEnd(), 1);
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
        for (String size : new String[] {"w832dp-h750dp-land", "w1280dp-h800dp-land", "w750dp-h832dp-port", "w411dp-h960dp-port"}) for (String look : new String[] {"own", "almanac", "high-score", "ledger", "pebble", "showcase"}) {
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
                    walk(home, android.view.KeyEvent.KEYCODE_DPAD_DOWN, 1, at, () -> root(home).findFocus() != play, null, stage);
                    // A grid has no row of its own to come back to: the game under Play is as near.
                    boolean grid = "pebble".equals(look);
                    if (!grid) assertEquals(at, name, root(home).findFocus().getContentDescription());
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
        for (String look : new String[] {"showcase", "almanac"}) for (String size : new String[] {"w411dp-h960dp-port", "w360dp-h780dp-port", "w750dp-h832dp-port", "w832dp-h750dp-land", "w1280dp-h800dp-land", "w379dp-h419dp-port", "w852dp-h393dp-land"}) for (boolean half : new boolean[] {false, true}) {
            if (half && !size.startsWith("w750")) continue;
            androidx.test.platform.app.InstrumentationRegistry.getInstrumentation().setInTouchMode(false);
            try (ActivityController<HomeShellTest.Home> controller = open(look, size)) {
                HomeShellTest.Home home = controller.get();
                int width = root(home).getWidth(), height = root(home).getHeight();
                if (half) fold(home, new Rect(0, height / 2 - 10, width, height / 2 + 10), false);
                String at = look + " " + size + (half ? " half open" : "");
                boolean turns = "showcase".equals(look);
                String first = title(home);
                int high = stage(home).getHeight();
                java.util.Set<String> names = new java.util.HashSet<>();
                assertTrue(at, firstCard(home).requestFocus());
                for (int n = 0; n < 5; n++) {
                    String before = title(home), name = named(root(home).findFocus());
                    shadowOf(Looper.getMainLooper()).idleFor(java.time.Duration.ofMillis(60));
                    assertEquals(at + " not at once", before, title(home));
                    shadowOf(Looper.getMainLooper()).idleFor(java.time.Duration.ofMillis(200));
                    lay(home);
                    assertEquals(at + " game " + n, turns ? name : first, title(home));
                    assertEquals(at + " as high with " + name, high, stage(home).getHeight());
                    names.add(name);
                    press(home, android.view.KeyEvent.KEYCODE_DPAD_RIGHT);
                }
                assertTrue(at + " " + names, names.size() >= 4);
                // A new read of the PCs, or the page after a turn of the screen, keeps the game.
                String now = title(home);
                showHosts(home, 14, NativeApiFixtures.nativeHost("tower", "Tower", true));
                lay(home);
                assertEquals(at + " after a new read", now, title(home));
            }
        }
    }

    /** A finger moves a shelf and no focus: the first whole game of it is the one the player is at. */
    @Test public void showcaseTurnsToTheShelfAFingerMoved() throws Exception {
        try (ActivityController<HomeShellTest.Home> controller = open("showcase", "w411dp-h960dp-port")) {
            HomeShellTest.Home home = controller.get();
            RecyclerView shelf = null;
            for (View row : shown(home, all(list(home), R.id.shelf_cards))) if (shelf == null) shelf = (RecyclerView) row;
            assertNotNull(shelf);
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
            View nearest = null;
            for (int i = 0; i < shelf.getChildCount(); i++) {
                View card = shelf.getChildAt(i);
                if (nearest == null || Math.abs(card.getLeft()) < Math.abs(nearest.getLeft())) nearest = card;
            }
            assertNotNull(nearest);
            assertEquals(named(nearest), title(home));
            assertFalse(first.equals(title(home)));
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
            try (ActivityController<HomeShellTest.Home> controller = open("pebble", "w411dp-h960dp-port")) {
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
                for (int i = 0; i < 2 && isIn(stage(home), root(home).findFocus()); i++) press(home, android.view.KeyEvent.KEYCODE_DPAD_DOWN);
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

    private static void press(HomeShellTest.Home home, int key) {
        // What no page takes for itself is the window's focus search, which has no window here.
        if (!home.dispatchKeyEvent(new android.view.KeyEvent(android.view.KeyEvent.ACTION_DOWN, key))) {
            int way = key == android.view.KeyEvent.KEYCODE_DPAD_DOWN ? View.FOCUS_DOWN : key == android.view.KeyEvent.KEYCODE_DPAD_UP ? View.FOCUS_UP
                    : key == android.view.KeyEvent.KEYCODE_DPAD_LEFT ? View.FOCUS_LEFT : View.FOCUS_RIGHT;
            View next = root(home).findFocus().focusSearch(way);
            if (next != null) next.requestFocus(way);
        }
        home.dispatchKeyEvent(new android.view.KeyEvent(android.view.KeyEvent.ACTION_UP, key));
        lay(home);
    }

    private static boolean isIn(View parent, View view) {
        for (View at = view; at != null; at = at.getParent() instanceof View ? (View) at.getParent() : null) if (at == parent) return true;
        return false;
    }

    @Test public void theTrialBarIsWholeAndLeavesPlayAloneAtEverySize() throws Exception {
        for (String size : FLAT) for (String look : LOOKS) {
            try (ActivityController<HomeShellTest.Home> controller = open(look, size)) {
                HomeShellTest.Home home = controller.get();
                PluginSession.choose(home, "try", "pebble".equals(look) ? "almanac" : "pebble", "");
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
        try (ActivityController<HomeShellTest.Home> controller = open("pebble", "w750dp-h832dp-port")) {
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
        try (ActivityController<? extends HomeShellTest.Home> controller = open("pebble", "w411dp-h960dp-port", Quiet.class)) {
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
        for (String look : new String[] {"almanac", "high-score", "pebble"}) for (String size : new String[] {"w853dp-h533dp-land", "w411dp-h960dp-port"}) {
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
        for (String look : new String[] {"almanac", "high-score", "pebble"}) {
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
        for (String look : new String[] {"almanac", "high-score", "ledger", "pebble", "showcase"}) {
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
        for (String look : new String[] {"almanac", "high-score", "ledger", "pebble", "showcase"}) {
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

    @SuppressWarnings("unchecked")
    private ActivityController<HomeShellTest.Home> open(String look, String size) throws Exception {
        return (ActivityController<HomeShellTest.Home>) open(look, size, HomeShellTest.Home.class);
    }

    private ActivityController<? extends HomeShellTest.Home> open(String look, String size, Class<? extends HomeShellTest.Home> page) throws Exception {
        // New qualifiers begin with letters of the usual size.
        float letters = RuntimeEnvironment.getFontScale();
        RuntimeEnvironment.setQualifiers(size + "-420dpi");
        RuntimeEnvironment.setFontScale(letters);
        boolean own = "own".equals(look);
        PluginSession.choose(context, own ? "own" : "use", own ? "" : look, "");
        assertEquals(own ? "" : look, PluginSession.id());
        ActivityController<? extends HomeShellTest.Home> controller = org.robolectric.Robolectric.buildActivity(page).setup().visible();
        ComputerDetails pc = NativeApiFixtures.nativeHost("tower", "Tower", true);
        showHosts(controller.get(), 14, pc);
        // Home places its list again when the games are there.
        ReflectionHelpers.<HomeChrome>getField(controller.get(), "chrome").onContent();
        lay(controller.get());
        return controller;
    }

    private static View root(HomeShellTest.Home home) {
        return home.getWindow().getDecorView();
    }

    private static void lay(HomeShellTest.Home home) {
        android.content.res.Configuration size = home.getResources().getConfiguration();
        float density = home.getResources().getDisplayMetrics().density;
        int width = Math.round(size.screenWidthDp * density), height = Math.round(size.screenHeightDp * density);
        for (int i = 0; i < 3; i++) {
            root(home).measure(View.MeasureSpec.makeMeasureSpec(width, View.MeasureSpec.EXACTLY), View.MeasureSpec.makeMeasureSpec(height, View.MeasureSpec.EXACTLY));
            root(home).layout(0, 0, width, height);
            shadowOf(Looper.getMainLooper()).idle();
        }
    }

    private static void fold(HomeShellTest.Home home, Rect hinge, boolean book) {
        Object layout = home.findViewById(android.R.id.content).getTag(R.id.adaptive_layout);
        Consumer<WindowLayoutInfo> listener = ReflectionHelpers.getField(layout, "listener");
        listener.accept(new WindowLayoutInfo(hinge == null ? Collections.emptyList() : Collections.singletonList(new FoldingFeature() {
            @Override public Rect getBounds() { return new Rect(hinge); }
            @Override public boolean isSeparating() { return true; }
            @Override public State getState() { return State.HALF_OPENED; }
            @Override public Orientation getOrientation() { return book ? Orientation.VERTICAL : Orientation.HORIZONTAL; }
            @Override public OcclusionType getOcclusionType() { return OcclusionType.NONE; }
        })));
        lay(home);
        assertEquals(hinge == null, ((GlassHost) home.findViewById(R.id.glass_host)).hinge() == null);
    }

    /** The stage Home shows now, in its own half or over the games. */
    private static View stage(HomeShellTest.Home home) {
        for (View play : all(root(home), R.id.hero_play)) if (play.isShown()) {
            View at = play;
            while (!(at instanceof GameStage)) at = (View) at.getParent();
            return at;
        }
        throw new AssertionError("no stage");
    }

    private static List<View> shown(HomeShellTest.Home home, List<View> views) {
        List<View> shown = new ArrayList<>();
        for (View view : views) if (view.isShown() && view.getGlobalVisibleRect(new Rect())) shown.add(view);
        return shown;
    }

    private static List<View> all(View in, int id) {
        List<View> found = new ArrayList<>();
        if (in.getId() == id) found.add(in);
        if (in instanceof ViewGroup) for (int i = 0; i < ((ViewGroup) in).getChildCount(); i++) found.addAll(all(((ViewGroup) in).getChildAt(i), id));
        return found;
    }

    private static Rect bounds(HomeShellTest.Home home, View view) {
        Rect at = new Rect(0, 0, view.getWidth(), view.getHeight());
        ((ViewGroup) root(home)).offsetDescendantRectToMyCoords(view, at);
        return at;
    }
}
