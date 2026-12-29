package com.limelight.console;

import static com.limelight.nativeapi.NativeApiFixtures.library;
import static com.limelight.nativeapi.NativeApiFixtures.nativeHost;
import static com.limelight.nativeapi.NativeApiFixtures.ok;
import static org.junit.Assert.assertEquals;
import static org.junit.Assert.assertFalse;
import static org.junit.Assert.assertNotNull;
import static org.junit.Assert.assertTrue;

import android.app.Application;
import android.content.Context;
import android.content.SharedPreferences;
import android.os.Build;
import android.preference.PreferenceManager;
import android.view.View;

import androidx.recyclerview.widget.RecyclerView;

import com.limelight.R;
import com.limelight.nativeapi.NativeApiFixtures;
import com.limelight.nvstream.http.ComputerDetails;
import com.limelight.preferences.GlPreferences;
import com.limelight.ui.Springs;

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
import org.robolectric.shadows.ShadowLooper;
import org.robolectric.util.ReflectionHelpers;

import java.io.File;
import java.util.ArrayList;
import java.util.Collections;
import java.util.HashSet;
import java.util.List;
import java.util.concurrent.TimeUnit;

/**
 * nightjar#7 on an Android TV, Home's grid and list views: where a focused card comes to rest. The list's tall foot
 * padding left the platform's scroll a padded view only a sliver high, so every focused card rested with its top on the
 * list's clipped and faded edge, its ring cut and its section's title gone.
 */
@RunWith(RobolectricTestRunner.class)
@Config(sdk = 29, application = Application.class, qualifiers = "w960dp-h540dp-land-television-xhdpi")
public class HomeTvGridFocusTest {
    @Rule public TemporaryFolder temporary = new TemporaryFolder();

    private Context context;
    private SharedPreferences prefs;

    @Before
    public void setUp() throws Exception {
        context = RuntimeEnvironment.getApplication();
        prefs = PreferenceManager.getDefaultSharedPreferences(context);
        prefs.edit().clear().commit();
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
        RuntimeEnvironment.setFontScale(1f);
        prefs.edit().clear().commit();
    }

    /** Three apps on Steam and thirty Epic games: the Epic part comes first, as the larger one. */
    private static HomeModel model(ConsoleRig rig) throws Exception {
        return model(rig, 0);
    }

    /** The same with {@code later} more games whose titles sort last. */
    private static HomeModel model(ConsoleRig rig, int later) throws Exception {
        List<String> games = new ArrayList<>();
        for (int i = 0; i < later; i++) games.add(HomeLibraryRowsTest.game(100 + i, "Zz " + i, "epic", true, null));
        games.add(HomeLibraryRowsTest.game(1, "Desktop", "steam", true, null));
        games.add(HomeLibraryRowsTest.game(2, "Playnite", "steam", true, null));
        games.add(HomeLibraryRowsTest.game(3, "Steam Big Picture", "steam", true, null));
        for (int i = 0; i < 30; i++) games.add(HomeLibraryRowsTest.game(10 + i, "Game " + i, "epic", true, null));
        return model(rig, games);
    }

    /** Five games on each of six stores: as rows, more of them than a screen holds. */
    private static HomeModel stores(ConsoleRig rig) throws Exception {
        String[] stores = {"steam", "epic", "gog", "xbox", "ubisoft", "ea"};
        List<String> games = new ArrayList<>();
        for (int i = 0; i < 30; i++) games.add(HomeLibraryRowsTest.game(10 + i, "Game " + i, stores[i % stores.length], true, null));
        return model(rig, games);
    }

    private static HomeModel model(ConsoleRig rig, List<String> games) throws Exception {
        rig.transport.reply("tower", "capabilities", ok("{\"api_version\":1,\"features\":[\"library\"],"
                + "\"permissions\":{\"list\":true,\"view\":true,\"launch\":true}}"));
        rig.transport.reply("tower", "library", ok(library("t", games.toArray(new String[0]))));
        rig.transport.reply("tower", "session", ok(NativeApiFixtures.IDLE));
        List<ComputerDetails> hosts = Collections.singletonList(nativeHost("tower", "Tower", true));
        return HomeModel.of(rig.repository.refresh(hosts), new HashSet<>(Collections.singletonList("tower")));
    }

    /** Home on a 1080p TV showing the model, after its own first loads have settled. */
    private static HomeShellTest.Home open(ActivityController<HomeShellTest.Home> controller, HomeModel model) {
        HomeShellTest.Home home = controller.get();
        // With a PC service Home waits for its PCs; without one it hides the list behind its error after a while.
        ReflectionHelpers.setField(ReflectionHelpers.getField(home, "feed"), "binder",
                HomeShellCase.binder(new ArrayList<>(), new ArrayList<>()));
        // Past the settle and the wait for the PCs, so Home's own reload does not replace the model below.
        ShadowLooper.idleMainLooper(12, TimeUnit.SECONDS);
        ConsoleHomeListAdapter adapter = ReflectionHelpers.getField(home, "adapter");
        if (adapter != null) adapter.submit(model, home.view().group);
        else ReflectionHelpers.<ConsoleHomeAdapter>getField(home, "shelves").submit(model);
        layOut(home);
        ShadowLooper.idleMainLooper(600, TimeUnit.MILLISECONDS);
        layOut(home);
        // As after the first key: these tests move the focus themselves, and the page no longer places its start on the stage's Play.
        ReflectionHelpers.setField(home, "atStart", false);
        ReflectionHelpers.setField(home, "focusPending", false);
        return home;
    }

    /** The whole window at the screen's size. */
    private static void layOut(HomeShellTest.Home home) {
        View root = home.getWindow().getDecorView();
        android.util.DisplayMetrics screen = home.getResources().getDisplayMetrics();
        root.measure(View.MeasureSpec.makeMeasureSpec(screen.widthPixels, View.MeasureSpec.EXACTLY),
                View.MeasureSpec.makeMeasureSpec(screen.heightPixels, View.MeasureSpec.EXACTLY));
        root.layout(0, 0, screen.widthPixels, screen.heightPixels);
    }

    /** A TV's list ends over the keys' names: what stands lower is cut there. */
    private static void assertRingOverFoot(RecyclerView list, View card) {
        float foot = card.getTop() + card.getHeight() + card.getTop() - ringTop(card);
        assertTrue("the ring's foot at " + foot + " in a list cut at " + list.getClipBounds().bottom, foot <= list.getClipBounds().bottom);
        for (int i = 0; i < list.getChildCount(); i++) {
            View other = list.getChildAt(i);
            if (other.getTop() > card.getTop()) assertTrue("the next row at " + other.getTop() + " covers the ring's foot at " + foot, other.getTop() >= foot);
        }
    }

    /** As a key does: the window's focus search and the move, then the scroll it starts runs to its end. */
    private static View press(RecyclerView list, int direction) {
        View next = list.getRootView().findFocus().focusSearch(direction);
        if (next != null) next.requestFocus(direction);
        ShadowLooper.idleMainLooper(600, TimeUnit.MILLISECONDS);
        return next;
    }

    private static View laidOut(RecyclerView list, int position) {
        RecyclerView.ViewHolder holder = list.findViewHolderForAdapterPosition(position);
        return holder == null ? null : holder.itemView;
    }

    /** The top of the focus ring a lifted poster draws, in the list's coordinates. */
    private static float ringTop(View card) {
        Springs.finish(card);
        View frame = card.findViewById(R.id.console_cover_frame);
        android.content.res.Resources res = card.getResources();
        int ring = res.getDimensionPixelSize(R.dimen.glass_ring_gap) + res.getDimensionPixelSize(R.dimen.glass_ring_width);
        float pivot = card.getPivotY();
        return card.getTop() + pivot + (frame.getTop() - ring - pivot) * card.getScaleY();
    }

    @Test
    public void aFocusedPosterRestsWithItsRingInsideTheListAndItsTitleAboveTheFirstRow() throws Exception {
        restsWhole("medium");
    }

    /** Large covers had more height than the space under the stage: foot, ring or title was cut. */
    @Test
    public void soDoesALargeOneUnderTheLowerStage() throws Exception {
        restsWhole("large");
    }

    /** With larger type "Large" was as small as "Medium". Now the stage's words take the heading's place, never half of its line. */
    @Test
    public void withLargerTypeLargeStaysLargeAndTheHeadingGivesWayWhole() throws Exception {
        for (float type : new float[] {1.15f, 1.3f, 1.5f}) {
            int medium = coverUnder(type, "medium"), large = coverUnder(type, "large");
            assertTrue("at " + type + " a large cover is " + large + " high, a medium one " + medium, large > medium * 1.1f);
        }
    }

    /** The height of the first cover with the keys on it, which must stand whole under the stage. */
    private int coverUnder(float type, String size) throws Exception {
        RuntimeEnvironment.setFontScale(type);
        prefs.edit().putString(HomeView.KEY_LAYOUT, "grid").putString(HomeView.KEY_GROUP, "store").putString(HomeView.KEY_SIZE, size).commit();
        ActivityController<HomeShellTest.Home> controller = Robolectric.buildActivity(HomeShellTest.Home.class).setup().visible();
        ConsoleRig rig = new ConsoleRig(temporary.newFolder());
        try {
            HomeShellTest.Home home = open(controller, model(rig));
            ConsoleHomeListAdapter adapter = ReflectionHelpers.getField(home, "adapter");
            RecyclerView list = home.findViewById(R.id.console_list);
            View first = laidOut(list, adapter.firstCard());
            assertTrue(first.requestFocus());
            ShadowLooper.idleMainLooper(600, TimeUnit.MILLISECONDS);
            String where = size + " at " + type + ": ";
            assertTrue(where + "the ring's top at " + ringTop(first), ringTop(first) >= 0);
            assertRingOverFoot(list, first);
            View heading = laidOut(list, 0);
            assertNotNull(where + "the heading is laid out", heading);
            android.graphics.Rect title = new android.graphics.Rect();
            list.offsetDescendantRectToMyCoords(heading.findViewById(R.id.section_title), title);
            int words = title.top;
            float gone = HomeChrome.HEADING_FADE_DP * home.getResources().getDisplayMetrics().density;
            assertEquals(where + "the heading's words start at " + words, words >= -gone / 2 ? 1f : HomeChrome.HEADING_GONE, heading.getAlpha(), .0001f);
            return first.getHeight();
        } finally {
            rig.close();
            controller.pause().stop().destroy();
        }
    }

    private void restsWhole(String size) throws Exception {
        prefs.edit().putString(HomeView.KEY_LAYOUT, "grid").putString(HomeView.KEY_GROUP, "store").putString(HomeView.KEY_SIZE, size).commit();
        ActivityController<HomeShellTest.Home> controller = Robolectric.buildActivity(HomeShellTest.Home.class).setup().visible();
        ConsoleRig rig = new ConsoleRig(temporary.newFolder());
        try {
            HomeShellTest.Home home = open(controller, model(rig));
            ConsoleHomeListAdapter adapter = ReflectionHelpers.getField(home, "adapter");
            RecyclerView list = home.findViewById(R.id.console_list);
            int fade = list.getVerticalFadingEdgeLength();
            assertTrue("the list fades at its top", list.isVerticalFadingEdgeEnabled() && fade > 0);

            View first = laidOut(list, adapter.firstCard());
            assertTrue(first.requestFocus());
            ShadowLooper.idleMainLooper(600, TimeUnit.MILLISECONDS);
            View title = laidOut(list, 0);
            assertNotNull("the first card keeps its section's title on screen", title);
            assertEquals("the title starts the list", list.getPaddingTop(), title.getTop());
            assertTrue("the lifted card's ring stays inside the list", ringTop(first) >= 0);
            assertRingOverFoot(list, first);

            for (int row = 2; row <= 4; row++) {
                View card = press(list, View.FOCUS_DOWN);
                assertNotNull(card);
                assertTrue("row " + row + ": the ring stands below the list's clipped, faded edge (ring at " + ringTop(card)
                        + ", fade " + fade + ")", ringTop(card) >= fade);
                assertTrue("and the card is on screen", card.getBottom() <= list.getHeight());
                assertRingOverFoot(list, card);
            }
            for (int row = 0; row < 3; row++) press(list, View.FOCUS_UP);
            assertEquals(adapter.firstCard(), list.getChildAdapterPosition(list.getFocusedChild()));
            title = laidOut(list, 0);
            assertNotNull("back on the first row, its title comes back although it had left the list", title);
            assertEquals(list.getPaddingTop(), title.getTop());
            // To the last row, where the list has no more to scroll.
            for (int row = 0; row < 12; row++) {
                View card = press(list, View.FOCUS_DOWN);
                if (card == null || list.findContainingItemView(card) == null) break;
                assertRingOverFoot(list, card);
            }
            assertFalse("the end of the list", list.canScrollVertically(1));
        } finally {
            rig.close();
            controller.pause().stop().destroy();
        }
    }

    /** Back far down the games goes to their top and to Games in the bar; the next one leaves. */
    @Test
    public void backGoesToTheTopBeforeItLeaves() throws Exception {
        for (String layout : new String[] {"rows", "grid", "list"}) {
            prefs.edit().putString(HomeView.KEY_LAYOUT, layout).putString(HomeView.KEY_GROUP, "store").commit();
            ActivityController<HomeShellTest.Home> controller = Robolectric.buildActivity(HomeShellTest.Home.class).setup().visible();
            ConsoleRig rig = new ConsoleRig(temporary.newFolder());
            try {
                HomeShellTest.Home home = open(controller, layout.equals("rows") ? stores(rig) : model(rig));
                RecyclerView list = home.findViewById(R.id.console_list);
                ConsoleHomeListAdapter adapter = ReflectionHelpers.getField(home, "adapter");
                ConsoleHomeAdapter shelves = ReflectionHelpers.getField(home, "shelves");
                View first = layout.equals("rows") ? shelves.cardView(list, shelves.firstCard()) : laidOut(list, adapter.firstCard());
                assertTrue(first.requestFocus());
                for (int row = 0; row < 6; row++) press(list, View.FOCUS_DOWN);
                assertTrue(layout + " has scrolled", list.canScrollVertically(-1));
                home.getOnBackPressedDispatcher().onBackPressed();
                ShadowLooper.idleMainLooper(3, TimeUnit.SECONDS);
                assertFalse(layout + ": the first press stays", home.isFinishing());
                assertFalse(layout + " is at its top", list.canScrollVertically(-1));
                assertTrue(layout + ": Games has the focus", home.findViewById(R.id.shell_home).isFocused());
                home.getOnBackPressedDispatcher().onBackPressed();
                assertTrue(layout + ": the second one leaves", home.isFinishing());
            } finally {
                rig.close();
                controller.pause().stop().destroy();
            }
        }
    }

    /**
     * The reporter's Home: Desktop and Playnite to continue, the library as List lines. Down from Desktop and back Up went
     * to Playnite, the poster nearest the middle of a line as wide as the screen.
     */
    @Test
    public void upFromTheLineDownLandedOnGoesBackToTheCardItCameFrom() throws Exception {
        prefs.edit().putString(HomeView.KEY_LAYOUT, "list").putString(HomeView.KEY_GROUP, "none").commit();
        ActivityController<HomeShellTest.Home> controller = Robolectric.buildActivity(HomeShellTest.Home.class).setup().visible();
        ConsoleRig rig = new ConsoleRig(temporary.newFolder());
        try {
            rig.recents.add(new com.limelight.nativeapi.RecentsStore.Recent("tower", "Tower", 1, "Desktop", 20));
            rig.recents.add(new com.limelight.nativeapi.RecentsStore.Recent("tower", "Tower", 2, "Playnite", 10));
            HomeShellTest.Home home = open(controller, model(rig));
            ConsoleHomeListAdapter adapter = ReflectionHelpers.getField(home, "adapter");
            RecyclerView list = home.findViewById(R.id.console_list);
            int desktop = adapter.firstCard();
            assertEquals("continue:tower:1", adapter.keyAt(desktop));
            assertEquals("continue:tower:2", adapter.keyAt(desktop + 1));
            assertEquals(ConsoleHomeListAdapter.LIST_GAME, adapter.viewTypeAt(desktop + 3));

            assertTrue(laidOut(list, desktop).requestFocus());
            ShadowLooper.idleMainLooper(600, TimeUnit.MILLISECONDS);
            View line = press(list, View.FOCUS_DOWN);
            assertEquals("Down goes to the first line", desktop + 3, list.getChildAdapterPosition(line));
            assertEquals("a line is as wide as the list", list.getWidth() - list.getPaddingLeft() - list.getPaddingRight(), line.getWidth());
            assertTrue("and lower than a poster: " + line.getHeight(), line.getHeight() < laidOut(list, desktop).getHeight() / 2 + 1);
            View back = press(list, View.FOCUS_UP);
            assertEquals("Up goes back to Desktop, not to Playnite", desktop, list.getChildAdapterPosition(back));

            // From Playnite the same way back leads to Playnite.
            assertEquals(desktop + 1, list.getChildAdapterPosition(press(list, View.FOCUS_RIGHT)));
            press(list, View.FOCUS_DOWN);
            assertEquals(desktop + 1, list.getChildAdapterPosition(press(list, View.FOCUS_UP)));

            // A line reached otherwise than by Down from a card keeps the platform's search.
            press(list, View.FOCUS_DOWN);
            press(list, View.FOCUS_DOWN);
            View up = press(list, View.FOCUS_UP);
            assertEquals("Up from the second line is the first line", desktop + 3, list.getChildAdapterPosition(up));
            press(list, View.FOCUS_UP);
            assertTrue("and from the first line, a card of the row above",
                    list.getChildAdapterPosition(list.getFocusedChild()) == desktop
                            || list.getChildAdapterPosition(list.getFocusedChild()) == desktop + 1);
        } finally {
            rig.close();
            controller.pause().stop().destroy();
        }
    }

    /**
     * A phone's grid, its tabs at the foot. A Down search that moves nothing (Home's own probes ask where a press would
     * go) left its state behind; focus that then came in from the tabs after a refresh was taken for that Down's landing,
     * and Up from it went back to the card the probe started on instead of the card above.
     */
    @Test
    @Config(qualifiers = "w400dp-h800dp-port-xhdpi")
    public void onAPhoneUpFromTheTabsAfterARefreshThenUpAgainGoesToTheCardAbove() throws Exception {
        prefs.edit().putString(HomeView.KEY_LAYOUT, "grid").putString(HomeView.KEY_GROUP, "none").commit();
        ActivityController<HomeShellTest.Home> controller = Robolectric.buildActivity(HomeShellTest.Home.class).setup().visible();
        ConsoleRig rig = new ConsoleRig(temporary.newFolder());
        try {
            HomeShellTest.Home home = open(controller, model(rig));
            ConsoleHomeListAdapter adapter = ReflectionHelpers.getField(home, "adapter");
            RecyclerView list = home.findViewById(R.id.console_list);
            int columns = ((androidx.recyclerview.widget.GridLayoutManager) list.getLayoutManager()).getSpanCount();
            View tabs = home.findViewById(R.id.shell_bar);
            int first = adapter.firstCard();
            View start = laidOut(list, first);
            assertTrue(start.requestFocus());
            ShadowLooper.idleMainLooper(600, TimeUnit.MILLISECONDS);
            String probed = adapter.keyAt(first);
            // Where would Down go? Asked, not pressed.
            assertNotNull(start.focusSearch(View.FOCUS_DOWN));
            assertTrue(start.isFocused());
            // Over to the tabs, and the library refreshes.
            View tab = null;
            View items = home.findViewById(R.id.shell_bar_items);
            for (int i = 0; i < ((android.view.ViewGroup) items).getChildCount(); i++) {
                View child = ((android.view.ViewGroup) items).getChildAt(i);
                if (child.isFocusable() && child.getVisibility() == View.VISIBLE) {
                    tab = child;
                    break;
                }
            }
            // Home itself saw no PC in this rig and shows its empty panel's button, which a model handed in skips.
            home.findViewById(R.id.console_empty).setVisibility(View.GONE);
            assertTrue(tab.requestFocus());
            adapter.submit(model(rig, 2 * columns), home.view().group);
            layOut(home);
            ShadowLooper.idleMainLooper(600, TimeUnit.MILLISECONDS);
            layOut(home);

            // Up from the tabs: the window's search lands on a card of the list's lowest rows (here the fourth row's
            // first card); this harness's window search does not reach the list from the foot bar, so the landing is
            // made as the window makes it.
            int entry = first + 3 * columns;
            // The stage has the first screen: the row the search lands on is scrolled in, as it is for a person coming from the tabs.
            list.scrollToPosition(entry);
            layOut(home);
            ShadowLooper.idleMainLooper(600, TimeUnit.MILLISECONDS);
            View in = laidOut(list, entry);
            assertNotNull("the fourth row is on screen", in);
            assertTrue(in.requestFocus(View.FOCUS_UP));
            ShadowLooper.idleMainLooper(600, TimeUnit.MILLISECONDS);
            assertTrue("Up from the tabs comes back into the list", list.hasFocus() && !isInside(tabs, list.findFocus()));
            int at = list.getChildAdapterPosition(list.getFocusedChild());
            assertTrue("the fixture enters at least two rows below the probed card, at " + at,
                    at - columns > adapter.positionOfKey(probed));
            press(list, View.FOCUS_UP);
            int now = list.getChildAdapterPosition(list.getFocusedChild());
            assertEquals("Up goes to the card above " + adapter.keyAt(at) + ", not back to " + probed + " (got "
                    + adapter.keyAt(now) + ")", at - columns, now);
        } finally {
            rig.close();
            controller.pause().stop().destroy();
        }
    }

    private static boolean isInside(View parent, View view) {
        for (View at = view; at != null; at = at.getParent() instanceof View ? (View) at.getParent() : null) {
            if (at == parent) return true;
        }
        return false;
    }
}
