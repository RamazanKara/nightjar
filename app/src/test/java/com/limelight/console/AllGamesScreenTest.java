package com.limelight.console;

import static com.limelight.console.HomeLibraryRowsTest.game;
import static com.limelight.nativeapi.NativeApiFixtures.library;
import static com.limelight.nativeapi.NativeApiFixtures.nativeHost;
import static com.limelight.nativeapi.NativeApiFixtures.ok;
import static org.junit.Assert.assertEquals;
import static org.junit.Assert.assertFalse;
import static org.junit.Assert.assertNotEquals;
import static org.junit.Assert.assertNotNull;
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
import android.os.Looper;
import android.preference.PreferenceManager;
import android.view.View;
import android.view.ViewGroup;
import android.widget.TextView;

import androidx.recyclerview.widget.RecyclerView;

import com.limelight.PcViewLifecycleTest;
import com.limelight.R;
import com.limelight.computers.ComputerManagerListener;
import com.limelight.computers.ComputerManagerService;
import com.limelight.nativeapi.ConsoleRepository;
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
import org.robolectric.util.ReflectionHelpers;

import java.time.Duration;
import java.util.ArrayList;
import java.util.List;
import java.util.concurrent.AbstractExecutorService;
import java.util.concurrent.TimeUnit;

/** The All games screen on a TV: the head over the grid, a filter that empties, focus across a refresh, Home. */
@RunWith(RobolectricTestRunner.class)
@Config(sdk = 28, application = Application.class, qualifiers = "w960dp-h540dp-television-xhdpi",
        shadows = PcViewLifecycleTest.NoNativeMoonBridge.class, instrumentedPackages = "com.limelight.nvstream.jni")
public class AllGamesScreenTest {
    @Rule public TemporaryFolder temporary = new TemporaryFolder();

    /** The repository the screen reads; the test scripts its host. */
    static ConsoleRepository repository;

    /** All games without the computer manager service, over the test's repository. */
    public static class Grid extends AllGamesActivity {
        @Override public boolean bindService(Intent intent, ServiceConnection connection, int flags) {
            return false;
        }

        @Override protected ConsoleRepository createRepository(String uniqueId) {
            return repository;
        }
    }

    /** Runs the screen's loads on the calling thread, so a test sees each one finished. */
    private static final class Direct extends AbstractExecutorService {
        private boolean shut;
        @Override public void shutdown() { shut = true; }
        @Override public List<Runnable> shutdownNow() { shut = true; return new ArrayList<>(); }
        @Override public boolean isShutdown() { return shut; }
        @Override public boolean isTerminated() { return shut; }
        @Override public boolean awaitTermination(long timeout, TimeUnit unit) { return true; }
        @Override public void execute(Runnable command) { command.run(); }
    }

    private Context context;
    private ConsoleRig rig;
    private final ComputerDetails tower = nativeHost("tower", "Tower", true);
    private ActivityController<Grid> controller;

    @Before
    public void setUp() throws Exception {
        context = RuntimeEnvironment.getApplication();
        PreferenceManager.getDefaultSharedPreferences(context).edit().clear().commit();
        GlPreferences gl = GlPreferences.readPreferences(context);
        gl.savedFingerprint = Build.FINGERPRINT;
        gl.glRenderer = "Test renderer";
        gl.writePreferences();
        rig = new ConsoleRig(temporary.newFolder());
        repository = rig.repository;
        rig.transport.reply("tower", "capabilities", ok("{\"api_version\":1,\"features\":[\"library\"],"
                + "\"permissions\":{\"list\":true,\"view\":true,\"launch\":true}}"));
        rig.transport.reply("tower", "session", ok(NativeApiFixtures.IDLE));
    }

    @After
    public void tearDown() {
        if (controller != null) controller.pause().stop().destroy();
        rig.close();
        repository = null;
        PreferenceManager.getDefaultSharedPreferences(context).edit().clear().commit();
    }

    private void tower(String... games) {
        rig.transport.reply("tower", "library", ok(library("t", games)));
    }

    private static final String DOOM = game(1, "Doom", "steam", true, null);
    private static final String HADES = game(2, "Hades", "epic", true, null);
    private static final String PORTAL = game(3, "Portal", "steam", true, null);

    private Grid open(String filter) {
        return open(filter, null);
    }

    private Grid open(String filter, android.os.Bundle state) {
        Intent intent = new Intent(context, Grid.class);
        if (filter != null) intent.putExtra(AllGamesActivity.EXTRA_FILTER, filter);
        controller = Robolectric.buildActivity(Grid.class, intent).create(state);
        Grid grid = controller.get();
        ReflectionHelpers.setField(grid, "worker", new Direct());
        HostFeed feed = ReflectionHelpers.getField(grid, "feed");
        ReflectionHelpers.setField(feed, "binder", binder());
        feed.update(tower);
        controller.start().resume().visible();
        settle();
        return grid;
    }

    private ComputerManagerService.ComputerManagerBinder binder() {
        return new ComputerManagerService().new ComputerManagerBinder() {
            @Override public boolean isPersistent() { return false; }
            @Override public void startPolling(ComputerManagerListener listener) { }
            @Override public void stopPolling() { }
            @Override public void invalidateStateForComputer(String uuid) { }
            @Override public String getUniqueId() { return "unique"; }
            @Override public ComputerDetails getComputer(String uuid) { return "tower".equals(uuid) ? tower : null; }
            @Override public void waitForPollingStopped() { }
        };
    }

    /** Past the reload's debounce, then the layout and the focus it posts. */
    private static void settle() {
        shadowOf(Looper.getMainLooper()).idleFor(Duration.ofMillis(300));
        shadowOf(Looper.getMainLooper()).idle();
    }

    /** Leaving and coming back reads the host again. */
    private void refresh() {
        controller.pause().resume();
        settle();
    }

    private static RecyclerView list(Grid grid) {
        return grid.findViewById(R.id.all_games_grid);
    }

    @Test
    @Config(shadows = {PcViewLifecycleTest.NoNativeMoonBridge.class, GameShortcutTest.Launcher.class})
    public void allGamesChecksTheCurrentPcWhenCreateShortcutIsPressed() {
        tower(PORTAL);
        Grid grid = open(null);
        HostFeed feed = ReflectionHelpers.getField(grid, "feed");
        GameShortcutTest.checkOpenMenu(grid, feed, tower,
                () -> assertTrue(list(grid).getChildAt(0).performLongClick()), "Portal", 3);
    }

    private static String focusedTitle(Grid grid) {
        RecyclerView list = list(grid);
        View focused = list.getFocusedChild();
        assertNotNull("a card has focus", focused);
        ShelfAdapter adapter = (ShelfAdapter) list.getAdapter();
        return adapter.item(list.getChildAdapterPosition(focused)).game.title;
    }

    /** The filter's drop-down, opened, and the row in it for {@code key}. */
    private static View option(Grid grid, String key) {
        grid.findViewById(R.id.all_games_platform_trigger).performClick();
        shadowOf(Looper.getMainLooper()).idle();
        View overlay = grid.findViewById(R.id.glass_filter_popover_overlay);
        assertNotNull("the drop-down is open", overlay);
        View row = overlay.findViewWithTag(key);
        assertNotNull("a row for " + key, row);
        return row;
    }

    private static String text(Grid grid, int id) {
        return ((android.widget.TextView) grid.findViewById(id)).getText().toString();
    }

    private static int[] at(View view) {
        int[] at = new int[2];
        view.getLocationInWindow(at);
        return at;
    }

    private static boolean isInside(View parent, View child) {
        for (View v = child; v != null; v = v.getParent() instanceof View ? (View) v.getParent() : null) {
            if (v == parent) return true;
        }
        return false;
    }

    @Test
    public void aNewWindowKeepsThePagesOwnFiltersAndSort() {
        tower(DOOM, HADES);
        Grid grid = open(null);
        AllGamesFactFilter facts = ReflectionHelpers.getField(grid, "factFilter");
        facts.selectGenre("Adventure");
        facts.selectLength("medium");
        HomeView picked = HomeView.defaults(true).with(HomeView.Sort.TITLE).with(HomeView.Order.DESCENDING);
        ReflectionHelpers.setField(grid, "unaddedSortOverride", picked);
        android.os.Bundle state = new android.os.Bundle();
        controller.saveInstanceState(state).pause().stop().destroy();

        Grid restored = open(null, state);
        AllGamesFactFilter again = ReflectionHelpers.getField(restored, "factFilter");
        assertEquals("Adventure", again.genreTriggerLabel());
        assertEquals(restored.getString(R.string.game_info_length_medium), again.lengthTriggerLabel());
        HomeView order = ReflectionHelpers.getField(restored, "unaddedSortOverride");
        assertNotNull(order);
        assertEquals(picked.sort, order.sort);
        assertEquals(picked.order, order.order);
    }

    /** Folded, opened, turned or split, Android makes the page anew: it has its games before any PC has answered again. */
    @Test
    public void aPageMadeAnewHasItsGamesAndTheirPlaceFromTheFirstFrame() {
        tower(DOOM, HADES, PORTAL);
        Grid grid = open(null);
        HomeShellTest.focusAfter(grid, list(grid).getFocusedChild(), View.FOCUS_RIGHT).requestFocus();
        settle();
        assertEquals("Hades", focusedTitle(grid));
        controller.recreate();
        Grid next = controller.get();
        assertNotSame(grid, next);
        assertNull("no PC service has answered", ReflectionHelpers.<HostFeed>getField(next, "feed").binder());
        settle();
        assertEquals(3, list(next).getAdapter().getItemCount());
        assertEquals("Hades", focusedTitle(next));
        assertNull("used once", KeptHome.of(next).take(KeptHome.Library.class));
    }

    @Test
    public void onATelevisionTheHeadStandsStillAndNamesTheGameTheKeysAreOn() {
        tower(DOOM, HADES, PORTAL);
        Grid grid = open(null);
        View rows = list(grid);
        assertTrue("rows fade out under the head instead of a hard crop", rows.isVerticalFadingEdgeEnabled());
        // On the real TV the bottom fade ended at the bottom padding's edge, a hard line with bright rows below it.
        assertTrue("rows fade at the top only", rows instanceof TopFadeRecyclerView);
        assertEquals(0f, ReflectionHelpers.<Float>callInstanceMethod(rows, "getBottomFadingEdgeStrength"), 0f);
        assertEquals(View.VISIBLE, grid.findViewById(R.id.page_name).getVisibility());
        assertEquals("Doom", text(grid, R.id.page_name));
        // Over the name what the covers do not say: its store, whether it runs or is missing, an update, and its PC.
        String about = text(grid, R.id.page_title);
        assertEquals(ShelfAdapter.CardHolder.metaOf(grid, ((ShelfAdapter) list(grid).getAdapter()).item(0).game), about);
        assertTrue(about, about.startsWith("Steam · ") && about.contains("Tower"));
        assertEquals("the game's line has no number after it", "", text(grid, R.id.page_count));
        assertEquals("a screen reader still hears the page's name", grid.getString(R.string.console_all_games_title),
                String.valueOf(grid.findViewById(R.id.page_title).getContentDescription()));
        View next = HomeShellTest.focusAfter(grid, list(grid).getFocusedChild(), View.FOCUS_RIGHT);
        next.requestFocus();
        settle();
        assertEquals("Hades", text(grid, R.id.page_name));
        assertTrue(text(grid, R.id.page_title), text(grid, R.id.page_title).startsWith("Epic"));
        View head = grid.findViewById(R.id.all_games_header);
        assertTrue("the first row is under the head",
                at(list(grid).getFocusedChild())[1] >= at(head)[1] + head.getHeight());
    }

    /** Covers without names say as little during a search: the head goes on under the field, without the filters. */
    @Test
    public void onATelevisionASearchStillNamesTheGameTheKeysAreOn() {
        tower(DOOM, HADES, PORTAL);
        Grid grid = open(null);
        assertNotNull(list(grid).getFocusedChild());
        grid.findViewById(R.id.home_search).performClick();
        ((android.widget.EditText) grid.findViewById(R.id.home_search_field)).setText("por");
        settle();
        View head = grid.findViewById(R.id.all_games_header), bar = grid.findViewById(R.id.home_search_bar);
        View filters = grid.findViewById(R.id.all_games_dropdown_scroll);
        assertEquals(View.VISIBLE, head.getVisibility());
        assertEquals("no filters under a search", View.GONE, filters.getVisibility());
        View card = list(grid).getChildAt(0);
        card.requestFocus();
        settle();
        assertEquals("Portal", text(grid, R.id.page_name));
        assertTrue(text(grid, R.id.page_title), text(grid, R.id.page_title).startsWith("Steam"));
        assertTrue("the head is under the field", at(head)[1] >= at(bar)[1] + bar.getHeight());
        assertTrue("and the covers under the head", at(list(grid).getChildAt(0))[1] >= at(head)[1] + head.getHeight());
        View up = card.focusSearch(View.FOCUS_UP);
        assertTrue("Up goes back to the field", up != null && isInside(bar, up));

        grid.getOnBackPressedDispatcher().onBackPressed();
        settle();
        assertEquals(View.VISIBLE, filters.getVisibility());
        assertEquals(View.VISIBLE, head.getVisibility());
    }

    /** The cover that has the keys can say its name while the page is being laid out: the number stays beside the title. */
    @Test
    public void theCountStandsOnTheTitlesLineWhenTheNameComesDuringALayout() {
        tower(DOOM, HADES, PORTAL);
        Grid grid = open(null);
        com.limelight.ui.PageHead head = grid.findViewById(R.id.all_games_header);
        TextView title = grid.findViewById(R.id.page_title), count = grid.findViewById(R.id.page_count);
        for (boolean named : new boolean[] {false, true, false, true}) {
            View.OnLayoutChangeListener during = (v, l, t, r, b, ol, ot, or, ob) -> head.setNamed(named);
            head.addOnLayoutChangeListener(during);
            head.requestLayout();
            settle();
            head.removeOnLayoutChangeListener(during);
            assertEquals(named, grid.findViewById(R.id.page_name).getVisibility() == View.VISIBLE);
            assertTrue(count.getBaseline() > 0);
            assertEquals("one line, named " + named, title.getTop() + title.getBaseline(), count.getTop() + count.getBaseline());
        }
    }

    /** Walking down and back up, the row in focus stands whole between the head and the keys' line. */
    @Test
    public void onATelevisionTheRowInFocusStandsWholeUnderTheHead() {
        String[] games = new String[40];
        for (int i = 0; i < games.length; i++) games[i] = game(i + 1, "Game " + (i + 1), "steam", true, null);
        tower(games);
        Grid grid = open(null);
        RecyclerView list = list(grid);
        View head = grid.findViewById(R.id.all_games_header), hints = grid.findViewById(R.id.all_games_hints);
        View cover = list.getFocusedChild().findViewById(R.id.console_cover_frame);
        assertEquals("a cover is 2:3", cover.getWidth() * 3 / 2, cover.getHeight(), 2);
        boolean scrolled = false;
        for (int direction : new int[] {View.FOCUS_DOWN, View.FOCUS_RIGHT, View.FOCUS_UP}) {
            for (int step = 0; step < (direction == View.FOCUS_RIGHT ? 3 : 4); step++) {
                View next = HomeShellTest.focusAfter(grid, list.getFocusedChild(), direction);
                assertNotNull("step " + step, next);
                assertTrue(isInside(list, next));
                next.requestFocus();
                shadowOf(Looper.getMainLooper()).idleFor(Duration.ofSeconds(1));
                HomeShellTest.focusAfter(grid, list.getFocusedChild(), direction);
                scrolled |= list.computeVerticalScrollOffset() > 0;
                View card = list.getFocusedChild();
                String where = direction + " step " + step + ": card " + at(card)[1] + ".." + (at(card)[1] + card.getHeight());
                assertTrue(where + ", the head ends at " + (at(head)[1] + head.getHeight()),
                        at(card)[1] >= at(head)[1] + head.getHeight());
                assertTrue(where + ", the keys' line starts at " + (at(hints)[1] + hints.getPaddingTop()),
                        at(card)[1] + card.getHeight() <= at(hints)[1] + hints.getHeight());
            }
        }
        assertTrue("the grid scrolled at all", scrolled);
    }

    /** Back far down the grid goes to its top and to Games in the bar; the next one leaves. */
    @Test
    public void onATelevisionBackGoesToTheTopBeforeItLeaves() {
        backFromGrid(false);
    }

    @Test
    public void aSecondBackLeavesWhileTheGridIsStillScrolling() {
        backFromGrid(true);
    }

    private void backFromGrid(boolean rapid) {
        String[] games = new String[40];
        for (int i = 0; i < games.length; i++) games[i] = game(i + 1, "Game " + (i + 1), "steam", true, null);
        tower(games);
        Grid grid = open(null);
        RecyclerView list = list(grid);
        for (int step = 0; step < 4; step++) {
            HomeShellTest.focusAfter(grid, list.getFocusedChild(), View.FOCUS_DOWN).requestFocus();
            shadowOf(Looper.getMainLooper()).idleFor(Duration.ofSeconds(1));
        }
        assertTrue("the grid has scrolled", list.canScrollVertically(-1));
        grid.getOnBackPressedDispatcher().onBackPressed();
        assertFalse("the first press stays", grid.isFinishing());
        if (!rapid) {
            shadowOf(Looper.getMainLooper()).idleFor(Duration.ofSeconds(3));
            assertFalse("at the top", list.canScrollVertically(-1));
        }
        assertTrue("Games has the focus", grid.findViewById(R.id.shell_home).isFocused());
        grid.getOnBackPressedDispatcher().onBackPressed();
        assertTrue("the second one leaves", grid.isFinishing());
    }

    /** A handheld in the forced TV layout rotates without the page being made again: the grid takes the new window. */
    @Test
    public void onATelevisionLayoutARotationGivesTheGridTheNewWindow() {
        String[] games = new String[20];
        for (int i = 0; i < games.length; i++) games[i] = game(i + 1, "Game " + (i + 1), "steam", true, null);
        tower(games);
        // As the manifest declares for the real screen: a rotation reaches onConfigurationChanged, no recreate.
        android.content.pm.ActivityInfo info = new android.content.pm.ActivityInfo();
        info.name = Grid.class.getName();
        info.packageName = context.getPackageName();
        info.configChanges = android.content.pm.ActivityInfo.CONFIG_ORIENTATION | android.content.pm.ActivityInfo.CONFIG_SCREEN_SIZE
                | android.content.pm.ActivityInfo.CONFIG_SMALLEST_SCREEN_SIZE | android.content.pm.ActivityInfo.CONFIG_SCREEN_LAYOUT;
        shadowOf(context.getPackageManager()).addOrUpdateActivity(info);
        Grid grid = open(null);
        View decor = grid.getWindow().getDecorView();
        int before = decor.getHeight();
        int columns = ((androidx.recyclerview.widget.GridLayoutManager) list(grid).getLayoutManager()).getSpanCount();
        RuntimeEnvironment.setQualifiers("+w540dp-h960dp-port");
        controller.configurationChange(RuntimeEnvironment.getApplication().getResources().getConfiguration());
        settle();
        assertSame("rotated in place", grid, controller.get());
        assertNotEquals("the window turned", before, decor.getHeight());
        assertEquals("the grid ends with the window", decor.getHeight(), at(list(grid))[1] + list(grid).getHeight());
        assertTrue("fewer covers in a row",
                ((androidx.recyclerview.widget.GridLayoutManager) list(grid).getLayoutManager()).getSpanCount() < columns);
    }

    /** On a phone the head leaves with the covers, which fill their columns. */
    @Test
    @Config(qualifiers = "w411dp-h891dp-xxhdpi")
    public void onAPhoneTheHeadScrollsAwayAndCoversFillTheirColumns() {
        String[] games = new String[40];
        for (int i = 0; i < games.length; i++) games[i] = game(i + 1, "Game " + (i + 1), "steam", true, null);
        tower(games);
        Grid grid = open(null);
        RecyclerView list = list(grid);
        int columns = ((androidx.recyclerview.widget.GridLayoutManager) list.getLayoutManager()).getSpanCount();
        assertEquals(3, columns);
        int content = list.getWidth() - list.getPaddingLeft() - list.getPaddingRight();
        View card = list.getChildAt(0);
        ViewGroup.MarginLayoutParams margins = (ViewGroup.MarginLayoutParams) card.getLayoutParams();
        assertEquals(content / columns, card.getWidth() + margins.leftMargin + margins.rightMargin, 1);
        View head = grid.findViewById(R.id.all_games_header);
        assertEquals("a phone's covers have their names", View.GONE, grid.findViewById(R.id.page_name).getVisibility());
        assertTrue("the first row is under the head", at(card)[1] >= at(head)[1] + head.getHeight());
        list.scrollBy(0, head.getBottom());
        settle();
        assertTrue("the head left with the covers", at(head)[1] + head.getHeight() <= 0);
    }

    @Test
    public void theFirstGameHasFocusAndTheDpadMovesBetweenTheToolsAndTheGrid() {
        tower(DOOM, HADES, PORTAL);
        Grid grid = open(null);
        assertEquals("Doom", focusedTitle(grid));
        assertEquals(grid.getString(R.string.console_filter_all_platforms), text(grid, R.id.all_games_platform_trigger));

        View tools = grid.findViewById(R.id.all_games_dropdown_row);
        View first = list(grid).getFocusedChild();
        View up = HomeShellTest.focusAfter(grid, first, View.FOCUS_UP);
        assertNotNull("up from the first row", up);
        assertTrue("up from the first row reaches the head's tools", isInside(tools, up));
        View down = HomeShellTest.focusAfter(grid, grid.findViewById(R.id.all_games_platform_trigger), View.FOCUS_DOWN);
        assertNotNull("down from the tools", down);
        assertTrue("down from the tools is the grid again", isInside(list(grid), down));
    }

    @Test
    public void aChosenFilterThatEmptiesFallsBackToAll() {
        tower(DOOM, HADES, PORTAL);
        Grid grid = open("store:epic");
        assertEquals("store:epic", grid.filter());
        assertEquals("Epic Games", text(grid, R.id.all_games_platform_trigger));
        assertEquals(1, list(grid).getAdapter().getItemCount());

        tower(DOOM, PORTAL);
        refresh();
        assertEquals(HomeModel.FILTER_ALL, grid.filter());
        assertEquals(grid.getString(R.string.console_filter_all_platforms), text(grid, R.id.all_games_platform_trigger));
        assertEquals(2, list(grid).getAdapter().getItemCount());
    }

    /** The dark theme or a fold makes the screen again: a remote goes on from the same game, not from the first. */
    @Test
    public void theFocusedGameKeepsFocusWhenTheScreenIsMadeAgain() {
        tower(DOOM, HADES, PORTAL);
        Grid grid = open(null);
        list(grid).findViewHolderForAdapterPosition(1).itemView.requestFocus();
        assertEquals("Hades", focusedTitle(grid));
        android.os.Bundle state = new android.os.Bundle();
        controller.saveInstanceState(state).pause().stop().destroy();
        assertEquals("Hades", focusedTitle(open(null, state)));
    }

    @Test
    public void theFocusedGameKeepsFocusWhenARefreshAddsOneBeforeIt() {
        tower(DOOM, HADES, PORTAL);
        Grid grid = open(null);
        RecyclerView list = list(grid);
        list.findViewHolderForAdapterPosition(1).itemView.requestFocus();
        assertEquals("Hades", focusedTitle(grid));

        tower(game(4, "Celeste", "steam", true, null), DOOM, HADES, PORTAL);
        refresh();
        assertEquals(4, list.getAdapter().getItemCount());
        assertEquals("Hades", focusedTitle(grid));
    }

    @Test
    public void aFilterIsPickedFromItsDropDownAndTheHeadCountsItsGames() {
        tower(DOOM, HADES, PORTAL);
        Grid grid = open(null);
        assertTrue(option(grid, "store:steam").performClick());
        shadowOf(Looper.getMainLooper()).idle();
        assertEquals("store:steam", grid.filter());
        assertEquals("Steam", text(grid, R.id.all_games_platform_trigger));
        assertEquals("2", text(grid, R.id.page_count));

        tower(game(4, "Celeste", "steam", true, null), DOOM, HADES, PORTAL);
        refresh();
        assertEquals("the filter is kept", "store:steam", grid.filter());
        assertEquals("3", text(grid, R.id.page_count));
        assertTrue(grid.findViewById(R.id.all_games_platform_trigger).getContentDescription().toString().contains("3"));
    }

    @Test
    public void homeInTheBarClosesAllGames() {
        tower(DOOM);
        Grid grid = open(null);
        grid.findViewById(R.id.shell_home).performClick();
        assertTrue(grid.isFinishing());
        assertFalse(shadowOf(grid).getNextStartedActivity() != null);
    }

    /** The frame's bar on a TV: the destinations, then Search and the picker naming the PC, which a remote reaches along it. */
    @Test
    public void onATelevisionTheBarHasSearchAndThePcPicker() {
        tower(DOOM, HADES, PORTAL);
        Grid grid = open(null);
        View bar = grid.findViewById(R.id.shell_top);
        View picker = grid.findViewById(R.id.home_pc);
        View search = grid.findViewById(R.id.home_search);
        assertEquals(View.VISIBLE, picker.getVisibility());
        assertEquals("Tower", ((android.widget.TextView) picker.findViewById(R.id.home_pc_name)).getText().toString());
        assertTrue("the picker says which PC and whether it answers", picker.getContentDescription().toString().startsWith("Tower, "));
        assertTrue(isInside(bar, picker));
        assertTrue(isInside(bar, search));
        assertTrue("the bar is Home's", grid.findViewById(R.id.shell_home).isSelected());
        ViewGroup tabs = grid.findViewById(R.id.shell_bar_items);
        assertEquals("right past the last tab is Search", R.id.home_search, tabs.getChildAt(tabs.getChildCount() - 1).getNextFocusRightId());
        assertEquals(R.id.home_pc, search.getNextFocusRightId());

        // One PC: the picker opens its options, the PCs page's list.
        picker.performClick();
        shadowOf(Looper.getMainLooper()).idle();
        android.app.Dialog options = org.robolectric.shadows.ShadowDialog.getLatestDialog();
        assertTrue("the PC's options", options instanceof com.limelight.ui.ActionSheet && options.isShowing());
        options.dismiss();
    }

    /** Search on the page: the grid narrows as one types, and Back brings every game back. A TV's head stays, under the field. */
    @Test
    public void searchNarrowsTheGridAndBackBringsEveryGameBack() {
        searchNarrowsTheGrid(View.VISIBLE);
    }

    /** Away from a TV the field takes the head's place. */
    @Test
    @Config(qualifiers = "w411dp-h891dp-xxhdpi")
    public void onAPhoneTheSearchFieldTakesTheHeadsPlace() {
        searchNarrowsTheGrid(View.INVISIBLE);
    }

    private void searchNarrowsTheGrid(int headDuringSearch) {
        tower(DOOM, HADES, PORTAL);
        Grid grid = open(null);
        RecyclerView list = list(grid);
        View search = grid.findViewById(R.id.home_search);
        View bar = grid.findViewById(R.id.home_search_bar);
        android.widget.EditText field = grid.findViewById(R.id.home_search_field);
        assertEquals(View.GONE, bar.getVisibility());

        search.performClick();
        assertEquals(View.VISIBLE, bar.getVisibility());
        assertEquals("the head during a search", headDuringSearch, grid.findViewById(R.id.all_games_header).getVisibility());
        assertTrue(field.hasFocus());

        field.setText("por");
        shadowOf(Looper.getMainLooper()).idle();
        assertEquals(1, list.getAdapter().getItemCount());
        assertEquals("Portal", ((ShelfAdapter) list.getAdapter()).item(0).game.title);
        field.setText("zelda");
        shadowOf(Looper.getMainLooper()).idle();
        assertEquals(0, list.getAdapter().getItemCount());
        android.widget.TextView empty = grid.findViewById(R.id.all_games_empty);
        assertEquals(View.VISIBLE, empty.getVisibility());
        assertEquals(grid.getString(R.string.library_no_matches), empty.getText().toString());

        grid.getOnBackPressedDispatcher().onBackPressed();
        shadowOf(Looper.getMainLooper()).idle();
        assertEquals(View.GONE, bar.getVisibility());
        assertEquals(View.VISIBLE, grid.findViewById(R.id.all_games_header).getVisibility());
        assertEquals("every game again", 3, list.getAdapter().getItemCount());
        assertFalse("Back closed the search, not the screen", grid.isFinishing());
        assertEquals(View.GONE, grid.findViewById(R.id.all_games_empty).getVisibility());

        // A search keeps to the chosen filter.
        assertTrue(option(grid, "store:steam").performClick());
        shadowOf(Looper.getMainLooper()).idle();
        search.performClick();
        field.setText("o");
        shadowOf(Looper.getMainLooper()).idle();
        assertEquals("Doom and Portal are on Steam", 2, list.getAdapter().getItemCount());
    }

    /** A phone's page below Games has the way back and Search at its top, and the bar at its foot. */
    @Test
    @Config(qualifiers = "w411dp-h891dp-xxhdpi")
    public void onAPhoneTheWayBackAndSearchStandOverTheTitle() {
        tower(DOOM, HADES);
        Grid grid = open(null);
        View top = grid.findViewById(R.id.home_top_row);
        assertTrue(isInside(top, grid.findViewById(R.id.shell_back)));
        assertTrue(isInside(top, grid.findViewById(R.id.home_search)));
        assertNull("the picker is on the top level", grid.findViewById(R.id.home_pc));
        assertTrue(isInside(grid.findViewById(R.id.shell_bottom), grid.findViewById(R.id.shell_bar)));

        grid.findViewById(R.id.home_search).performClick();
        assertEquals(View.INVISIBLE, grid.findViewById(R.id.all_games_header).getVisibility());
        grid.getOnBackPressedDispatcher().onBackPressed();
        assertEquals(View.VISIBLE, grid.findViewById(R.id.all_games_header).getVisibility());
        assertFalse(grid.isFinishing());
        grid.findViewById(R.id.shell_back).performClick();
        assertTrue(grid.isFinishing());
    }

    @Test
    public void notAddedDefaultsToHostOrderAndItsSortFlipsIt() {
        rig.transport.reply("tower", "capabilities", ok("{\"api_version\":1,\"features\":[\"library\",\"library.unadded\"],"
                + "\"permissions\":{\"list\":true,\"view\":true,\"launch\":true}}"));
        tower(DOOM,
                HomeLibraryRowsTest.found("Zeta Best", "gog", true),
                HomeLibraryRowsTest.found("Alpha Second", "gog", true),
                HomeLibraryRowsTest.found("Middle Third", "gog", true));
        Grid grid = open(HomeModel.FILTER_UNADDED);
        ShelfAdapter adapter = (ShelfAdapter) list(grid).getAdapter();
        assertEquals(3, adapter.getItemCount());
        assertEquals("Zeta Best", adapter.item(0).game.title);
        assertEquals("Alpha Second", adapter.item(1).game.title);
        assertEquals("Middle Third", adapter.item(2).game.title);

        assertEquals("Not added starts in the PC's order", grid.getString(R.string.home_view_sort_host_order),
                text(grid, R.id.all_games_sort_trigger));
        grid.findViewById(R.id.all_games_sort_trigger).performClick();
        shadowOf(Looper.getMainLooper()).idle();
        View hostOrder = grid.findViewById(R.id.glass_filter_popover_overlay).findViewWithTag(HomeView.Sort.HOST_ORDER.name());
        assertNotNull(hostOrder);
        assertTrue(hostOrder.isSelected());
        // Picked again it turns round.
        assertTrue(hostOrder.performClick());
        shadowOf(Looper.getMainLooper()).idle();
        assertEquals("Middle Third", adapter.item(0).game.title);
        assertEquals("Alpha Second", adapter.item(1).game.title);
        assertEquals("Zeta Best", adapter.item(2).game.title);
    }
}
