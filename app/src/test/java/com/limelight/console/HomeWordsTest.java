package com.limelight.console;

import static org.junit.Assert.assertEquals;
import static org.junit.Assert.assertFalse;
import static org.junit.Assert.assertTrue;
import static com.limelight.nativeapi.NativeApiFixtures.library;
import static com.limelight.nativeapi.NativeApiFixtures.nativeHost;
import static com.limelight.nativeapi.NativeApiFixtures.ok;

import android.app.Application;
import android.content.Context;
import android.content.SharedPreferences;
import android.graphics.Rect;
import android.os.Build;
import android.preference.PreferenceManager;
import android.view.ContextThemeWrapper;
import android.view.LayoutInflater;
import android.view.View;
import android.view.ViewGroup;
import android.widget.FrameLayout;
import android.widget.TextView;

import androidx.recyclerview.widget.RecyclerView;

import com.limelight.PcViewLifecycleTest;
import com.limelight.R;
import com.limelight.nativeapi.NativeApiFixtures;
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
import org.robolectric.annotation.GraphicsMode;
import org.robolectric.shadows.ShadowLooper;
import org.robolectric.util.ReflectionHelpers;

import java.util.ArrayList;
import java.util.Collections;
import java.util.HashSet;
import java.util.concurrent.TimeUnit;

/** Home's words have their room at every type size: a heading beside its button, and what stands under a cover before the next row. */
@RunWith(RobolectricTestRunner.class)
@GraphicsMode(GraphicsMode.Mode.NATIVE)
@Config(sdk = 34, application = Application.class, qualifiers = "w360dp-h740dp-port-xhdpi",
        shadows = PcViewLifecycleTest.NoNativeMoonBridge.class, instrumentedPackages = "com.limelight.nvstream.jni")
public class HomeWordsTest {
    private static final int[] HEADINGS = {R.layout.console_shelf, R.layout.console_section_header};

    @Rule public TemporaryFolder temporary = new TemporaryFolder();

    @Before
    public void setUp() {
        Context context = RuntimeEnvironment.getApplication();
        GlPreferences gl = GlPreferences.readPreferences(context);
        gl.savedFingerprint = Build.FINGERPRINT;
        gl.glRenderer = "Test renderer";
        gl.writePreferences();
    }

    @After
    public void tearDown() {
        RuntimeEnvironment.setFontScale(1f);
        PreferenceManager.getDefaultSharedPreferences(RuntimeEnvironment.getApplication()).edit().clear().commit();
    }

    private static Context themed() {
        return new ContextThemeWrapper(RuntimeEnvironment.getApplication(), R.style.AppTheme);
    }

    private static int px(Context context, float dp) {
        return Math.round(dp * context.getResources().getDisplayMetrics().density);
    }

    /** A heading of either kind with a name, a count and the View button, laid out as wide as the page. */
    private static View heading(int layout, String name) {
        Context context = themed();
        View row = LayoutInflater.from(context).inflate(layout, new FrameLayout(context), false);
        boolean shelf = layout == R.layout.console_shelf;
        row.<TextView>findViewById(shelf ? R.id.shelf_title : R.id.section_title).setText(name);
        row.<TextView>findViewById(shelf ? R.id.shelf_count : R.id.section_count).setText("36");
        row.findViewById(R.id.shelf_view).setVisibility(View.VISIBLE);
        int page = context.getResources().getDisplayMetrics().widthPixels;
        row.measure(View.MeasureSpec.makeMeasureSpec(page, View.MeasureSpec.EXACTLY), View.MeasureSpec.makeMeasureSpec(0, View.MeasureSpec.UNSPECIFIED));
        row.layout(0, 0, page, row.getMeasuredHeight());
        return row;
    }

    private static Rect in(View row, View child) {
        Rect at = new Rect(0, 0, child.getWidth(), child.getHeight());
        ((ViewGroup) row).offsetDescendantRectToMyCoords(child, at);
        return at;
    }

    @Test
    public void aLongHeadingLeavesItsCountAndTheViewButtonOnThePage() {
        for (float type : new float[] {1f, 1.3f, 2f}) {
            RuntimeEnvironment.setFontScale(type);
            for (String name : new String[] {"最近プレイしたゲームとお気に入りのコレクション", "Auf deinen PCs installiert, noch nicht hinzugefügt"}) {
                for (int layout : HEADINGS) {
                    View row = heading(layout, name);
                    boolean shelf = layout == R.layout.console_shelf;
                    String where = name + " at " + type + (shelf ? " on a shelf" : " in the grid");
                    TextView title = row.findViewById(shelf ? R.id.shelf_title : R.id.section_title);
                    View count = row.findViewById(shelf ? R.id.shelf_count : R.id.section_count);
                    Rect button = in(row, row.findViewById(R.id.shelf_view));
                    assertTrue(where + ": the name has two lines", title.getLineCount() >= 1 && title.getLineCount() <= 2);
                    assertTrue(where + ": the count is whole", count.getWidth() > 0 && ((TextView) count).getLayout().getEllipsisCount(0) == 0);
                    assertTrue(where + ": the count follows the name", in(row, count).left >= in(row, title).right);
                    assertEquals(where + ": the button keeps its size", px(row.getContext(), 48), button.width());
                    assertTrue(where + ": the button starts after the words", button.left >= in(row, count).right);
                    // Its glyph stands on the page's margin, its target reaches past that (shelf_view_end), never past the window.
                    assertTrue(where + ": the button ends at " + button.right, button.right <= row.getWidth() + px(row.getContext(), 13));
                    if (shelf) {
                        assertTrue(where + ": the chevron", in(row, row.findViewById(R.id.shelf_more)).right <= button.left);
                        assertEquals(px(row.getContext(), 18), row.findViewById(R.id.shelf_more).getWidth());
                    }
                }
            }
        }
    }

    /** The target of a short name ends with its words: a tap beside it, on the way to the button, opens nothing. */
    @Test
    public void aShortHeadingIsAsWideAsItsWords() {
        for (int layout : HEADINGS) {
            View row = heading(layout, "Steam");
            boolean shelf = layout == R.layout.console_shelf;
            TextView title = row.findViewById(shelf ? R.id.shelf_title : R.id.section_title);
            assertEquals(1, title.getLineCount());
            assertEquals("the name takes its words' width", Math.ceil(title.getLayout().getLineWidth(0)), title.getWidth(), 1);
            if (shelf) assertTrue(row.findViewById(R.id.shelf_head).getWidth() < row.getWidth() / 2);
        }
    }

    @Test
    @Config(qualifiers = "w960dp-h540dp-land-television-xhdpi")
    public void aTvHeadingKeepsTheOneLineItsStageLeavesIt() {
        View row = heading(R.layout.console_shelf, String.join(" ", Collections.nCopies(30, "Sammlung")));
        assertEquals(1, row.<TextView>findViewById(R.id.shelf_title).getLineCount());
        assertTrue(in(row, row.findViewById(R.id.shelf_view)).right <= row.getWidth());
    }

    @Test
    @Config(qualifiers = "w411dp-h891dp-port-xhdpi")
    public void largeTypeGivesAGridWiderCoversForTheirNames() {
        int page = px(themed(), 411 - 2 * 6);
        assertEquals(3, HomeFocusManager.columnsFor(page, HomeFocusManager.cardWidth(themed(), 1f)));
        RuntimeEnvironment.setFontScale(1.3f);
        assertEquals(3, HomeFocusManager.columnsFor(page, HomeFocusManager.cardWidth(themed(), 1f)));
        int large = HomeFocusManager.cardWidth(themed(), HomeView.Size.LARGE.scale);
        RuntimeEnvironment.setFontScale(2f);
        assertEquals(2, HomeFocusManager.columnsFor(page, HomeFocusManager.cardWidth(themed(), 1f)));
        assertEquals("a large cover is as wide as it gets", large, HomeFocusManager.cardWidth(themed(), HomeView.Size.LARGE.scale));
    }

    /** A TV's covers have no names under them. */
    @Test
    @Config(qualifiers = "w960dp-h540dp-land-television-xhdpi")
    public void largeTypeLeavesATvGridAsItIs() {
        int before = HomeFocusManager.cardWidth(themed(), 1f);
        RuntimeEnvironment.setFontScale(2f);
        assertEquals(before, HomeFocusManager.cardWidth(themed(), 1f));
    }

    private static HomeModel model(ConsoleRig rig) throws Exception {
        String[] games = new String[9];
        for (int i = 0; i < games.length; i++) games[i] = HomeLibraryRowsTest.game(i + 1, "Game " + i, "steam", i % 2 == 0, null);
        rig.transport.reply("tower", "capabilities", ok("{\"api_version\":1,\"features\":[\"library\"],"
                + "\"permissions\":{\"list\":true,\"view\":true,\"launch\":true}}"));
        rig.transport.reply("tower", "library", ok(library("t", games)));
        rig.transport.reply("tower", "session", ok(NativeApiFixtures.IDLE));
        return HomeModel.of(rig.repository.refresh(Collections.singletonList(nativeHost("tower", "Tower", true))),
                new HashSet<>(Collections.singletonList("tower")));
    }

    /** "Running" and "Not installed" ended on the cover under them, and at large type stood a line away from the name they belong to. */
    @Test
    public void whatStandsUnderACoverIsWithItsNameAndClearOfTheNextRow() throws Exception {
        SharedPreferences prefs = PreferenceManager.getDefaultSharedPreferences(RuntimeEnvironment.getApplication());
        for (float type : new float[] {1f, 2f}) {
            RuntimeEnvironment.setFontScale(type);
            prefs.edit().putString(HomeView.KEY_LAYOUT, "grid").putString(HomeView.KEY_GROUP, "store").commit();
            ActivityController<HomeShellTest.Home> controller = Robolectric.buildActivity(HomeShellTest.Home.class).setup().visible();
            ConsoleRig rig = new ConsoleRig(temporary.newFolder());
            try {
                HomeShellTest.Home home = controller.get();
                ReflectionHelpers.setField(ReflectionHelpers.getField(home, "feed"), "binder",
                        HomeShellCase.binder(new ArrayList<>(), new ArrayList<>()));
                ShadowLooper.idleMainLooper(12, TimeUnit.SECONDS);
                ConsoleHomeListAdapter adapter = ReflectionHelpers.getField(home, "adapter");
                adapter.submit(model(rig), home.view().group);
                RecyclerView list = home.findViewById(R.id.console_list);
                for (int pass = 0; pass < 2; pass++) {
                    int width = home.getResources().getDisplayMetrics().widthPixels;
                    list.measure(View.MeasureSpec.makeMeasureSpec(width, View.MeasureSpec.EXACTLY),
                            View.MeasureSpec.makeMeasureSpec(8000, View.MeasureSpec.EXACTLY));
                    list.layout(0, 0, width, 8000);
                    ShadowLooper.idleMainLooper(100, TimeUnit.MILLISECONDS);
                }
                int between = px(home, AllGamesFrame.BETWEEN_ROWS_DP), below = 0, lines = 0;
                for (int i = 0; i < list.getChildCount(); i++) {
                    View card = list.getChildAt(i);
                    if (!(card instanceof com.limelight.ui.CoverCard)) continue;
                    TextView name = card.findViewById(R.id.console_title), line = card.findViewById(R.id.console_badge);
                    assertEquals("a short name at " + type, 1, name.getLineCount());
                    if (line.getVisibility() == View.VISIBLE) {
                        lines++;
                        assertEquals("the line stands under the name at " + type, name.getBottom(), line.getTop());
                        assertEquals("the line is whole at " + type, 0, line.getLayout().getEllipsisCount(line.getLineCount() - 1));
                    }
                    for (int j = 0; j < list.getChildCount(); j++) {
                        View other = list.getChildAt(j);
                        if (!(other instanceof com.limelight.ui.CoverCard) || other.getTop() <= card.getTop()) continue;
                        below++;
                        assertTrue("at " + type + " a row at " + other.getTop() + " under one that ends at " + card.getBottom(),
                                other.getTop() - card.getBottom() >= between);
                    }
                }
                assertTrue("rows were laid out", below > 0);
                assertTrue("lines were laid out", lines > 0);
                assertFalse(list.getChildCount() == 0);
            } finally {
                rig.close();
                controller.pause().stop().destroy();
            }
        }
    }
}
