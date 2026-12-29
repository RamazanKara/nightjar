package com.limelight.grid;

import com.limelight.R;
import com.limelight.nvstream.http.NvApp;
import org.junit.Test;
import org.junit.runner.RunWith;
import org.robolectric.Robolectric;
import org.robolectric.RobolectricTestRunner;
import org.robolectric.annotation.Config;
import static org.junit.Assert.*;

@RunWith(RobolectricTestRunner.class)
@Config(sdk = 28, application = android.app.Application.class)
public class AppGridAdapterTest {
    @Test
    @Config(qualifiers = "w960dp-h540dp-television-xhdpi")
    public void smallTvCoversKeepTheirAspectRatioAndFillTheRoundedCard() {
        try (var controller = Robolectric.buildActivity(com.limelight.ui.UiNavigationTest.Screen.class).setup()) {
            for (boolean small : new boolean[] {false, true}) {
                com.limelight.ui.AdaptiveGridView grid = new com.limelight.ui.AdaptiveGridView(controller.get());
                grid.setColumnPolicy(false, small ? com.limelight.console.HomeView.Size.SMALL : com.limelight.console.HomeView.Size.MEDIUM);
                GenericGridAdapter<String> adapter = new GenericGridAdapter<>(controller.get(),
                        small ? R.layout.app_grid_item_small : R.layout.app_grid_item) {
                    @Override public void populateView(android.view.View parent, android.widget.ImageView image,
                            android.widget.ProgressBar progress, android.widget.TextView text, String item) {
                        // As AppGridAdapter has it on a TV, where the name is in the page's head.
                        parent.findViewById(R.id.grid_name).setVisibility(android.view.View.GONE);
                    }
                };
                adapter.itemList.add("Game");
                grid.setAdapter(adapter);
                grid.measure(android.view.View.MeasureSpec.makeMeasureSpec(1920, android.view.View.MeasureSpec.EXACTLY),
                        android.view.View.MeasureSpec.makeMeasureSpec(1080, android.view.View.MeasureSpec.EXACTLY));
                grid.layout(0, 0, 1920, 1080);
                assertEquals(small ? 9 : 7, grid.getNumColumns());
                // The cover fills its slot: no glow padding around it, and the frame rounds and clips it.
                android.view.View tile = grid.getChildAt(0);
                android.view.View cover = tile.findViewById(R.id.grid_image);
                assertEquals(tile.getWidth(), cover.getWidth());
                assertEquals(Math.round(cover.getWidth() * 3f / 2), cover.getHeight());
                assertEquals(cover.getHeight(), tile.getHeight());
            }
        }
    }

    /** A 1080p TV with overscan leaves a short grid: posters stay 2:3, and the small tiles stay the smaller. */
    @Test
    @Config(qualifiers = "w960dp-h540dp-television-xhdpi")
    public void smallTvTilesAreSmallerThanLargeOnesInAShortGrid() {
        try (var controller = Robolectric.buildActivity(com.limelight.ui.UiNavigationTest.Screen.class).setup()) {
            int[] artHeight = new int[2];
            int[] artWidth = new int[2];
            int[] columns = new int[2];
            for (boolean small : new boolean[] {false, true}) {
                com.limelight.ui.AdaptiveGridView grid = new com.limelight.ui.AdaptiveGridView(controller.get());
                grid.setColumnPolicy(false, small ? com.limelight.console.HomeView.Size.SMALL : com.limelight.console.HomeView.Size.MEDIUM);
                GenericGridAdapter<String> adapter = new GenericGridAdapter<>(controller.get(),
                        small ? R.layout.app_grid_item_small : R.layout.app_grid_item) {
                    @Override public void populateView(android.view.View parent, android.widget.ImageView image,
                            android.widget.ProgressBar progress, android.widget.TextView text, String item) { }
                };
                adapter.itemList.add("Game");
                grid.setAdapter(adapter);
                // 700 px = 350 dp tall, the height a 1080p TV leaves for the grid below its header.
                grid.measure(android.view.View.MeasureSpec.makeMeasureSpec(1920, android.view.View.MeasureSpec.EXACTLY),
                        android.view.View.MeasureSpec.makeMeasureSpec(700, android.view.View.MeasureSpec.EXACTLY));
                grid.layout(0, 0, 1920, 700);
                assertTrue(grid.hasShortViewport());
                android.view.View cover = grid.getChildAt(0).findViewById(R.id.grid_image);
                int i = small ? 1 : 0;
                artHeight[i] = cover.getHeight();
                artWidth[i] = cover.getWidth();
                columns[i] = grid.getNumColumns();
                assertEquals("a poster stays 2:3 in a short grid", Math.round(cover.getWidth() * 3f / 2), cover.getHeight());
            }
            assertTrue(artHeight[1] < artHeight[0]);
            assertTrue(artWidth[1] < artWidth[0]);
            assertTrue(columns[1] > columns[0]);
        }
    }

    @Test
    public void rebindingARecycledCardClearsWhatTheLastCoverLeftOnIt() {
        try (var controller = Robolectric.buildActivity(com.limelight.ui.UiNavigationTest.Screen.class).setup()) {
            android.view.View card = android.view.LayoutInflater.from(controller.get()).inflate(R.layout.app_grid_item, null);
            android.widget.ImageView cover = card.findViewById(R.id.grid_image);
            cover.setScaleType(android.widget.ImageView.ScaleType.FIT_XY);
            cover.setScaleX(1.3f);
            cover.setTranslationY(40);
            cover.setAlpha(0.2f);
            cover.startAnimation(new android.view.animation.AlphaAnimation(0, 1));
            GenericGridAdapter.resetRecycledState(card, cover, true);
            assertEquals(android.widget.ImageView.ScaleType.CENTER_CROP, cover.getScaleType());
            assertEquals(1f, cover.getScaleX(), 0);
            assertEquals(0f, cover.getTranslationY(), 0);
            assertEquals(1f, cover.getAlpha(), 0);
            assertNull(cover.getAnimation());
        }
    }

    @Test
    public void rebindingAComputerCardKeepsItsOwnScaleType() {
        try (var controller = Robolectric.buildActivity(com.limelight.ui.UiNavigationTest.Screen.class).setup()) {
            android.view.View card = android.view.LayoutInflater.from(controller.get()).inflate(R.layout.pc_grid_item, null);
            android.widget.ImageView cover = card.findViewById(R.id.grid_image);
            android.widget.ImageView.ScaleType own = cover.getScaleType();
            GenericGridAdapter.resetRecycledState(card, cover, false);
            assertEquals(own, cover.getScaleType());
        }
    }

    @Test
    public void remoteTilesDescribeTheirRole() {
        NvApp monitor = new NvApp("Monitor", 2147483505, false);
        NvApp input = new NvApp("Input", 2147483506, false);
        assertEquals(R.string.role_view_only, AppGridAdapter.roleLabel(monitor));
        assertEquals(R.string.role_input_only, AppGridAdapter.roleLabel(input));
        assertEquals(0, AppGridAdapter.roleLabel(new NvApp("Game", 10, false)));
    }

    @Test
    public void endRoleTilesDescribeTheActionRatherThanAStream() {
        assertEquals(R.string.stream_end_monitor,
                AppGridAdapter.roleLabel(new NvApp("End monitor", 2147483502, false)));
        assertEquals(R.string.stream_end_input,
                AppGridAdapter.roleLabel(new NvApp("End input", 2147483503, false)));
    }

    /** A TV library of {@code count} large posters in an 864 dp wide grid that has the focus. */
    private static com.limelight.ui.AdaptiveGridView posterGrid(android.app.Activity screen, int count, int heightPx) {
        com.limelight.ui.AdaptiveGridView grid = new com.limelight.ui.AdaptiveGridView(screen);
        grid.setColumnPolicy(false, com.limelight.console.HomeView.Size.MEDIUM);
        // The TV library's own padding at xhdpi; the last row ends above it.
        grid.setPadding(0, 32, 0, 64);
        grid.setClipToPadding(false);
        GenericGridAdapter<String> adapter = new GenericGridAdapter<>(screen, R.layout.app_grid_item) {
            @Override public void populateView(android.view.View parent, android.widget.ImageView image,
                    android.widget.ProgressBar progress, android.widget.TextView text, String item) { }
        };
        for (int i = 0; i < count; i++) adapter.itemList.add("Game " + i);
        grid.setAdapter(adapter);
        // The reveal after a key only runs on a grid that is attached.
        android.widget.FrameLayout container = new android.widget.FrameLayout(screen);
        container.addView(grid, new android.widget.FrameLayout.LayoutParams(1728, heightPx));
        screen.setContentView(container);
        layout(grid, heightPx);
        assertEquals(7, grid.getNumColumns());
        assertTrue(grid.requestFocusFromTouch());
        grid.setSelection(0);
        layout(grid, heightPx);
        return grid;
    }

    /** 1728 px = 864 dp: a 960 dp TV less its 24 dp overscan on each side. */
    private static void layout(android.view.View grid, int heightPx) {
        grid.measure(android.view.View.MeasureSpec.makeMeasureSpec(1728, android.view.View.MeasureSpec.EXACTLY),
                android.view.View.MeasureSpec.makeMeasureSpec(heightPx, android.view.View.MeasureSpec.EXACTLY));
        grid.layout(0, 0, 1728, heightPx);
    }

    private static void key(com.limelight.ui.AdaptiveGridView grid, int keyCode, int repeat) {
        long now = android.os.SystemClock.uptimeMillis();
        grid.onKeyDown(keyCode, new android.view.KeyEvent(now, now, android.view.KeyEvent.ACTION_DOWN, keyCode, repeat));
        // The grid scrolls a row into view with a short smooth scroll; let it finish.
        org.robolectric.shadows.ShadowLooper.idleMainLooper(1, java.util.concurrent.TimeUnit.SECONDS);
        layout(grid, grid.getHeight());
        org.robolectric.shadows.ShadowLooper.idleMainLooper(1, java.util.concurrent.TimeUnit.SECONDS);
    }

    @Test
    @Config(qualifiers = "w960dp-h540dp-television-xhdpi")
    public void theFocusedPosterIsWhollyInViewAfterFourDownPresses() {
        try (var controller = Robolectric.buildActivity(com.limelight.ui.UiNavigationTest.Screen.class).setup().visible()) {
            com.limelight.ui.AdaptiveGridView grid = posterGrid(controller.get(), 40, 700);
            for (int i = 0; i < 4; i++) {
                key(grid, android.view.KeyEvent.KEYCODE_DPAD_DOWN, 0);
                android.view.View card = grid.getSelectedView();
                assertEquals(7 * (i + 1), grid.getSelectedItemPosition());
                // The card grows by its focus scale around its centre: that growth has to fit as well.
                int growth = (int) Math.ceil(0.12f * card.getHeight() / 2);
                assertTrue("press " + (i + 1) + ": top " + card.getTop() + " growth " + growth, card.getTop() - growth >= 0);
                assertTrue("press " + (i + 1) + ": bottom " + card.getBottom() + " of " + grid.getHeight(),
                        card.getBottom() + growth <= grid.getHeight());
            }
        }
    }

    /** The dot in the foot's end corner, the role in the start corner: the art's title stays clear, and no card carries a label or a button. */
    @Test
    @Config(qualifiers = "w960dp-h540dp-television-xhdpi")
    public void aTileIsOnlyItsArtWithTheDotAndTheRoleInTheFootCorners() {
        try (var controller = Robolectric.buildActivity(com.limelight.ui.UiNavigationTest.Screen.class).setup().visible()) {
            float dp = controller.get().getResources().getDisplayMetrics().density;
            int[][] cases = {{R.layout.app_grid_item, 112}, {R.layout.app_grid_item_small, 88}};
            for (int[] c : cases) {
                android.view.View root = android.view.LayoutInflater.from(controller.get()).inflate(c[0], null);
                String name = controller.get().getResources().getResourceEntryName(c[0]);
                assertNull(name, root.findViewById(R.id.grid_more));
                android.widget.TextView status = root.findViewById(R.id.grid_status);
                android.widget.TextView role = root.findViewById(R.id.grid_role);
                status.setVisibility(android.view.View.VISIBLE);
                role.setText("A very long role label that would otherwise run past the poster");
                role.setVisibility(android.view.View.VISIBLE);
                android.view.View art = root.findViewById(R.id.grid_image);
                ((android.view.View) art.getParent()).getLayoutParams().height = Math.round(c[1] * dp * 3f / 2);
                root.measure(android.view.View.MeasureSpec.makeMeasureSpec(Math.round(c[1] * dp), android.view.View.MeasureSpec.EXACTLY),
                        android.view.View.MeasureSpec.makeMeasureSpec(0, android.view.View.MeasureSpec.UNSPECIFIED));
                root.layout(0, 0, root.getMeasuredWidth(), root.getMeasuredHeight());
                assertSame(name, art.getParent(), status.getParent());
                assertTrue(name + ": the dot is in the end corner", status.getRight() <= art.getRight() && status.getLeft() > art.getWidth() / 2);
                assertTrue(name + ": the dot is at the foot", status.getTop() > art.getHeight() / 2 && status.getBottom() <= art.getBottom());
                assertTrue(name + ": a long role ends inside the art", role.getRight() <= art.getRight());
                assertTrue(name + ": the role is clear of the art's middle", role.getTop() > art.getHeight() / 2);
            }
        }
    }

    /** German role chips on 1080p TV library cards (both normal 108 dp and compact 80 dp) fit without truncation (04_apps). */
    @Test
    @Config(qualifiers = "de-rDE-w960dp-h540dp-television-xhdpi")
    @org.robolectric.annotation.GraphicsMode(org.robolectric.annotation.GraphicsMode.Mode.NATIVE)
    public void germanRoleChipsFitWithoutEllipsisOnTvCards() {
        assertRoleChipsFitWithoutEllipsisOnTvCards("de-rDE");
    }

    /** All 15 Tier-1 locales' role chips fit without ellipsis on real 1080p TV normal (108 dp) and small (80 dp) cards. */
    @Test
    @Config(qualifiers = "w960dp-h540dp-television-xhdpi")
    @org.robolectric.annotation.GraphicsMode(org.robolectric.annotation.GraphicsMode.Mode.NATIVE)
    public void allLocaleRoleChipsFitWithoutEllipsisOnTvCards() {
        String[] locales = {"en-rUS", "de-rDE", "es-rES", "fr-rFR", "it-rIT", "ja-rJP", "ko-rKR",
                "pl-rPL", "pt-rBR", "ru-rRU", "tr-rTR", "uk-rUA", "vi-rVN", "zh-rCN", "zh-rTW"};
        for (String locale : locales) {
            assertRoleChipsFitWithoutEllipsisOnTvCards(locale);
        }
    }

    private static void assertRoleChipsFitWithoutEllipsisOnTvCards(String localeTag) {
        try (var controller = Robolectric.buildActivity(com.limelight.ui.UiNavigationTest.Screen.class).setup().visible()) {
            android.app.Activity base = controller.get();
            android.content.res.Configuration config = new android.content.res.Configuration(base.getResources().getConfiguration());
            String[] parts = localeTag.split("-r");
            java.util.Locale locale = parts.length == 2 ? new java.util.Locale(parts[0], parts[1]) : new java.util.Locale(parts[0]);
            config.setLocale(locale);
            android.content.Context localized = new android.view.ContextThemeWrapper(
                    base.createConfigurationContext(config), base.getTheme());
            float dp = localized.getResources().getDisplayMetrics().density;
            // Real 1080p TV grid widths inside 48dp overscan & 18dp gaps: (864 - 6*18)/7 = 108dp, (864 - 8*18)/9 = 80dp.
            int[][] cases = {{R.layout.app_grid_item, 108, 12}, {R.layout.app_grid_item_small, 80, 10}};
            int[] roles = {R.string.role_view_only, R.string.role_input_only};
            for (int[] c : cases) {
                int iconPx = Math.round(c[2] * dp);
                for (int roleRes : roles) {
                    android.view.View root = android.view.LayoutInflater.from(localized).inflate(c[0], null);
                    android.widget.TextView role = root.findViewById(R.id.grid_role);
                    role.setText(roleRes);
                    android.graphics.drawable.Drawable icon = androidx.core.content.ContextCompat.getDrawable(
                            localized, roleRes == R.string.role_view_only ? R.drawable.ic_remote_monitor : R.drawable.ic_input_only);
                    icon.setBounds(0, 0, iconPx, iconPx);
                    role.setCompoundDrawablesRelative(icon, null, null, null);
                    role.setVisibility(android.view.View.VISIBLE);
                    android.view.View frame = root.findViewById(R.id.console_cover_frame);
                    frame.getLayoutParams().height = Math.round(c[1] * dp * 3f / 2);
                    root.measure(android.view.View.MeasureSpec.makeMeasureSpec(Math.round(c[1] * dp), android.view.View.MeasureSpec.EXACTLY),
                            android.view.View.MeasureSpec.makeMeasureSpec(0, android.view.View.MeasureSpec.UNSPECIFIED));
                    root.layout(0, 0, root.getMeasuredWidth(), root.getMeasuredHeight());
                    assertNotNull(role.getLayout());
                    assertEquals(localeTag + " \"" + localized.getString(roleRes) + "\" truncated on " + c[1] + "dp card",
                            0, role.getLayout().getEllipsisCount(0));
                }
            }
        }
    }

    /** At 2x a chip's word was cut top and bottom: the pill grows with it, and at normal type keeps its height. */
    @Test
    @Config(qualifiers = "w960dp-h540dp-television-xhdpi")
    @org.robolectric.annotation.GraphicsMode(org.robolectric.annotation.GraphicsMode.Mode.NATIVE)
    public void aRoleChipGrowsWithTheReadersType() {
        try {
            for (float type : new float[] {1f, 1.3f, 2f}) {
                org.robolectric.RuntimeEnvironment.setFontScale(type);
                android.content.Context context = new android.view.ContextThemeWrapper(
                        org.robolectric.RuntimeEnvironment.getApplication(), R.style.AppTheme);
                float dp = context.getResources().getDisplayMetrics().density;
                int[][] cases = {{R.layout.app_grid_item, 24}, {R.layout.app_grid_item_small, 20}};
                for (int[] c : cases) {
                    android.widget.TextView role = android.view.LayoutInflater.from(context).inflate(c[0], null).findViewById(R.id.grid_role);
                    role.setText(R.string.role_view_only);
                    int free = android.view.View.MeasureSpec.makeMeasureSpec(0, android.view.View.MeasureSpec.UNSPECIFIED);
                    role.measure(free, free);
                    assertTrue("the word is whole at " + type, role.getMeasuredHeight() >= role.getLayout().getHeight());
                    if (type == 1f) assertEquals(Math.round(c[1] * dp), role.getMeasuredHeight());
                }
            }
        } finally {
            org.robolectric.RuntimeEnvironment.setFontScale(1f);
        }
    }

    /** "Remote Monitor" had its second line under "View only". A card that comes back without a role has its title at the foot again. */
    @Test
    @Config(qualifiers = "w960dp-h540dp-television-xhdpi")
    @org.robolectric.annotation.GraphicsMode(org.robolectric.annotation.GraphicsMode.Mode.NATIVE)
    public void aCoverWithoutArtHasItsTitleOverTheRoleChip() {
        try (var controller = Robolectric.buildActivity(com.limelight.ui.UiNavigationTest.Screen.class).setup()) {
            com.limelight.nvstream.http.ComputerDetails computer = new com.limelight.nvstream.http.ComputerDetails();
            computer.uuid = "adapter-host";
            computer.name = "PC";
            AppGridAdapter adapter = new AppGridAdapter(controller.get(), computer, "test", false);
            org.robolectric.util.ReflectionHelpers.setField(adapter, "loader",
                    new com.limelight.grid.assets.CachedAppAssetLoader(computer, 1, null,
                            new com.limelight.grid.assets.MemoryAssetLoader(), null, null) {
                        @Override public void queueCacheLoad(NvApp app) { }
                        @Override public boolean populateImageView(NvApp app, android.widget.ImageView image, android.widget.TextView text) {
                            text.setText(app.getAppName());
                            text.setVisibility(android.view.View.VISIBLE);
                            return true;
                        }
                    });
            android.view.View card = android.view.LayoutInflater.from(controller.get()).inflate(R.layout.app_grid_item_small, null);
            android.widget.TextView tile = card.findViewById(R.id.grid_text), role = card.findViewById(R.id.grid_role);
            int width = Math.round(80 * card.getResources().getDisplayMetrics().density);
            card.findViewById(R.id.console_cover_frame).getLayoutParams().height = width * 3 / 2;
            for (NvApp app : new NvApp[] {new NvApp("Remote Monitor", 2147483505, false), new NvApp("Game", 10, false)}) {
                adapter.populateView(card, card.findViewById(R.id.grid_image), null, tile, new com.limelight.AppView.AppObject(app));
                card.measure(android.view.View.MeasureSpec.makeMeasureSpec(width, android.view.View.MeasureSpec.EXACTLY),
                        android.view.View.MeasureSpec.makeMeasureSpec(0, android.view.View.MeasureSpec.UNSPECIFIED));
                card.layout(0, 0, width, card.getMeasuredHeight());
                int foot = tile.getHeight() - tile.getPaddingBottom();
                if (AppGridAdapter.roleLabel(app) != 0) {
                    assertTrue("the title ends at " + foot + ", the chip starts at " + role.getTop(), foot <= role.getTop());
                    assertTrue("the title has its lines", tile.getLayout().getHeight() <= foot - tile.getPaddingTop());
                } else {
                    assertEquals("the same inset all round", tile.getPaddingLeft(), tile.getPaddingBottom());
                }
            }
        }
    }

    /** The grid keeps focus and moves a selection: the card with the selection lifts and rings, and only while the grid has focus. */
    @Test
    @Config(qualifiers = "w960dp-h540dp-television-xhdpi")
    public void theSelectedCoverShowsFocusOnlyWhileTheGridHasIt() {
        try (var controller = Robolectric.buildActivity(com.limelight.ui.UiNavigationTest.Screen.class).setup().visible()) {
            com.limelight.ui.AdaptiveGridView grid = posterGrid(controller.get(), 20, 700);
            com.limelight.ui.GridCover first = (com.limelight.ui.GridCover) grid.getSelectedView();
            key(grid, android.view.KeyEvent.KEYCODE_DPAD_RIGHT, 0);
            com.limelight.ui.GridCover second = (com.limelight.ui.GridCover) grid.getSelectedView();
            assertNotSame(first, second);
            assertTrue("the new card shows focus", org.robolectric.util.ReflectionHelpers.<Boolean>callInstanceMethod(second, "showsFocus"));
            assertFalse("the old card does not", org.robolectric.util.ReflectionHelpers.<Boolean>callInstanceMethod(first, "showsFocus"));
            android.view.View other = new android.view.View(controller.get());
            other.setFocusable(true);
            other.setFocusableInTouchMode(true);
            ((android.view.ViewGroup) grid.getParent()).addView(other, new android.widget.FrameLayout.LayoutParams(10, 10));
            layout(grid, grid.getHeight());
            assertTrue(other.requestFocus());
            assertFalse("focus left the grid", org.robolectric.util.ReflectionHelpers.<Boolean>callInstanceMethod(second, "showsFocus"));
        }
    }

    @Test
    @Config(qualifiers = "w960dp-h540dp-television-xhdpi")
    public void aHeldKeyPutsEachCardStraightIntoItsFinalFocusState() {
        try (var controller = Robolectric.buildActivity(com.limelight.ui.UiNavigationTest.Screen.class).setup().visible()) {
            com.limelight.ui.AdaptiveGridView grid = posterGrid(controller.get(), 20, 700);
            android.view.View first = grid.getSelectedView();
            float lift = androidx.core.content.res.ResourcesCompat.getFloat(controller.get().getResources(), R.dimen.nj_focus_scale_cover_tv);
            key(grid, android.view.KeyEvent.KEYCODE_DPAD_RIGHT, 1);
            assertEquals(1, grid.getSelectedItemPosition());
            assertEquals("the new card is already scaled", lift, grid.getSelectedView().getScaleX(), 0.001f);
            assertEquals("the old card is already at rest", 1f, first.getScaleX(), 0.001f);
            key(grid, android.view.KeyEvent.KEYCODE_DPAD_RIGHT, 2);
            assertEquals(2, grid.getSelectedItemPosition());
            assertEquals(lift, grid.getSelectedView().getScaleX(), 0.001f);
            assertEquals(1f, grid.getChildAt(1).getScaleX(), 0.001f);
        }
    }

    /** A card that left the screen mid-glide or mid-rise comes back as a still, opaque card. */
    @Test
    @Config(qualifiers = "w960dp-h540dp-television-xhdpi")
    public void aRecycledCardForgetsTheGlideAndTheRiseItWasLeftIn() {
        try (var controller = Robolectric.buildActivity(com.limelight.ui.UiNavigationTest.Screen.class).setup()) {
            android.view.View card = android.view.LayoutInflater.from(controller.get()).inflate(R.layout.app_grid_item, null);
            card.setTranslationY(37f);
            card.setAlpha(0.2f);
            GenericGridAdapter.resetRecycledState(card, card.findViewById(R.id.grid_image), true);
            assertEquals(0f, card.getTranslationY(), 0f);
            assertEquals(1f, card.getAlpha(), 0f);
        }
    }

    /** The key moves the selection in onKeyDown itself, and the launch fires in the key-up that follows it. */
    @Test
    @Config(qualifiers = "w960dp-h540dp-television-xhdpi")
    public void theSelectionMovesInsideOnKeyDownAndTheLaunchFiresInTheSameKeyUp() {
        try (var controller = Robolectric.buildActivity(com.limelight.ui.UiNavigationTest.Screen.class).setup().visible()) {
            com.limelight.ui.AdaptiveGridView grid = posterGrid(controller.get(), 20, 700);
            int[] launched = {-1};
            grid.setOnItemClickListener((parent, view, position, id) -> launched[0] = position);

            long now = android.os.SystemClock.uptimeMillis();
            grid.dispatchKeyEvent(new android.view.KeyEvent(now, now, android.view.KeyEvent.ACTION_DOWN,
                    android.view.KeyEvent.KEYCODE_DPAD_RIGHT, 0));
            assertEquals("the selection is already on the next card when the key-down returns", 1, grid.getSelectedItemPosition());
            grid.dispatchKeyEvent(new android.view.KeyEvent(now, now, android.view.KeyEvent.ACTION_UP,
                    android.view.KeyEvent.KEYCODE_DPAD_RIGHT, 0));
            assertEquals(-1, launched[0]);
            layout(grid, grid.getHeight());

            grid.dispatchKeyEvent(new android.view.KeyEvent(now, now, android.view.KeyEvent.ACTION_DOWN,
                    android.view.KeyEvent.KEYCODE_DPAD_CENTER, 0));
            assertEquals("a press does not launch", -1, launched[0]);
            grid.dispatchKeyEvent(new android.view.KeyEvent(now, now, android.view.KeyEvent.ACTION_UP,
                    android.view.KeyEvent.KEYCODE_DPAD_CENTER, 0));
            assertEquals("the key-up launches the selected card", 1, launched[0]);
        }
    }

    @Test
    public void searchAndHiddenTogglesFilterWithoutRedundantNotifications() {
        try (var controller = Robolectric.buildActivity(com.limelight.ui.UiNavigationTest.Screen.class).setup()) {
            com.limelight.nvstream.http.ComputerDetails computer = new com.limelight.nvstream.http.ComputerDetails();
            computer.uuid = "adapter-host";
            computer.name = "PC";
            AppGridAdapter adapter = new AppGridAdapter(controller.get(),
                    computer, "test", false);
            org.robolectric.util.ReflectionHelpers.setField(adapter, "loader",
                    new com.limelight.grid.assets.CachedAppAssetLoader(computer, 1, null,
                            new com.limelight.grid.assets.MemoryAssetLoader(), null, null) {
                        @Override public void queueCacheLoad(NvApp app) { }
                    });
            adapter.addApp(new com.limelight.AppView.AppObject(new NvApp("Pokémon", 1, false)));
            adapter.addApp(new com.limelight.AppView.AppObject(new NvApp("Alpha", 2, false)));
            adapter.updateHiddenApps(java.util.Collections.singleton(1), true);
            adapter.notifyDataSetChanged();
            assertEquals(1, adapter.getCount());
            assertEquals("Alpha", ((com.limelight.AppView.AppObject) adapter.getItem(0)).app.getAppName());

            int[] changes = {0};
            adapter.registerDataSetObserver(new android.database.DataSetObserver() {
                @Override public void onChanged() { changes[0]++; }
            });

            adapter.setShowHiddenApps(false);
            adapter.setSearchQuery("   ");
            assertEquals("unchanged visibility and empty search must not re-notify", 0, changes[0]);

            adapter.setShowHiddenApps(true);
            assertEquals(1, changes[0]);
            assertEquals(2, adapter.getCount());

            adapter.setSearchQuery("pokemon");
            assertEquals(2, changes[0]);
            assertEquals(1, adapter.getCount());
            assertEquals("Pokémon", ((com.limelight.AppView.AppObject) adapter.getItem(0)).app.getAppName());

            adapter.setSearchQuery("POKÉMON ");
            assertEquals("normalized identical search must not re-notify", 2, changes[0]);

            adapter.clear();
            assertEquals(0, adapter.getCount());
        }
    }

    @Test
    public void addAppsBatchesAdditionsSortingAndNotifyingOnce() {
        try (var controller = Robolectric.buildActivity(com.limelight.ui.UiNavigationTest.Screen.class).setup()) {
            com.limelight.nvstream.http.ComputerDetails computer = new com.limelight.nvstream.http.ComputerDetails();
            computer.uuid = "batch-host";
            computer.name = "PC";
            AppGridAdapter adapter = new AppGridAdapter(controller.get(),
                    computer, "test", false);
            org.robolectric.util.ReflectionHelpers.setField(adapter, "loader",
                    new com.limelight.grid.assets.CachedAppAssetLoader(computer, 1, null,
                            new com.limelight.grid.assets.MemoryAssetLoader(), null, null) {
                        @Override public void queueCacheLoad(NvApp app) { }
                    });
            adapter.updateHiddenApps(java.util.Collections.singleton(5), true);

            int[] notifications = {0};
            adapter.registerDataSetObserver(new android.database.DataSetObserver() {
                @Override public void onChanged() { notifications[0]++; }
            });

            java.util.List<com.limelight.AppView.AppObject> batch = new java.util.ArrayList<>();
            for (int i = 200; i >= 1; i--) {
                NvApp app = new NvApp(String.format(java.util.Locale.ROOT, "Game %03d", i), i, false);
                batch.add(new com.limelight.AppView.AppObject(app));
            }
            adapter.addApps(batch);

            assertEquals("addApps must notify observers once for the entire batch", 1, notifications[0]);
            assertEquals(199, adapter.getCount());
            assertEquals("Game 001", ((com.limelight.AppView.AppObject) adapter.getItem(0)).app.getAppName());
            assertEquals("Game 200", ((com.limelight.AppView.AppObject) adapter.getItem(198)).app.getAppName());
        }
    }
}
