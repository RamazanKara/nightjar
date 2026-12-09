package com.limelight.console;

import static org.junit.Assert.assertEquals;
import static org.junit.Assert.assertNotNull;
import static org.junit.Assert.assertNull;
import static org.junit.Assert.assertTrue;

import android.app.Application;
import android.content.Context;
import android.content.Intent;
import android.content.res.TypedArray;
import android.os.Build;
import android.preference.PreferenceManager;
import android.util.TypedValue;
import android.view.View;
import android.widget.TextView;

import androidx.appcompat.view.ContextThemeWrapper;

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
import org.robolectric.annotation.GraphicsMode;
import org.robolectric.shadows.ShadowLooper;

import java.io.File;
import java.util.Collections;
import java.util.concurrent.TimeUnit;

/**
 * Where a game's page puts Play: on the first screen, whatever the title's length and the text size. Held upright the
 * page is the sheet under the cover; held sideways it is Home's hero, on a screen as short as a phone's.
 */
@RunWith(RobolectricTestRunner.class)
@Config(sdk = 34, application = Application.class, shadows = PcViewLifecycleTest.NoNativeMoonBridge.class,
        instrumentedPackages = "com.limelight.nvstream.jni")
// Real text metrics: the title's lines and the buttons' heights decide where Play lands.
@GraphicsMode(GraphicsMode.Mode.NATIVE)
public class GameDetailLayoutTest {
    /** Long enough for two lines at the hero's size on every width tested. */
    private static final String LONG_TITLE = "The Legend of Heroes: Trails through Daybreak";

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
        RuntimeEnvironment.setFontScale(1f);
        PreferenceManager.getDefaultSharedPreferences(context).edit().clear().commit();
    }

    private GameDetailModel game() throws Exception {
        ConsoleRig rig = new ConsoleRig(temporary.newFolder());
        try {
            rig.transport.reply("tower", "library", NativeApiFixtures.ok(NativeApiFixtures.library("t1",
                    "{\"install_id\":\"t-game\",\"app_id\":11,\"title\":\"" + LONG_TITLE + "\",\"installed\":true,"
                            + "\"store\":{\"source\":\"steam\",\"id\":\"400\"}}")));
            rig.transport.reply("tower", "session", NativeApiFixtures.ok(NativeApiFixtures.IDLE));
            ConsoleSnapshot snapshot = rig.repository.refresh(
                    Collections.singletonList(NativeApiFixtures.nativeHost("tower", "Tower", true)));
            return GameDetailModel.of(snapshot, "tower", 11, LONG_TITLE, "Tower", true, true, true);
        } finally {
            rig.close();
        }
    }

    /** The page with the game rendered and laid out at the screen's size. */
    private GameDetailShellTest.Detail page(ActivityController<GameDetailShellTest.Detail> controller, float fontScale) throws Exception {
        GameDetailShellTest.Detail page = controller.get();
        org.robolectric.util.ReflectionHelpers.setField(page, "covers", new CoverLoaders(page, "test-device", 200));
        ComputerDetails computer = new ComputerDetails();
        computer.uuid = "tower";
        computer.name = "Tower";
        page.render(game(), computer);
        ShadowLooper.idleMainLooper(300, TimeUnit.MILLISECONDS);
        View root = page.getWindow().getDecorView();
        int width = page.getResources().getDisplayMetrics().widthPixels;
        int height = page.getResources().getDisplayMetrics().heightPixels;
        root.measure(View.MeasureSpec.makeMeasureSpec(width, View.MeasureSpec.EXACTLY),
                View.MeasureSpec.makeMeasureSpec(height, View.MeasureSpec.EXACTLY));
        root.layout(0, 0, width, height);
        assertEquals(fontScale, page.getResources().getConfiguration().fontScale, 0.001f);
        return page;
    }

    private ActivityController<GameDetailShellTest.Detail> open(float fontScale) {
        RuntimeEnvironment.setFontScale(fontScale);
        Intent intent = new Intent(context, GameDetailShellTest.Detail.class)
                .putExtra(GameDetailActivity.EXTRA_HOST_UUID, "tower")
                .putExtra(GameDetailActivity.EXTRA_APP_ID, 11)
                .putExtra(GameDetailActivity.EXTRA_TITLE, LONG_TITLE)
                .putExtra(GameDetailActivity.EXTRA_HOST_NAME, "Tower");
        return Robolectric.buildActivity(GameDetailShellTest.Detail.class, intent).setup().visible();
    }

    private static int bottomOnScreen(View view) {
        int[] at = new int[2];
        view.getLocationInWindow(at);
        return at[1] + view.getHeight();
    }

    private void assertPlayOnTheFirstScreen(GameDetailShellTest.Detail page) {
        View play = page.findViewById(R.id.detail_play);
        View scroller = (View) page.findViewById(R.id.detail_poster).getParent();
        while (!(scroller instanceof android.widget.ScrollView)) scroller = (View) scroller.getParent();
        assertEquals("nothing is scrolled", 0, scroller.getScrollY());
        assertTrue(play.getHeight() > 0);
        assertTrue("Play ends at " + bottomOnScreen(play) + " px, the page's view at " + bottomOnScreen(scroller) + " px",
                bottomOnScreen(play) <= bottomOnScreen(scroller));
    }

    /**
     * A phone 360 dp across held sideways leaves 336 dp under its status bar. The title takes two lines and the text is
     * at the largest size Android's slider had for years (1.3): Play still shows without scrolling.
     */
    @Test
    @Config(qualifiers = "w740dp-h336dp-land-xhdpi")
    public void sidewaysOnAShortPhonePlayShowsUnderATwoLineTitleInLargeText() throws Exception {
        ActivityController<GameDetailShellTest.Detail> controller = open(1.3f);
        try {
            GameDetailShellTest.Detail page = page(controller, 1.3f);
            TextView title = page.findViewById(R.id.detail_title);
            assertEquals("the title is long enough to wrap", 2, title.getLineCount());
            assertEquals(View.VISIBLE, page.findViewById(R.id.detail_chips).getVisibility());
            assertPlayOnTheFirstScreen(page);
        } finally {
            controller.pause().stop().destroy();
        }
    }

    @Test
    @Config(qualifiers = "w740dp-h336dp-land-xhdpi")
    public void sidewaysOnAShortPhonePlayShowsAtTheUsualTextSize() throws Exception {
        ActivityController<GameDetailShellTest.Detail> controller = open(1f);
        try {
            assertPlayOnTheFirstScreen(page(controller, 1f));
        } finally {
            controller.pause().stop().destroy();
        }
    }

    /** Held upright the page reveals unobstructed hero art above the sheet with compact horizontal poster + title and Play on the first screen. */
    @Test
    @Config(qualifiers = "w360dp-h640dp-port-xhdpi")
    public void uprightThePageIsTheSheetUnderTheCoverWithPlayOnTheFirstScreen() throws Exception {
        ActivityController<GameDetailShellTest.Detail> controller = open(1.3f);
        try {
            GameDetailShellTest.Detail page = page(controller, 1.3f);
            assertNotNull("the page sits on the game's ambient", page.findViewById(R.id.detail_backdrop));
            View spacer = page.findViewById(R.id.detail_hero_spacer);
            View sheet = page.findViewById(R.id.detail_sheet);
            View cover = page.findViewById(R.id.detail_poster);
            View title = page.findViewById(R.id.detail_title);
            View play = page.findViewById(R.id.detail_play);
            assertNotNull(spacer);
            assertNotNull(sheet);
            assertTrue("unobstructed sharp hero art sits above the sheet", spacer.getHeight() > 0);
            assertTrue("hero spacer is above the sheet", bottomOnScreen(spacer) <= bottomOnScreen(sheet) - sheet.getHeight() + 2);
            assertTrue("compact horizontal cover stands beside the title inside the sheet",
                    cover.getRight() <= title.getLeft() + cover.getWidth());
            assertTrue(play instanceof com.limelight.ui.GlassButton);
            assertEquals("Play spans the sheet", sheet.getWidth() - sheet.getPaddingLeft() - sheet.getPaddingRight(), play.getWidth());
            assertEquals(View.VISIBLE, page.findViewById(R.id.detail_chips).getVisibility());
            assertEquals(View.VISIBLE, page.findViewById(R.id.detail_store).getVisibility());
            assertPlayOnTheFirstScreen(page);
            // The sheet reaches the foot of the page however little it holds.
            View scroller = (View) sheet.getParent().getParent();
            assertTrue(bottomOnScreen(sheet) >= bottomOnScreen(scroller));
        } finally {
            controller.pause().stop().destroy();
        }
    }

    /**
     * The page handles a turn itself (the manifest says so), and its two layouts differ: turned on its side, a phone's page
     * is laid out again as the sideways page, not left as the sheet.
     */
    @Test
    @Config(qualifiers = "w320dp-h560dp-port-xhdpi")
    public void turnedOnItsSideThePageIsLaidOutAgain() throws Exception {
        android.content.pm.ActivityInfo info = new android.content.pm.ActivityInfo();
        info.name = GameDetailShellTest.Detail.class.getName();
        info.packageName = context.getPackageName();
        info.configChanges = android.content.pm.ActivityInfo.CONFIG_ORIENTATION | android.content.pm.ActivityInfo.CONFIG_SCREEN_SIZE
                | android.content.pm.ActivityInfo.CONFIG_SMALLEST_SCREEN_SIZE | android.content.pm.ActivityInfo.CONFIG_SCREEN_LAYOUT;
        org.robolectric.Shadows.shadowOf(context.getPackageManager()).addOrUpdateActivity(info);
        ActivityController<GameDetailShellTest.Detail> controller = open(1f);
        try {
            GameDetailShellTest.Detail page = page(controller, 1f);
            assertNotNull("upright: the sheet", page.findViewById(R.id.detail_sheet));
            assertEquals(android.content.res.Configuration.ORIENTATION_PORTRAIT,
                    (int) org.robolectric.util.ReflectionHelpers.getField(page, "laidOutFor"));
            // Under 600 dp wide it is a phone's form on its side as well: no change of form lays it out again.
            RuntimeEnvironment.setQualifiers("+w560dp-h320dp-land");
            assertEquals(com.limelight.ui.GlassForm.PHONE, com.limelight.ui.GlassForm.of(RuntimeEnvironment.getApplication()));
            // Play waits for the PC to wake: laying the page out again would end that, so the turn waits for it.
            org.robolectric.util.ReflectionHelpers.setField(page, "playWhenReady", true);
            controller.configurationChange(RuntimeEnvironment.getApplication().getResources().getConfiguration());
            ShadowLooper.idleMainLooper(300, TimeUnit.MILLISECONDS);
            assertEquals("the wait holds the page as it is", android.content.res.Configuration.ORIENTATION_PORTRAIT,
                    (int) org.robolectric.util.ReflectionHelpers.getField(page, "laidOutFor"));
            assertTrue("and still runs", (boolean) org.robolectric.util.ReflectionHelpers.getField(page, "playWhenReady"));
            org.robolectric.util.ReflectionHelpers.callInstanceMethod(page, "cancelWake");
            ShadowLooper.idleMainLooper(300, TimeUnit.MILLISECONDS);
            assertEquals("it asked to be laid out for the side", android.content.res.Configuration.ORIENTATION_LANDSCAPE,
                    (int) org.robolectric.util.ReflectionHelpers.getField(page, "laidOutFor"));
        } finally {
            controller.pause().stop().destroy();
        }
    }

    private static int dimensionPixelSizeAttr(Context themed, int styleRes, int attr) {
        TypedArray a = themed.obtainStyledAttributes(styleRes, new int[] {attr});
        try {
            return a.getDimensionPixelSize(0, -1);
        } finally {
            a.recycle();
        }
    }

    private static float dimensionAttr(Context themed, int styleRes, int attr) {
        TypedArray a = themed.obtainStyledAttributes(styleRes, new int[] {attr});
        try {
            return a.getDimension(0, -1f);
        } finally {
            a.recycle();
        }
    }

    private static void assertDetailTitleLineHeight(GameDetailShellTest.Detail page) {
        TextView title = page.findViewById(R.id.detail_title);
        assertNotNull(title);
        float textSize = title.getTextSize();
        int lineHeight = title.getLineHeight();
        assertTrue("detail_title lineHeight " + lineHeight + " must clear textSize " + textSize + " * 1.15",
                lineHeight >= textSize * 1.15f);
        assertTrue("long title should wrap onto at least two lines", title.getLineCount() >= 2);
        int baselineStep = title.getLayout().getLineBaseline(1) - title.getLayout().getLineBaseline(0);
        assertTrue("wrapped title baseline step " + baselineStep + " must clear textSize " + textSize + " * 1.15",
                baselineStep >= textSize * 1.15f);
    }

    private static void assertStyleLineHeights(Context themed, int[] styles) {
        for (int styleRes : styles) {
            String name = themed.getResources().getResourceEntryName(styleRes);
            float textSize = dimensionAttr(themed, styleRes, android.R.attr.textSize);
            int androidLineHeight = dimensionPixelSizeAttr(themed, styleRes, android.R.attr.lineHeight);
            int compatLineHeight = dimensionPixelSizeAttr(themed, styleRes, androidx.appcompat.R.attr.lineHeight);
            assertTrue(name + " textSize must resolve", textSize > 0f);
            assertTrue(name + " android:lineHeight must resolve", androidLineHeight > 0);
            assertEquals(name + " android:lineHeight must match compat lineHeight", compatLineHeight, androidLineHeight);
            assertTrue(name + " lineHeight " + androidLineHeight + " must clear textSize " + textSize + " * 1.15",
                    androidLineHeight >= textSize * 1.15f);
        }
    }

    /** Regression (nightjar#319): portrait sheet title wraps with breathing room rather than inheriting LabelLarge's 20sp line height. */
    @Test
    @Config(qualifiers = "w360dp-h640dp-port-xhdpi")
    public void portraitDetailTitleResolvesNonOverlappingLineHeight() throws Exception {
        ActivityController<GameDetailShellTest.Detail> controller = open(1f);
        try {
            GameDetailShellTest.Detail page = page(controller, 1f);
            assertNotNull("portrait layout uses the sheet", page.findViewById(R.id.detail_sheet));
            assertDetailTitleLineHeight(page);
        } finally {
            controller.pause().stop().destroy();
        }
    }

    /** Regression (nightjar#319): landscape hero title wraps with 46sp line height rather than inheriting LabelLarge's 20sp. */
    @Test
    @Config(qualifiers = "w740dp-h336dp-land-xhdpi")
    public void landscapeDetailTitleResolvesNonOverlappingLineHeight() throws Exception {
        ActivityController<GameDetailShellTest.Detail> controller = open(1f);
        try {
            GameDetailShellTest.Detail page = page(controller, 1f);
            assertNull("landscape layout is not the portrait sheet", page.findViewById(R.id.detail_sheet));
            assertNotNull("landscape layout keeps the back pill", page.findViewById(R.id.detail_back));
            assertDetailTitleLineHeight(page);
        } finally {
            controller.pause().stop().destroy();
        }
    }

    /** Regression (nightjar#319): TV game detail title uses Display's 44sp line height rather than HeadlineLarge's 40sp. */
    @Test
    @Config(qualifiers = "w960dp-h540dp-land-television-xhdpi")
    public void tvDetailTitleResolvesNonOverlappingLineHeight() throws Exception {
        ActivityController<GameDetailShellTest.Detail> controller = open(1f);
        try {
            GameDetailShellTest.Detail page = page(controller, 1f);
            assertNull("TV layout has no back pill", page.findViewById(R.id.detail_back));
            assertDetailTitleLineHeight(page);
        } finally {
            controller.pause().stop().destroy();
        }
    }

    /** Regression (nightjar#319): TextAppearance.Nightjar.Glass.Hero and all Nightjar text styles set android:lineHeight for API 28+. */
    @Test
    public void heroAndNightjarTextStylesResolveMatchingAndroidLineHeight() {
        Context themed = new ContextThemeWrapper(context, R.style.AppTheme);
        int heroLineHeight = dimensionPixelSizeAttr(themed, R.style.TextAppearance_Nightjar_Glass_Hero, android.R.attr.lineHeight);
        int expectedHeroLineHeight = Math.round(TypedValue.applyDimension(
                TypedValue.COMPLEX_UNIT_SP, 46f, themed.getResources().getDisplayMetrics()));
        assertEquals("Hero android:lineHeight resolves 46sp", expectedHeroLineHeight, heroLineHeight);

        assertStyleLineHeights(themed, new int[] {
                R.style.TextAppearance_Nightjar_Glass_Section,
                R.style.TextAppearance_Nightjar_Glass_Tab,
                R.style.TextAppearance_Nightjar_Glass_Capsule,
                R.style.TextAppearance_Nightjar_Glass_Play,
                R.style.TextAppearance_Nightjar_Glass_Hero,
                R.style.TextAppearance_Nightjar_Glass_SheetTitle,
                R.style.TextAppearance_Nightjar_Display,
                R.style.TextAppearance_Nightjar_ScreenTitle,
                R.style.TextAppearance_Nightjar_Title,
                R.style.TextAppearance_Nightjar_Body,
                R.style.TextAppearance_Nightjar_Supporting,
                R.style.TextAppearance_Nightjar_Label,
                R.style.TextAppearance_Nightjar_Caption,
                R.style.TextAppearance_Nightjar_CardChip,
                R.style.TextAppearance_Nightjar_CardChip_Compact,
                R.style.TextAppearance_Nightjar_CardChip_Small,
                R.style.TextAppearance_Nightjar_TileCount,
                R.style.TextAppearance_Nightjar_TvChip,
                R.style.TextAppearance_Nightjar_TileName,
                R.style.TextAppearance_Nightjar_Tile,
                R.style.TextAppearance_Nightjar_StreamMenuTitle,
                R.style.TextAppearance_Nightjar_TileDetail,
        });
    }

    /** Regression (nightjar#319): TV text style overrides also resolve matching android:lineHeight values. */
    @Test
    @Config(qualifiers = "television")
    public void televisionTextStylesResolveMatchingAndroidLineHeight() {
        Context themed = new ContextThemeWrapper(context, R.style.DarkTheme);
        assertStyleLineHeights(themed, new int[] {
                R.style.TextAppearance_Nightjar_ScreenTitle,
                R.style.TextAppearance_Nightjar_Title,
                R.style.TextAppearance_Nightjar_Body,
                R.style.TextAppearance_Nightjar_Supporting,
                R.style.TextAppearance_Nightjar_Label,
                R.style.TextAppearance_Nightjar_Caption,
                R.style.TextAppearance_Nightjar_Tile,
                R.style.TextAppearance_Nightjar_TileDetail,
                R.style.TextAppearance_Nightjar_StreamMenuTitle,
                R.style.TextAppearance_Nightjar_Display,
        });
    }
}
