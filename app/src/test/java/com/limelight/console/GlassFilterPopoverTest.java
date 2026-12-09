package com.limelight.console;

import static com.limelight.console.HomeLibraryRowsTest.game;
import static com.limelight.nativeapi.NativeApiFixtures.library;
import static com.limelight.nativeapi.NativeApiFixtures.nativeHost;
import static com.limelight.nativeapi.NativeApiFixtures.ok;
import static org.junit.Assert.assertEquals;
import static org.junit.Assert.assertFalse;
import static org.junit.Assert.assertNotNull;
import static org.junit.Assert.assertNull;
import static org.junit.Assert.assertTrue;
import static org.robolectric.Shadows.shadowOf;

import android.app.Application;
import android.content.Context;
import android.os.Build;
import android.os.Looper;
import android.preference.PreferenceManager;
import android.view.KeyEvent;
import android.view.MotionEvent;
import android.view.View;
import android.view.ViewGroup;
import android.widget.FrameLayout;

import androidx.recyclerview.widget.RecyclerView;

import com.limelight.PcViewLifecycleTest;
import com.limelight.R;
import com.limelight.computers.ComputerManagerListener;
import com.limelight.computers.ComputerManagerService;
import com.limelight.nativeapi.NativeApiFixtures;
import com.limelight.nvstream.http.ComputerDetails;
import com.limelight.preferences.GlPreferences;
import com.limelight.ui.GlassFilterPopover;
import com.limelight.ui.NightjarActivity;

import org.json.JSONArray;
import org.json.JSONObject;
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

import java.util.ArrayList;
import java.util.Collections;
import java.util.HashMap;
import java.util.List;
import java.util.Map;
import java.util.concurrent.AbstractExecutorService;
import java.util.concurrent.TimeUnit;

/**
 * Unit tests for Bug #5: {@link GlassFilterPopover} focus trapping, blocking shoulder/trigger tab switches,
 * absorbing outside touches, restoring focus to the anchor on dismiss, and exposing IGDB Genre & Length dropdown
 * triggers on Phone/Handheld {@link AllGamesActivity}.
 */
@RunWith(RobolectricTestRunner.class)
@Config(sdk = 34, application = Application.class, shadows = PcViewLifecycleTest.NoNativeMoonBridge.class,
        instrumentedPackages = "com.limelight.nvstream.jni", qualifiers = "w412dp-h915dp-port-night-xhdpi")
public class GlassFilterPopoverTest {
    private static final class Direct extends AbstractExecutorService {
        private boolean shut;
        @Override public void shutdown() { shut = true; }
        @Override public List<Runnable> shutdownNow() { shut = true; return new ArrayList<>(); }
        @Override public boolean isShutdown() { return shut; }
        @Override public boolean isTerminated() { return shut; }
        @Override public boolean awaitTermination(long timeout, TimeUnit unit) { return true; }
        @Override public void execute(Runnable command) { command.run(); }
    }

    @Rule public TemporaryFolder temporary = new TemporaryFolder();

    private Context context;
    private ConsoleRig rig;
    private ActivityController<AllGamesScreenTest.Grid> controller;

    @Before
    public void setUp() throws Exception {
        NightjarActivity.clearTriggerLatchForTest();
        context = RuntimeEnvironment.getApplication();
        PreferenceManager.getDefaultSharedPreferences(context).edit().clear().commit();
        GameInfo.keyPrefs(context).edit().clear().commit();
        GlPreferences gl = GlPreferences.readPreferences(context);
        gl.savedFingerprint = Build.FINGERPRINT;
        gl.glRenderer = "Test renderer";
        gl.writePreferences();
        rig = new ConsoleRig(temporary.newFolder());
    }

    @After
    public void tearDown() {
        if (controller != null) {
            controller.pause().stop().destroy();
            controller = null;
        }
        AllGamesScreenTest.repository = null;
        GameInfo.keyPrefs(context).edit().clear().commit();
        rig.close();
        PreferenceManager.getDefaultSharedPreferences(context).edit().clear().commit();
    }

    private AllGamesScreenTest.Grid openPhoneLibrary() throws Exception {
        ComputerDetails tower = nativeHost("tower", "Gaming Rig", true);
        rig.transport.reply("tower", "capabilities", ok("{\"api_version\":1,\"features\":[\"library\"],"
                + "\"permissions\":{\"list\":true,\"view\":true,\"launch\":true}}"));
        rig.transport.reply("tower", "session", ok(NativeApiFixtures.IDLE));
        rig.transport.reply("tower", "library", ok(library("t1",
                game(1, "Cyberpunk 2077", "steam", true, null),
                game(2, "Hades II", "steam", true, null),
                game(3, "Alan Wake 2", "epic", true, null))));
        rig.repository.refresh(Collections.singletonList(tower));
        AllGamesScreenTest.repository = rig.repository;
        controller = Robolectric.buildActivity(AllGamesScreenTest.Grid.class).create();
        AllGamesScreenTest.Grid grid = controller.get();
        ReflectionHelpers.setField(grid, "worker", new Direct());
        HostFeed feed = ReflectionHelpers.getField(grid, "feed");
        ReflectionHelpers.setField(feed, "binder", new ComputerManagerService().new ComputerManagerBinder() {
            @Override public boolean isPersistent() { return false; }
            @Override public void startPolling(ComputerManagerListener listener) { }
            @Override public void stopPolling() { }
            @Override public void invalidateStateForComputer(String uuid) { }
            @Override public String getUniqueId() { return "uid"; }
            @Override public ComputerDetails getComputer(String uuid) { return "tower".equals(uuid) ? tower : null; }
            @Override public void waitForPollingStopped() { }
        });
        feed.update(tower);
        controller.start().resume().visible();
        View decor = grid.getWindow().getDecorView();
        int w = grid.getResources().getDisplayMetrics().widthPixels;
        int h = grid.getResources().getDisplayMetrics().heightPixels;
        decor.measure(View.MeasureSpec.makeMeasureSpec(w, View.MeasureSpec.EXACTLY),
                View.MeasureSpec.makeMeasureSpec(h, View.MeasureSpec.EXACTLY));
        decor.layout(0, 0, w, h);
        shadowOf(Looper.getMainLooper()).idleFor(java.time.Duration.ofMillis(350));
        return grid;
    }

    @Test
    public void popoverTrapsFocusBlocksTabSwitchingAbsorbsOutsideTapAndRestoresAnchorFocus() throws Exception {
        AllGamesScreenTest.Grid grid = openPhoneLibrary();
        FrameLayout content = grid.findViewById(android.R.id.content);
        ViewGroup mainRoot = (ViewGroup) content.getChildAt(0);
        View trigger = grid.findViewById(R.id.all_games_platform_trigger);
        trigger.setFocusableInTouchMode(true);

        grid.openPlatformPopover();
        shadowOf(Looper.getMainLooper()).idle();

        View overlay = grid.findViewById(R.id.glass_filter_popover_overlay);
        assertNotNull("popover overlay is attached", overlay);
        assertEquals("background siblings block descendant focus while popover is open",
                ViewGroup.FOCUS_BLOCK_DESCENDANTS, mainRoot.getDescendantFocusability());
        assertEquals("background siblings hidden from accessibility while popover is open",
                View.IMPORTANT_FOR_ACCESSIBILITY_NO_HIDE_DESCENDANTS, mainRoot.getImportantForAccessibility());

        // Shoulder / trigger tab switches must be blocked while popover is open.
        assertTrue(grid.dispatchKeyEvent(new KeyEvent(KeyEvent.ACTION_DOWN, KeyEvent.KEYCODE_BUTTON_R1)));
        assertTrue(grid.dispatchKeyEvent(new KeyEvent(KeyEvent.ACTION_DOWN, KeyEvent.KEYCODE_BUTTON_R2)));
        assertNull("shoulder/trigger keys do not switch tabs while popover is open",
                shadowOf(grid).getNextStartedActivity());

        // Outside tap on overlay dismisses popover and consumes event so nothing leaks behind.
        MotionEvent outsideTap = MotionEvent.obtain(0L, 0L, MotionEvent.ACTION_DOWN, 1f, 890f, 0);
        assertTrue("outside tap consumed by popover overlay", overlay.dispatchTouchEvent(outsideTap));
        outsideTap.recycle();
        shadowOf(Looper.getMainLooper()).idle();

        assertNull("popover dismissed by outside tap", grid.findViewById(R.id.glass_filter_popover_overlay));
        assertFalse("background siblings no longer block focus after dismiss",
                mainRoot.getDescendantFocusability() == ViewGroup.FOCUS_BLOCK_DESCENDANTS);
        assertTrue("focus returns to anchor trigger after dismiss", trigger.hasFocus());
    }

    @Test
    public void phoneLibraryExposesIgdbGenreAndLengthDropdownsAndFiltersGrid() throws Exception {
        GameInfo.keyPrefs(context).edit()
                .putString(GameInfo.KEY_IGDB_ID, "test-id")
                .putString(GameInfo.KEY_IGDB_SECRET, "test-secret")
                .commit();
        AllGamesScreenTest.Grid grid = openPhoneLibrary();

        View genreTrigger = grid.findViewById(R.id.all_games_genre_trigger);
        View lengthTrigger = grid.findViewById(R.id.all_games_length_trigger);
        assertEquals("hidden before IGDB facts arrive", View.GONE, genreTrigger.getVisibility());
        assertEquals("hidden before IGDB facts arrive", View.GONE, lengthTrigger.getVisibility());

        HomeModel model = ReflectionHelpers.getField(grid, "model");
        Map<String, JSONObject> injected = new HashMap<>();
        for (HomeModel.GameCard card : model.allGames) {
            JSONObject obj = new JSONObject();
            if (card.title.contains("Cyberpunk")) {
                obj.put("genres", new JSONArray().put("RPG"));
                obj.put("normally", 30 * 3600);
            } else {
                obj.put("genres", new JSONArray().put("Action"));
                obj.put("normally", 8 * 3600);
            }
            injected.put(card.key, obj);
        }
        AllGamesFactFilter factFilter = ReflectionHelpers.getField(grid, "factFilter");
        factFilter.putFactsForTest(injected);
        shadowOf(Looper.getMainLooper()).idle();

        assertEquals("IGDB Genre trigger shows on Phone when facts are bound", View.VISIBLE, genreTrigger.getVisibility());
        assertEquals("IGDB Length trigger shows on Phone when facts are bound", View.VISIBLE, lengthTrigger.getVisibility());

        // Clicking Genre trigger opens GlassFilterPopover and filtering to RPG reduces the grid to Cyberpunk 2077.
        genreTrigger.performClick();
        shadowOf(Looper.getMainLooper()).idle();
        View overlay = grid.findViewById(R.id.glass_filter_popover_overlay);
        assertNotNull("Genre opens inverted popover", overlay);
        View rpgRow = overlay.findViewWithTag("RPG");
        assertNotNull("RPG option present in Genre popover", rpgRow);
        rpgRow.performClick();
        shadowOf(Looper.getMainLooper()).idle();

        RecyclerView rv = grid.findViewById(R.id.all_games_grid);
        assertEquals("grid filtered to the 1 RPG game", 1, rv.getAdapter().getItemCount());
        assertEquals("Cyberpunk 2077", ((ShelfAdapter) rv.getAdapter()).item(0).game.title);
    }
}
