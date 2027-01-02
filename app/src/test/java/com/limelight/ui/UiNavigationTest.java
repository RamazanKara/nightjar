package com.limelight.ui;

import android.app.Application;
import android.content.Intent;
import android.os.Bundle;
import android.view.InputDevice;
import android.view.KeyEvent;
import android.view.View;
import android.view.ViewGroup;
import android.widget.ArrayAdapter;
import android.widget.BaseAdapter;
import android.widget.EditText;
import android.widget.FrameLayout;
import android.widget.GridView;
import android.widget.ListView;

import androidx.appcompat.app.AppCompatActivity;

import com.limelight.R;
import com.limelight.preferences.AddComputerManually;
import com.limelight.preferences.ControllerMappingActivity;
import com.limelight.preferences.StreamSettings;

import org.junit.Test;
import org.junit.runner.RunWith;
import org.robolectric.Robolectric;
import org.robolectric.Shadows;
import org.robolectric.android.controller.ActivityController;
import org.robolectric.annotation.Config;
import org.robolectric.shadows.ShadowDialog;

import java.util.concurrent.atomic.AtomicInteger;

import static org.junit.Assert.*;

@RunWith(org.robolectric.RobolectricTestRunner.class)
@Config(sdk = 28, application = Application.class,
        shadows = com.limelight.PcViewLifecycleTest.NoNativeMoonBridge.class,
        instrumentedPackages = "com.limelight.nvstream.jni")
public class UiNavigationTest {
    public static class Screen extends AppCompatActivity {
        @Override protected void onCreate(Bundle state) {
            setTheme(R.style.AppTheme);
            super.onCreate(state);
            setContentView(new FrameLayout(this));
        }
    }

    private static void layout(AppCompatActivity activity) {
        layout(activity, 1000, 800);
    }

    private static void layout(AppCompatActivity activity, int width, int height) {
        View root = activity.findViewById(android.R.id.content);
        root.measure(View.MeasureSpec.makeMeasureSpec(width, View.MeasureSpec.EXACTLY),
                View.MeasureSpec.makeMeasureSpec(height, View.MeasureSpec.EXACTLY));
        root.layout(0, 0, width, height);
    }

    @Test
    public void computerCardLeavesTapsAndLongPressesToTheGrid() {
        ActivityController<Screen> controller = Robolectric.buildActivity(Screen.class).setup().visible();
        try {
            Screen screen = controller.get();
            View card = screen.getLayoutInflater().inflate(R.layout.pc_grid_item, new FrameLayout(screen), false);
            // Chip turns itself focusable when its text is set; GridView ignores item touches on cards with a focusable child.
            ((android.widget.TextView) card.findViewById(R.id.grid_status)).setText(R.string.pc_status_not_paired);
            assertFalse(card.hasExplicitFocusable());
        } finally {
            controller.pause().stop().destroy();
        }
    }

    /** Only a form with cards has rows side by side. */
    @Test
    @Config(qualifiers = "w960dp-h540dp-land-television-xhdpi")
    public void computerUpdateNoticeDoesNotOverlapTheNextGridRow() {
        ActivityController<Screen> controller = Robolectric.buildActivity(Screen.class).setup().visible();
        try {
            Screen screen = controller.get();
            android.content.SharedPreferences updates = screen.getSharedPreferences("host_update_state", 0);
            updates.edit().putString("latest_version", "2.5.11").apply();
            com.limelight.grid.PcGridAdapter adapter = new com.limelight.grid.PcGridAdapter(screen,
                    new com.limelight.preferences.PreferenceConfiguration());
            for (String name : new String[] {"Desk", "Laptop", "Studio"}) {
                com.limelight.nvstream.http.ComputerDetails details = new com.limelight.nvstream.http.ComputerDetails();
                details.name = name;
                details.state = com.limelight.nvstream.http.ComputerDetails.State.OFFLINE;
                if (name.equals("Desk")) {
                    details.caps = org.robolectric.util.ReflectionHelpers.callStaticMethod(
                            com.limelight.nvstream.http.HostCapabilities.class, "fromServerInfo",
                            org.robolectric.util.ReflectionHelpers.ClassParameter.from(String.class,
                                    "<root><RustHostVersion>2.5.10</RustHostVersion></root>"));
                }
                adapter.addComputer(new com.limelight.PcView.ComputerObject(details));
            }
            GridView grid = new GridView(screen);
            grid.setNumColumns(2);
            grid.setVerticalSpacing(8);
            grid.setAdapter(adapter);
            screen.setContentView(grid);
            layout(screen);
            assertEquals(3, grid.getChildCount());
            assertTrue("the next row clears the card with an update", grid.getChildAt(2).getTop() >=
                    Math.max(grid.getChildAt(0).getBottom(), grid.getChildAt(1).getBottom()) + 8);
            assertTrue(grid.getChildAt(0).getContentDescription().toString().contains("2.5.11"));
            assertFalse(grid.getChildAt(1).getContentDescription().toString().contains("2.5.11"));

            updates.edit().clear().apply();
            adapter.notifyDataSetChanged();
            layout(screen);
            assertEquals(View.GONE, grid.getChildAt(0).findViewById(R.id.grid_update).getVisibility());
            assertEquals(View.GONE, grid.getChildAt(1).findViewById(R.id.grid_update).getVisibility());
        } finally {
            controller.pause().stop().destroy();
        }
    }

    @Test
    public void manualHostEntryHasMatchingKeyboardAndAccessibilityOrder() {
        ActivityController<Screen> controller = Robolectric.buildActivity(Screen.class).setup().visible();
        try {
            Screen screen = controller.get();
            screen.setContentView(R.layout.activity_add_computer_manually);
            TopAppBar.setNavigation(TopAppBar.configure(screen, R.id.add_pc_toolbar, "Add PC", 0),
                    R.drawable.ic_close, android.R.string.cancel, R.id.add_pc_back, v -> { });
            layout(screen);
            View back = screen.findViewById(R.id.add_pc_back);
            View address = screen.findViewById(R.id.hostTextView);
            View add = screen.findViewById(R.id.addPcButton);
            assertSame(address, back.focusSearch(View.FOCUS_FORWARD));
            assertSame(add, address.focusSearch(View.FOCUS_FORWARD));
            assertSame(address, add.focusSearch(View.FOCUS_UP));
            assertEquals(back.getId(), address.getAccessibilityTraversalAfter());
            assertEquals(address.getId(), add.getAccessibilityTraversalAfter());
        } finally {
            controller.pause().stop().destroy();
        }
    }

    @Test
    public void emptyLibraryAndAppGridCanReturnToTheirHeaders() {
        ActivityController<Screen> controller = Robolectric.buildActivity(Screen.class).setup().visible();
        try {
            Screen screen = controller.get();
            screen.setContentView(R.layout.activity_pc_view);
            layout(screen);
            View add = screen.findViewById(R.id.discovery_add);
            View help = screen.findViewById(R.id.discovery_help);
            // Help sits beside Add, or under it on a narrow page; the transfer card comes below both.
            View transfer = screen.findViewById(R.id.first_run_transfer_action);
            boolean wrapped = help.getTop() > add.getTop();
            assertSame("wrapped " + wrapped, wrapped ? help : transfer, add.focusSearch(View.FOCUS_DOWN));
            assertSame("wrapped " + wrapped, add, help.focusSearch(wrapped ? View.FOCUS_UP : View.FOCUS_LEFT));
            assertSame(transfer, help.focusSearch(View.FOCUS_DOWN));
            assertEquals(add.getId(), help.getAccessibilityTraversalAfter());

            screen.setContentView(R.layout.activity_app_view);
            FrameLayout container = screen.findViewById(R.id.appFragmentContainer);
            screen.getLayoutInflater().inflate(R.layout.app_grid_view, container);
            GridView grid = screen.findViewById(R.id.fragmentView);
            grid.setAdapter(new ArrayAdapter<>(screen, android.R.layout.simple_list_item_1,
                    new String[] {"One", "Two", "Three"}));
            layout(screen);
            // The page puts the grid under its head (AppViewChrome.place); the way there is by place, with no ids to name it.
            View header = screen.findViewById(R.id.library_games_header);
            assertTrue(header.getHeight() > 0);
            ((ViewGroup.MarginLayoutParams) container.getLayoutParams()).topMargin = header.getHeight();
            container.requestLayout();
            layout(screen);
            assertSame(grid, screen.findViewById(R.id.library_refresh).focusSearch(View.FOCUS_DOWN));
            assertSame(grid, screen.findViewById(R.id.library_options).focusSearch(View.FOCUS_DOWN));
        } finally {
            controller.pause().stop().destroy();
        }
    }

    // Nightjar #81: a pad's Y the grid leaves alone reaches it again as Space, which presses a card.
    @Test
    public void aGridWithNothingToOpenStillTakesThePadsY() {
        ActivityController<Screen> controller = Robolectric.buildActivity(Screen.class).setup().visible();
        try {
            Screen screen = controller.get();
            GridView grid = new GridView(screen);
            grid.setAdapter(new ArrayAdapter<>(screen, android.R.layout.simple_list_item_1, new String[] {"One", "Two"}));
            AtomicInteger clicked = new AtomicInteger();
            grid.setOnItemClickListener((parent, view, position, id) -> clicked.incrementAndGet());
            // No options to open on this grid: the branch that used to hand Y back to Android.
            UiNavigation.bindGrid(grid);
            screen.setContentView(grid);
            grid.requestFocus();
            layout(screen);
            assertTrue(grid.isFocused());
            for (int action : new int[] {KeyEvent.ACTION_DOWN, KeyEvent.ACTION_UP}) {
                assertTrue(grid.dispatchKeyEvent(new KeyEvent(action, KeyEvent.KEYCODE_BUTTON_Y)));
                // Menu has its own meaning on a screen without options, and stays the screen's.
                assertFalse(grid.dispatchKeyEvent(new KeyEvent(action, KeyEvent.KEYCODE_MENU)));
            }
            assertEquals("Y never presses a card", 0, clicked.get());
        } finally {
            controller.pause().stop().destroy();
        }
    }

    // Nightjar #81: an "All" tile or a Settings row has no Y hint. A Y the page leaves alone must count as taken, or
    // Android sends it again as Space and presses the focused item.
    @Test
    public void aPadsYThatNothingOnThePageTakesIsSwallowed() {
        ActivityController<Screen> controller = Robolectric.buildActivity(Screen.class).setup().visible();
        try {
            Screen screen = controller.get();
            for (int action : new int[] {KeyEvent.ACTION_DOWN, KeyEvent.ACTION_UP}) {
                assertTrue(UiNavigation.handleKey(screen, new KeyEvent(action, KeyEvent.KEYCODE_BUTTON_Y)));
                // Y has no shortcut of its own: nothing opens.
                assertNull(Shadows.shadowOf(screen).getNextStartedActivity());
                // The keys the pad's Y must not stand in for stay with the page.
                assertFalse(UiNavigation.handleKey(screen, new KeyEvent(action, KeyEvent.KEYCODE_SPACE)));
                assertFalse(UiNavigation.handleKey(screen, new KeyEvent(action, KeyEvent.KEYCODE_BUTTON_A)));
                assertFalse(UiNavigation.handleKey(screen, new KeyEvent(action, KeyEvent.KEYCODE_BUTTON_X)));
            }
            assertFalse(screen.isFinishing());
        } finally {
            controller.pause().stop().destroy();
        }
    }

    // In a text field the Space Android makes of Y types a space and presses nothing: it is left alone there.
    @Test
    public void aPadsYInATextFieldStillTypesASpace() {
        ActivityController<Screen> controller = Robolectric.buildActivity(Screen.class).setup().visible();
        try {
            Screen screen = controller.get();
            FrameLayout root = new FrameLayout(screen);
            EditText field = new EditText(screen);
            root.addView(field, new FrameLayout.LayoutParams(400, 100));
            View tile = new View(screen);
            tile.setFocusable(true);
            FrameLayout.LayoutParams second = new FrameLayout.LayoutParams(200, 200);
            second.topMargin = 300;
            root.addView(tile, second);
            screen.setContentView(root);
            UiNavigation.install(screen, root);
            layout(screen);
            Shadows.shadowOf(android.os.Looper.getMainLooper()).idle();
            // Robolectric's activity reports no focus for a view set this way; the page's own focus is what a device's
            // getCurrentFocus() returns.
            assertTrue(field.requestFocus());
            assertSame(field, root.findFocus());
            assertFalse("Y left unhandled, so Android sends its Space to the field",
                    UiNavigation.swallowsPadY(KeyEvent.KEYCODE_BUTTON_Y, root.findFocus()));
            // Focus on an item again: Y is taken, as it would press it.
            assertTrue(tile.requestFocus());
            assertSame(tile, root.findFocus());
            assertTrue(UiNavigation.swallowsPadY(KeyEvent.KEYCODE_BUTTON_Y, root.findFocus()));
            for (int action : new int[] {KeyEvent.ACTION_DOWN, KeyEvent.ACTION_UP}) {
                assertTrue(UiNavigation.handleKey(screen, new KeyEvent(action, KeyEvent.KEYCODE_BUTTON_Y)));
            }
        } finally {
            controller.pause().stop().destroy();
        }
    }

    @Test
    public void anyViewThatTakesTextInputCountsAsATextField() {
        Application app = org.robolectric.RuntimeEnvironment.getApplication();
        View editor = new View(app) {
            @Override public boolean onCheckIsTextEditor() {
                return true;
            }
        };
        assertFalse(UiNavigation.swallowsPadY(KeyEvent.KEYCODE_BUTTON_Y, editor));
        assertFalse(UiNavigation.swallowsPadY(KeyEvent.KEYCODE_BUTTON_Y, new EditText(app)));
        assertTrue(UiNavigation.swallowsPadY(KeyEvent.KEYCODE_BUTTON_Y, new View(app)));
        assertTrue(UiNavigation.swallowsPadY(KeyEvent.KEYCODE_BUTTON_Y, null));
        assertFalse(UiNavigation.swallowsPadY(KeyEvent.KEYCODE_SPACE, new View(app)));
    }

    @Test
    public void aFocusedTileWithoutOptionsKeepsYFromBecomingAPress() {
        ActivityController<Screen> controller = Robolectric.buildActivity(Screen.class).setup().visible();
        try {
            Screen screen = controller.get();
            FrameLayout root = new FrameLayout(screen);
            View tile = new View(screen);
            tile.setFocusable(true);
            AtomicInteger clicked = new AtomicInteger();
            tile.setOnClickListener(v -> clicked.incrementAndGet());
            root.addView(tile, new FrameLayout.LayoutParams(200, 200));
            View taker = new View(screen);
            taker.setFocusable(true);
            AtomicInteger taken = new AtomicInteger();
            // A card with an options hint takes Y itself, before the page's fallback sees it.
            taker.setOnKeyListener((v, key, event) -> {
                if (key != KeyEvent.KEYCODE_BUTTON_Y) return false;
                if (event.getAction() == KeyEvent.ACTION_UP) taken.incrementAndGet();
                return true;
            });
            FrameLayout.LayoutParams second = new FrameLayout.LayoutParams(200, 200);
            second.leftMargin = 300;
            root.addView(taker, second);
            screen.setContentView(root);
            UiNavigation.install(screen, root);
            layout(screen);
            tile.requestFocus();
            assertTrue(tile.isFocused());
            for (int action : new int[] {KeyEvent.ACTION_DOWN, KeyEvent.ACTION_UP}) {
                // No view takes it, so the unhandled-key listener does (Robolectric skips ViewRootImpl, which calls it).
                assertFalse(screen.dispatchKeyEvent(new KeyEvent(action, KeyEvent.KEYCODE_BUTTON_Y)));
                assertTrue("Y reported as handled, so Android sends no Space",
                        UiNavigation.handleKey(screen, new KeyEvent(action, KeyEvent.KEYCODE_BUTTON_Y)));
            }
            assertEquals(0, clicked.get());
            taker.requestFocus();
            for (int action : new int[] {KeyEvent.ACTION_DOWN, KeyEvent.ACTION_UP}) {
                assertTrue(screen.dispatchKeyEvent(new KeyEvent(action, KeyEvent.KEYCODE_BUTTON_Y)));
            }
            assertEquals("A card's own Y still runs", 1, taken.get());
        } finally {
            controller.pause().stop().destroy();
        }
    }

    @Test
    public void shortcutsRunOnReleaseAndLeaveOrdinaryKeysAlone() {
        ActivityController<Screen> controller = Robolectric.buildActivity(Screen.class).setup();
        try {
            Screen screen = controller.get();
            assertFalse(UiNavigation.handleKey(screen, new KeyEvent(KeyEvent.ACTION_UP, KeyEvent.KEYCODE_N)));
            assertTrue(UiNavigation.handleKey(screen, key(KeyEvent.ACTION_DOWN, KeyEvent.KEYCODE_N, KeyEvent.META_CTRL_ON)));
            assertNull(Shadows.shadowOf(screen).getNextStartedActivity());
            assertTrue(UiNavigation.handleKey(screen, key(KeyEvent.ACTION_UP, KeyEvent.KEYCODE_N, KeyEvent.META_CTRL_ON)));
            Intent add = Shadows.shadowOf(screen).getNextStartedActivity();
            assertEquals(AddComputerManually.class.getName(), add.getComponent().getClassName());
            UiNavigation.handleKey(screen, key(KeyEvent.ACTION_UP, KeyEvent.KEYCODE_COMMA, KeyEvent.META_CTRL_ON));
            assertEquals(StreamSettings.class.getName(), Shadows.shadowOf(screen).getNextStartedActivity().getComponent().getClassName());
        } finally {
            controller.pause().stop().destroy();
        }
    }

    @Test
    public void aKeyPressedOnAnotherViewOrLeftArmedHereNeverOpensTheExplanation() {
        ActivityController<Screen> controller = Robolectric.buildActivity(Screen.class).setup().visible();
        try {
            Screen screen = controller.get();
            android.widget.LinearLayout container = new android.widget.LinearLayout(screen);
            container.setOrientation(android.widget.LinearLayout.VERTICAL);
            android.widget.Button other = new android.widget.Button(screen);
            ListView list = new ListView(screen);
            View row = screen.getLayoutInflater().inflate(R.layout.settings_preference, list, false);
            AtomicInteger helpCount = new AtomicInteger();
            row.setTag(R.id.preference_help, (Runnable) helpCount::incrementAndGet);
            list.setAdapter(new BaseAdapter() {
                @Override public int getCount() { return 1; }
                @Override public Object getItem(int position) { return position; }
                @Override public long getItemId(int position) { return position; }
                @Override public View getView(int position, View recycled, ViewGroup parent) { return row; }
            });
            UiNavigation.bindPreferences(list);
            container.addView(other, new android.widget.LinearLayout.LayoutParams(200, 100));
            container.addView(list, new android.widget.LinearLayout.LayoutParams(600, 400));
            screen.setContentView(container);
            other.requestFocus();
            layout(screen);
            // Pressed on the other view, which takes the key and moves focus to the list, then released there.
            other.dispatchKeyEvent(new KeyEvent(KeyEvent.ACTION_DOWN, KeyEvent.KEYCODE_DPAD_RIGHT));
            list.requestFocus();
            list.setSelection(0);
            layout(screen);
            list.dispatchKeyEvent(new KeyEvent(KeyEvent.ACTION_UP, KeyEvent.KEYCODE_DPAD_RIGHT));
            assertEquals(0, helpCount.get());
            // Pressed here, then focus left before the release: the release that comes back is not a press.
            list.dispatchKeyEvent(new KeyEvent(KeyEvent.ACTION_DOWN, KeyEvent.KEYCODE_DPAD_RIGHT));
            other.requestFocus();
            list.requestFocus();
            list.dispatchKeyEvent(new KeyEvent(KeyEvent.ACTION_UP, KeyEvent.KEYCODE_DPAD_RIGHT));
            assertEquals(0, helpCount.get());
            // A whole press still explains the row.
            list.dispatchKeyEvent(new KeyEvent(KeyEvent.ACTION_DOWN, KeyEvent.KEYCODE_DPAD_RIGHT));
            list.dispatchKeyEvent(new KeyEvent(KeyEvent.ACTION_UP, KeyEvent.KEYCODE_DPAD_RIGHT));
            assertEquals(1, helpCount.get());
        } finally {
            controller.pause().stop().destroy();
        }
    }

    @Test
    public void f1OpensTheBundledHelp() {
        ActivityController<Screen> controller = Robolectric.buildActivity(Screen.class).setup();
        try {
            Screen screen = controller.get();
            assertTrue(UiNavigation.handleKey(screen, new KeyEvent(KeyEvent.ACTION_UP, KeyEvent.KEYCODE_F1)));
            assertEquals(com.limelight.HelpTopicsActivity.class.getName(),
                    Shadows.shadowOf(screen).getNextStartedActivity().getComponent().getClassName());
        } finally {
            controller.pause().stop().destroy();
        }
    }

    @Test
    public void preferenceExplanationDoesNotStealSelectionOrToggleTheSwitch() {
        ActivityController<Screen> controller = Robolectric.buildActivity(Screen.class).setup().visible();
        try {
            Screen screen = controller.get();
            ListView list = new ListView(screen);
            View row = screen.getLayoutInflater().inflate(R.layout.settings_preference, list, false);
            ViewGroup widget = row.findViewById(android.R.id.widget_frame);
            screen.getLayoutInflater().inflate(R.layout.settings_switch, widget);
            AtomicInteger helpCount = new AtomicInteger();
            AtomicInteger toggles = new AtomicInteger();
            row.setTag(R.id.preference_help, (Runnable) helpCount::incrementAndGet);
            list.setAdapter(new BaseAdapter() {
                @Override public int getCount() { return 1; }
                @Override public Object getItem(int position) { return position; }
                @Override public long getItemId(int position) { return position; }
                @Override public View getView(int position, View recycled, ViewGroup parent) { return row; }
            });
            list.setOnItemClickListener((parent, view, position, id) -> toggles.incrementAndGet());
            UiNavigation.bindPreferences(list);
            screen.setContentView(list);
            list.requestFocus();
            list.setSelection(0);
            layout(screen);
            assertTrue(list.dispatchKeyEvent(new KeyEvent(KeyEvent.ACTION_DOWN, KeyEvent.KEYCODE_DPAD_RIGHT)));
            assertTrue(list.dispatchKeyEvent(new KeyEvent(KeyEvent.ACTION_UP, KeyEvent.KEYCODE_DPAD_RIGHT)));
            assertEquals(1, helpCount.get());
            assertEquals(0, toggles.get());
            assertEquals(0, list.getSelectedItemPosition());
            assertEquals(ViewGroup.FOCUS_BLOCK_DESCENDANTS, ((ViewGroup) row).getDescendantFocusability());
            list.dispatchKeyEvent(new KeyEvent(KeyEvent.ACTION_DOWN, KeyEvent.KEYCODE_DPAD_CENTER));
            list.dispatchKeyEvent(new KeyEvent(KeyEvent.ACTION_UP, KeyEvent.KEYCODE_DPAD_CENTER));
            assertEquals(1, toggles.get());
            // A key released here after it was pressed elsewhere (Right from the section list) explains nothing.
            assertTrue(list.dispatchKeyEvent(new KeyEvent(KeyEvent.ACTION_UP, KeyEvent.KEYCODE_DPAD_RIGHT)));
            assertEquals(1, helpCount.get());
            // A disabled row still explains itself, which says why it is unavailable.
            row.setEnabled(false);
            assertTrue(list.dispatchKeyEvent(new KeyEvent(KeyEvent.ACTION_DOWN, KeyEvent.KEYCODE_F1)));
            assertTrue(list.dispatchKeyEvent(new KeyEvent(KeyEvent.ACTION_UP, KeyEvent.KEYCODE_F1)));
            assertEquals(2, helpCount.get());
            // TV remote INFO and controller X/Y also open the row's explanation (#140).
            for (int keyCode : new int[] {KeyEvent.KEYCODE_INFO, KeyEvent.KEYCODE_BUTTON_X, KeyEvent.KEYCODE_BUTTON_Y}) {
                assertTrue(list.dispatchKeyEvent(new KeyEvent(KeyEvent.ACTION_DOWN, keyCode)));
                assertTrue(list.dispatchKeyEvent(new KeyEvent(KeyEvent.ACTION_UP, keyCode)));
            }
            assertEquals(5, helpCount.get());
            assertEquals(1, toggles.get());
            // Without an explanation, Y is still swallowed so Android does not turn it into Space (#81).
            row.setTag(R.id.preference_help, null);
            assertTrue(list.dispatchKeyEvent(new KeyEvent(KeyEvent.ACTION_DOWN, KeyEvent.KEYCODE_BUTTON_Y)));
            assertTrue(list.dispatchKeyEvent(new KeyEvent(KeyEvent.ACTION_UP, KeyEvent.KEYCODE_BUTTON_Y)));
            assertEquals(1, toggles.get());
        } finally {
            controller.pause().stop().destroy();
        }
    }

    @Test
    public void controllerMappingRequiresExplicitCaptureAndCanCancelIt() {
        ActivityController<ControllerMappingActivity> controller = Robolectric.buildActivity(ControllerMappingActivity.class).setup();
        try {
            ControllerMappingActivity screen = controller.get();
            KeyEvent button = new KeyEvent(0, 0, KeyEvent.ACTION_UP, KeyEvent.KEYCODE_BUTTON_X,
                    0, 0, 0, 0, 0, InputDevice.SOURCE_GAMEPAD);
            screen.dispatchKeyEvent(button);
            assertNull(ShadowDialog.getLatestDialog());
            screen.findViewById(R.id.controller_mapping_capture).performClick();
            screen.dispatchKeyEvent(new KeyEvent(KeyEvent.ACTION_UP, KeyEvent.KEYCODE_BACK));
            assertFalse(screen.isFinishing());
            screen.dispatchKeyEvent(button);
            assertNull(ShadowDialog.getLatestDialog());
            screen.findViewById(R.id.controller_mapping_capture).performClick();
            screen.dispatchKeyEvent(button);
            assertTrue(ShadowDialog.getLatestDialog().isShowing());
        } finally {
            controller.pause().stop().destroy();
        }
    }

    @Test
    public void actionSheetFocusMovesInTheSameOrderAsItsActions() {
        ActivityController<Screen> controller = Robolectric.buildActivity(Screen.class).setup();
        ActionSheet sheet = new ActionSheet(controller.get(), "Actions");
        View first = sheet.addAction(R.drawable.ic_play, "Play");
        View second = sheet.addAction(R.drawable.ic_settings, "Settings");
        try {
            sheet.show();
            View decor = sheet.getWindow().getDecorView();
            decor.measure(View.MeasureSpec.makeMeasureSpec(600, View.MeasureSpec.EXACTLY),
                    View.MeasureSpec.makeMeasureSpec(800, View.MeasureSpec.EXACTLY));
            decor.layout(0, 0, 600, 800);
            assertTrue(first.hasFocus());
            assertSame(second, first.focusSearch(View.FOCUS_DOWN));
            assertSame(first, second.focusSearch(View.FOCUS_UP));
        } finally {
            sheet.dismiss();
            controller.pause().stop().destroy();
        }
    }

    private static AdaptiveGridView computerGrid(Screen screen, AtomicInteger menus) {
        com.limelight.grid.PcGridAdapter adapter = new com.limelight.grid.PcGridAdapter(screen,
                new com.limelight.preferences.PreferenceConfiguration());
        for (String name : new String[] {"Desk", "Studio"}) {
            com.limelight.nvstream.http.ComputerDetails details = new com.limelight.nvstream.http.ComputerDetails();
            details.name = name;
            details.state = com.limelight.nvstream.http.ComputerDetails.State.OFFLINE;
            adapter.addComputer(new com.limelight.PcView.ComputerObject(details));
        }
        AdaptiveGridView grid = (AdaptiveGridView) screen.getLayoutInflater().inflate(R.layout.pc_grid_view,
                (ViewGroup) screen.findViewById(R.id.pcFragmentContainer), false);
        ((ViewGroup) screen.findViewById(R.id.pcFragmentContainer)).addView(grid);
        grid.setColumnPolicy(true, com.limelight.console.HomeView.Size.MEDIUM);
        grid.setAdapter(adapter);
        grid.setOnItemLongClickListener((parent, view, position, id) -> {
            menus.incrementAndGet();
            return true;
        });
        return grid;
    }

    private static void press(View view, int key) {
        view.dispatchKeyEvent(new KeyEvent(KeyEvent.ACTION_DOWN, key));
        view.dispatchKeyEvent(new KeyEvent(KeyEvent.ACTION_UP, key));
    }

    @Test
    public void dpadReachesTheShellBarOnATouchscreenPhone() {
        // AppCompat's toolbar blocks focus on touchscreen devices; the shell bar must not.
        org.robolectric.Shadows.shadowOf(org.robolectric.RuntimeEnvironment.getApplication().getPackageManager())
                .setSystemFeature(android.content.pm.PackageManager.FEATURE_TOUCHSCREEN, true);
        ActivityController<Screen> controller = Robolectric.buildActivity(Screen.class).setup().visible();
        try {
            Screen screen = controller.get();
            screen.setContentView(R.layout.activity_pc_view);
            ShellBar.install(screen, ShellBar.Destination.PCS);
            screen.findViewById(R.id.no_pc_found_layout).setVisibility(View.GONE);
            AdaptiveGridView grid = computerGrid(screen, new AtomicInteger());
            layout(screen);
            // The list has the whole page; the page's code keeps its rows under the head.
            grid.setPadding(0, screen.findViewById(R.id.pc_top_row).getBottom() + 8, 0, 0);
            layout(screen);
            grid.requestFocus();
            grid.setSelection(0);
            layout(screen);
            // On a phone Add PC is above the list and the tabs below it.
            assertSame(screen.findViewById(R.id.manuallyAddPc), grid.focusSearch(View.FOCUS_UP));
            View down = grid.focusSearch(View.FOCUS_DOWN);
            assertNotNull("DOWN from the PC list found nothing", down);
            assertSame(screen.findViewById(R.id.shell_bar_items), down.getParent());
            View settings = screen.findViewById(R.id.shell_settings);
            assertTrue(settings.isFocusable());
            assertSame(grid, settings.focusSearch(View.FOCUS_UP));
        } finally {
            controller.pause().stop().destroy();
        }
    }

    @Test
    public void dpadStepsOntoACardsOptionsButtonAndOpensItsMenu() {
        ActivityController<Screen> controller = Robolectric.buildActivity(Screen.class).setup().visible();
        try {
            Screen screen = controller.get();
            screen.setContentView(R.layout.activity_pc_view);
            AtomicInteger menus = new AtomicInteger();
            AdaptiveGridView grid = computerGrid(screen, menus);
            layout(screen);
            grid.requestFocus();
            // The last card: no neighbour to its right, so the options button is next.
            grid.setSelection(1);
            layout(screen);
            View more = grid.getSelectedView().findViewById(R.id.grid_more);
            press(grid, KeyEvent.KEYCODE_DPAD_RIGHT);
            assertTrue(grid.isActionMarked());
            assertTrue("the options button shows the focus ring", more.isHovered());
            assertEquals(1, grid.getSelectedItemPosition());
            press(grid, KeyEvent.KEYCODE_DPAD_CENTER);
            assertEquals(1, menus.get());
            press(grid, KeyEvent.KEYCODE_DPAD_LEFT);
            assertFalse(grid.isActionMarked());
            assertFalse(more.isHovered());
            press(grid, KeyEvent.KEYCODE_DPAD_RIGHT);
            press(grid, KeyEvent.KEYCODE_DPAD_DOWN);
            assertFalse("moving on leaves the options button", grid.isActionMarked());
        } finally {
            controller.pause().stop().destroy();
        }
    }

    @Test
    @Config(qualifiers = "w960dp-h540dp-land-television-xhdpi")
    public void dpadMovesCardToCardInOnePressAndMarksOptionsOnlyAtTheRowEnd() {
        ActivityController<Screen> controller = Robolectric.buildActivity(Screen.class).setup().visible();
        try {
            Screen screen = controller.get();
            screen.setContentView(R.layout.activity_pc_view);
            AdaptiveGridView grid = computerGrid(screen, new AtomicInteger());
            // The grid finds its columns itself: two PCs stand side by side across a TV.
            layout(screen, 1920, 1080);
            assertEquals(2, grid.getNumColumns());
            grid.requestFocus();
            grid.setSelection(0);
            layout(screen, 1920, 1080);
            press(grid, KeyEvent.KEYCODE_DPAD_RIGHT);
            assertFalse("a card with a neighbour does not stop on its options", grid.isActionMarked());
            assertEquals(1, grid.getSelectedItemPosition());
            press(grid, KeyEvent.KEYCODE_DPAD_RIGHT);
            assertTrue("the last card in the row steps onto its options", grid.isActionMarked());
            assertEquals(1, grid.getSelectedItemPosition());
            press(grid, KeyEvent.KEYCODE_DPAD_LEFT);
            assertFalse(grid.isActionMarked());
            press(grid, KeyEvent.KEYCODE_DPAD_LEFT);
            assertEquals(0, grid.getSelectedItemPosition());
        } finally {
            controller.pause().stop().destroy();
        }
    }

    @Test
    public void mouseHoverHighlightsCardsWithoutTakingKeyboardFocus() {
        ActivityController<Screen> controller = Robolectric.buildActivity(Screen.class).setup();
        try {
            Screen screen = controller.get();
            com.limelight.grid.PcGridAdapter adapter = new com.limelight.grid.PcGridAdapter(screen,
                    new com.limelight.preferences.PreferenceConfiguration());
            com.limelight.nvstream.http.ComputerDetails details = new com.limelight.nvstream.http.ComputerDetails();
            details.name = "PC";
            details.state = com.limelight.nvstream.http.ComputerDetails.State.OFFLINE;
            adapter.addComputer(new com.limelight.PcView.ComputerObject(details));
            View card = adapter.getView(0, null, new GridView(screen));
            android.view.MotionEvent hover = android.view.MotionEvent.obtain(0, 0,
                    android.view.MotionEvent.ACTION_HOVER_ENTER, 10, 10, 0);
            hover.setSource(InputDevice.SOURCE_MOUSE);
            card.dispatchGenericMotionEvent(hover);
            assertTrue(card.isHovered());
            assertFalse(card.hasFocus());
            hover.setAction(android.view.MotionEvent.ACTION_HOVER_EXIT);
            card.dispatchGenericMotionEvent(hover);
            assertFalse(card.isHovered());
            hover.recycle();
        } finally {
            controller.pause().stop().destroy();
        }
    }

    @Test @Config(qualifiers = "television")
    public void tvFocusMovesBetweenCardsAndBackLeavesTheOptionsButton() {
        try (var controller = Robolectric.buildActivity(Screen.class).setup().visible()) {
            Screen screen = controller.get();
            screen.setContentView(R.layout.activity_pc_view);
            AtomicInteger menus = new AtomicInteger();
            AdaptiveGridView grid = computerGrid(screen, menus);
            layout(screen);
            grid.requestFocus();
            grid.setSelection(0);
            layout(screen);
            View first = grid.getChildAt(0);
            assertTrue("the selected card wears the ring", ((PcRow) first).ringShown());
            press(grid, KeyEvent.KEYCODE_DPAD_RIGHT);
            layout(screen);
            assertFalse(((PcRow) first).ringShown());
            assertTrue(((PcRow) grid.getSelectedView()).ringShown());
            for (int key : new int[]{KeyEvent.KEYCODE_BACK, KeyEvent.KEYCODE_BUTTON_B, KeyEvent.KEYCODE_ESCAPE}) {
                press(grid, KeyEvent.KEYCODE_DPAD_RIGHT);
                assertTrue(grid.isActionMarked());
                press(grid, key);
                assertFalse(grid.isActionMarked());
                assertEquals(1, grid.getSelectedItemPosition());
            }
            assertEquals(0, menus.get());
        }
    }

    @Test
    public void computerAccessibilityActionOpensTheSameMenuAsLongPress() {
        ActivityController<Screen> controller = Robolectric.buildActivity(Screen.class).setup().visible();
        try {
            Screen screen = controller.get();
            com.limelight.grid.PcGridAdapter adapter = new com.limelight.grid.PcGridAdapter(screen,
                    new com.limelight.preferences.PreferenceConfiguration());
            com.limelight.nvstream.http.ComputerDetails details = new com.limelight.nvstream.http.ComputerDetails();
            details.name = "PC";
            details.state = com.limelight.nvstream.http.ComputerDetails.State.OFFLINE;
            adapter.addComputer(new com.limelight.PcView.ComputerObject(details));
            GridView grid = new GridView(screen);
            grid.setAdapter(adapter);
            AtomicInteger menus = new AtomicInteger();
            grid.setOnItemLongClickListener((parent, view, position, id) -> {
                assertEquals(0, position);
                menus.incrementAndGet();
                return true;
            });
            screen.setContentView(grid);
            layout(screen);
            View card = grid.getChildAt(0);
            android.view.accessibility.AccessibilityNodeInfo info = card.createAccessibilityNodeInfo();
            assertTrue(info.getActionList().stream().anyMatch(action ->
                    action.getId() == android.view.accessibility.AccessibilityNodeInfo.ACTION_LONG_CLICK &&
                    screen.getString(R.string.pc_accessibility_actions).contentEquals(action.getLabel())));
            assertTrue(card.performAccessibilityAction(android.view.accessibility.AccessibilityNodeInfo.ACTION_LONG_CLICK, null));
            assertEquals(1, menus.get());
        } finally {
            controller.pause().stop().destroy();
        }
    }

    private static KeyEvent key(int action, int key, int modifiers) {
        return new KeyEvent(0, 0, action, key, 0, modifiers);
    }
}
