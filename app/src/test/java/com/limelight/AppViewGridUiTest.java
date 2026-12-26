package com.limelight;

import android.app.Application;
import android.content.Intent;
import android.view.View;
import android.widget.TextView;
import com.limelight.AppViewLifecycleTest.Library;
import org.junit.Test;
import org.junit.runner.RunWith;
import org.robolectric.Robolectric;
import org.robolectric.RuntimeEnvironment;
import org.robolectric.android.controller.ActivityController;
import org.robolectric.annotation.Config;
import org.robolectric.util.ReflectionHelpers;
import java.util.Collections;
import java.util.List;
import static com.limelight.AppViewLifecycleTest.idle;
import static com.limelight.AppViewLifecycleTest.libraryWithRunningGame;
import static com.limelight.AppViewLifecycleTest.openGameSheet;
import static com.limelight.AppViewLifecycleTest.position;
import static com.limelight.AppViewLifecycleTest.runningLibrary;
import static com.limelight.AppViewLifecycleTest.sheetFor;
import static com.limelight.AppViewLifecycleTest.sheetRow;
import static org.junit.Assert.*;

/**
 * Robolectric tests for {@link AppView}'s game action sheet, profile picker integration, card
 * entrance motion, running-game replacement flow, and phone/TV chrome and focus layout.
 */
@RunWith(org.robolectric.RobolectricTestRunner.class)
@Config(sdk = 28, application = Application.class,
        shadows = PcViewLifecycleTest.NoNativeMoonBridge.class,
        instrumentedPackages = "com.limelight.nvstream.jni")
public class AppViewGridUiTest {
    @Test
    @Config(qualifiers = "w960dp-h540dp-land-television-xhdpi")
    public void aLateGridDoesNotTakeFocusFromTheSearchField() {
        Intent intent = new Intent(RuntimeEnvironment.getApplication(), Library.class)
                .putExtra(AppView.UUID_EXTRA, "running-host").putExtra(AppView.NAME_EXTRA, "PC");
        try (ActivityController<Library> controller = Robolectric.buildActivity(Library.class, intent).setup().visible()) {
            Library screen = controller.get();
            screen.openLibrarySearch();
            TextView field = screen.findViewById(R.id.home_search_field);
            field.setText("Desk");
            assertTrue(field.isFocused());
            android.widget.GridView grid = libraryWithRunningGame(screen, "sunshine-serverinfo.xml");
            assertTrue(grid.getCount() > 0);
            assertTrue(field.isFocused());
        }
    }

    @Test public void theGameSheetOffersNoProfileRowWithoutProfiles() {
        Intent intent = new Intent(RuntimeEnvironment.getApplication(), Library.class)
                .putExtra(AppView.UUID_EXTRA, "running-host").putExtra(AppView.NAME_EXTRA, "PC");
        ActivityController<Library> controller = Robolectric.buildActivity(Library.class, intent).setup();
        try {
            Library screen = controller.get();
            android.widget.GridView grid = libraryWithRunningGame(screen, "sunshine-serverinfo.xml");
            android.app.Dialog sheet = openGameSheet(grid, "Desktop");
            assertNull(sheetRow(sheet, screen.getString(R.string.profiles_subtitle)));
        } finally {
            controller.pause().stop().destroy();
        }
    }

    @Test public void theGameSheetShowsTheProfileInUseAndPickingOneSetsIt() {
        android.content.Context app = RuntimeEnvironment.getApplication();
        String home = com.limelight.preferences.StreamProfiles.create(app, "Home", new com.limelight.preferences.HostStreamProfile());
        String hotel = com.limelight.preferences.StreamProfiles.create(app, "Hotel", new com.limelight.preferences.HostStreamProfile());
        com.limelight.preferences.StreamProfiles.setActive(app, home);
        Intent intent = new Intent(app, Library.class)
                .putExtra(AppView.UUID_EXTRA, "running-host").putExtra(AppView.NAME_EXTRA, "PC");
        ActivityController<Library> controller = Robolectric.buildActivity(Library.class, intent).setup();
        try {
            Library screen = controller.get();
            android.widget.GridView grid = libraryWithRunningGame(screen, "sunshine-serverinfo.xml");
            android.app.Dialog sheet = openGameSheet(grid, "Desktop");
            com.google.android.material.button.MaterialButton row = sheetRow(sheet, screen.getString(R.string.profiles_subtitle));
            assertNotNull(row);
            assertTrue(row.getText().toString().contains("Home"));
            row.performClick();
            idle();
            android.app.Dialog picker = org.robolectric.shadows.ShadowDialog.getLatestDialog();
            assertNotSame(sheet, picker);
            assertNotNull(sheetRow(picker, screen.getString(R.string.profiles_none)));
            com.google.android.material.button.MaterialButton choice = sheetRow(picker, "Hotel");
            assertNotNull(choice);
            choice.performClick();
            idle();
            assertEquals(hotel, com.limelight.preferences.StreamProfiles.load(app).activeId);
            // Picking None clears the selection, as the Profiles page does.
            android.app.Dialog again = openGameSheet(grid, "Desktop");
            sheetRow(again, screen.getString(R.string.profiles_subtitle)).performClick();
            idle();
            sheetRow(org.robolectric.shadows.ShadowDialog.getLatestDialog(), screen.getString(R.string.profiles_none)).performClick();
            idle();
            assertNull(com.limelight.preferences.StreamProfiles.load(app).activeId);
        } finally {
            controller.pause().stop().destroy();
        }
    }

    @Test public void withAChosenByNetworkRuleTheProfileRowOpensTheProfilesPage() {
        android.content.Context app = RuntimeEnvironment.getApplication();
        String wifi = com.limelight.preferences.StreamProfiles.create(app, "Couch", new com.limelight.preferences.HostStreamProfile());
        com.limelight.preferences.StreamProfiles.setAuto(app, true);
        com.limelight.preferences.StreamProfiles.setRule(app, com.limelight.preferences.StreamLayers.Network.WIFI, wifi);
        android.net.ConnectivityManager connectivity =
                (android.net.ConnectivityManager) app.getSystemService(android.content.Context.CONNECTIVITY_SERVICE);
        android.net.NetworkInfo info = org.robolectric.shadows.ShadowNetworkInfo.newInstance(
                android.net.NetworkInfo.DetailedState.CONNECTED, android.net.ConnectivityManager.TYPE_WIFI, 0, true,
                android.net.NetworkInfo.State.CONNECTED);
        org.robolectric.shadows.ShadowConnectivityManager shadow = org.robolectric.Shadows.shadowOf(connectivity);
        android.net.Network network = org.robolectric.shadows.ShadowNetwork.newInstance(1);
        android.net.NetworkCapabilities caps = org.robolectric.shadows.ShadowNetworkCapabilities.newInstance();
        org.robolectric.Shadows.shadowOf(caps).addTransportType(android.net.NetworkCapabilities.TRANSPORT_WIFI);
        shadow.addNetwork(network, info);
        shadow.setNetworkCapabilities(network, caps);
        shadow.setActiveNetworkInfo(info);
        Intent intent = new Intent(app, Library.class)
                .putExtra(AppView.UUID_EXTRA, "running-host").putExtra(AppView.NAME_EXTRA, "PC");
        ActivityController<Library> controller = Robolectric.buildActivity(Library.class, intent).setup();
        try {
            Library screen = controller.get();
            android.widget.GridView grid = libraryWithRunningGame(screen, "sunshine-serverinfo.xml");
            android.app.Dialog sheet = openGameSheet(grid, "Desktop");
            com.google.android.material.button.MaterialButton row = sheetRow(sheet, screen.getString(R.string.profiles_subtitle));
            assertNotNull(row);
            assertTrue("shows the profile the next stream uses: " + row.getText(), row.getText().toString().contains("Couch"));
            row.performClick();
            idle();
            Intent started = org.robolectric.Shadows.shadowOf(screen).getNextStartedActivity();
            assertNotNull(started);
            assertEquals(com.limelight.preferences.StreamProfilesActivity.class.getName(), started.getComponent().getClassName());
        } finally {
            controller.pause().stop().destroy();
        }
    }

    /** A PC's cached list is in the adapter before the grid exists: its cards came in without their rise. */
    @Test public void aListThatWasCachedStillBringsItsCardsIn() {
        Intent intent = new Intent(RuntimeEnvironment.getApplication(), Library.class)
                .putExtra(AppView.UUID_EXTRA, "running-host").putExtra(AppView.NAME_EXTRA, "PC");
        ActivityController<Library> controller = Robolectric.buildActivity(Library.class, intent).setup();
        try {
            Library screen = controller.get();
            // Motion as on a phone with animations on; a test harness turns them off.
            android.provider.Settings.Global.putFloat(screen.getContentResolver(),
                    android.provider.Settings.Global.ANIMATOR_DURATION_SCALE, 1f);
            ReflectionHelpers.callStaticMethod(android.animation.ValueAnimator.class, "setDurationScale",
                    ReflectionHelpers.ClassParameter.from(float.class, 1f));
            android.widget.GridView grid = libraryWithRunningGame(screen, "sunshine-serverinfo.xml");
            assertTrue(ReflectionHelpers.<Boolean>getField(screen, "enterPlayed"));
            // The cards really rise: the first starts low and clear, and stands in place once the rise is over.
            // As a frame does: the grid lays its cards out, then the pre-draw pass starts the rise.
            grid.measure(View.MeasureSpec.makeMeasureSpec(1280, View.MeasureSpec.EXACTLY),
                    View.MeasureSpec.makeMeasureSpec(720, View.MeasureSpec.EXACTLY));
            grid.layout(0, 0, 1280, 720);
            assertTrue("cards laid out", grid.getChildCount() > 0);
            grid.getViewTreeObserver().dispatchOnPreDraw();
            View first = grid.getChildAt(0);
            assertTrue("starts below its place: " + first.getTranslationY(), first.getTranslationY() > 0f);
            assertTrue("starts clear: " + first.getAlpha(), first.getAlpha() < 1f);
            org.robolectric.Shadows.shadowOf(android.os.Looper.getMainLooper()).idleFor(java.time.Duration.ofSeconds(1));
            assertEquals(0f, grid.getChildAt(0).getTranslationY(), 0f);
            assertEquals(1f, grid.getChildAt(0).getAlpha(), 0f);
        } finally {
            controller.pause().stop().destroy();
        }
    }

    @Test public void theHintedMoreKeysOpenTheSelectedGamesMenuWithoutLaunchingIt() {
        Intent intent = new Intent(RuntimeEnvironment.getApplication(), Library.class)
                .putExtra(AppView.UUID_EXTRA, "running-host").putExtra(AppView.NAME_EXTRA, "PC");
        ActivityController<Library> controller = Robolectric.buildActivity(Library.class, intent).setup();
        try {
            Library screen = controller.get();
            android.widget.GridView grid = libraryWithRunningGame(screen, "sunshine-serverinfo.xml");
            com.limelight.ui.UiNavigation.bindGrid(grid);
            long now = android.os.SystemClock.uptimeMillis();
            for (int key : new int[] {android.view.KeyEvent.KEYCODE_BUTTON_X,
                    android.view.KeyEvent.KEYCODE_BUTTON_Y, android.view.KeyEvent.KEYCODE_F,
                    android.view.KeyEvent.KEYCODE_MENU}) {
                grid.requestFocus();
                grid.setSelection(position(grid, "Desktop"));
                org.robolectric.Shadows.shadowOf(android.os.Looper.getMainLooper()).idle();
                for (int action : new int[] {android.view.KeyEvent.ACTION_DOWN, android.view.KeyEvent.ACTION_UP}) {
                    assertTrue(grid.dispatchKeyEvent(new android.view.KeyEvent(now, now, action, key, 0)));
                }
                org.robolectric.Shadows.shadowOf(android.os.Looper.getMainLooper()).idle();
                android.app.Dialog dialog = org.robolectric.shadows.ShadowDialog.getLatestDialog();
                assertTrue("options for key " + key, dialog instanceof com.limelight.ui.ActionSheet && dialog.isShowing());
                assertNull("More must not launch a stream", org.robolectric.Shadows.shadowOf(screen).getNextStartedActivity());
                dialog.dismiss();
            }
        } finally {
            controller.pause().stop().destroy();
        }
    }

    @Test public void theRunningGameIsPinnedFirstWithARunningChipAndNoPlayLabels() {
        Intent intent = new Intent(RuntimeEnvironment.getApplication(), Library.class)
                .putExtra(AppView.UUID_EXTRA, "running-host").putExtra(AppView.NAME_EXTRA, "PC");
        ActivityController<Library> controller = Robolectric.buildActivity(Library.class, intent).setup();
        try {
            Library screen = controller.get();
            android.widget.GridView grid = libraryWithRunningGame(screen, "sunshine-serverinfo.xml");
            assertEquals("Racing Game", ((AppView.AppObject) grid.getItemAtPosition(0)).app.getAppName());
            View tile = grid.getAdapter().getView(0, null, grid);
            TextView chip = tile.findViewById(R.id.grid_status);
            assertEquals(View.VISIBLE, chip.getVisibility());
            assertEquals(screen.getString(R.string.app_running), chip.getText().toString());
            assertTrue("the dot, not a chip", chip instanceof com.limelight.ui.StatusDisc);
            assertTrue(chip.isActivated());
            assertEquals("Racing Game, " + screen.getString(R.string.app_running), tile.getContentDescription().toString());
            View other = grid.getAdapter().getView(position(grid, "Desktop"), null, grid);
            assertEquals(View.GONE, ((TextView) other.findViewById(R.id.grid_status)).getVisibility());
            assertEquals("Desktop", other.getContentDescription().toString());
        } finally {
            controller.pause().stop().destroy();
        }
    }

    @Test public void startingAnotherGameAsksFirstWhereTheClientQuitsTheRunningOne() {
        Intent intent = new Intent(RuntimeEnvironment.getApplication(), Library.class)
                .putExtra(AppView.UUID_EXTRA, "running-host").putExtra(AppView.NAME_EXTRA, "PC");
        ActivityController<Library> controller = Robolectric.buildActivity(Library.class, intent).setup();
        try {
            Library screen = controller.get();
            android.widget.GridView grid = libraryWithRunningGame(screen, "sunshine-serverinfo.xml");
            List<String> others = sheetFor(grid, "Puzzle Night");
            assertEquals(screen.getString(R.string.library_quit_named_and_play, "Racing Game"), others.get(0));
            assertTrue(others.contains(screen.getString(R.string.applist_menu_hide_app)));
            assertEquals(screen.getString(R.string.applist_menu_details), others.get(others.size() - 1));
            List<String> running = sheetFor(grid, "Racing Game");
            assertEquals(List.of(screen.getString(R.string.applist_menu_resume), screen.getString(R.string.applist_menu_quit)),
                    running.subList(0, 2));
            assertFalse(running.contains(screen.getString(R.string.applist_menu_hide_app)));
            for (List<String> menu : List.of(others, running, sheetFor(grid, "Desktop"))) {
                assertTrue("" + menu, menu.contains(screen.getString(R.string.picture_choose)));
            }

            int puzzle = position(grid, "Puzzle Night");
            grid.performItemClick(null, puzzle, puzzle);
            androidx.appcompat.app.AlertDialog dialog =
                    (androidx.appcompat.app.AlertDialog) org.robolectric.shadows.ShadowDialog.getLatestDialog();
            assertEquals(screen.getString(R.string.library_replace_message_named, "Racing Game", "Puzzle Night"),
                    ((TextView) dialog.findViewById(android.R.id.message)).getText().toString());
            assertNull(org.robolectric.Shadows.shadowOf(screen).getNextStartedActivity());
            dialog.getButton(androidx.appcompat.app.AlertDialog.BUTTON_POSITIVE).performClick();
            org.robolectric.Shadows.shadowOf(android.os.Looper.getMainLooper()).idle();
            assertEquals(Game.class.getName(),
                    org.robolectric.Shadows.shadowOf(screen).getNextStartedActivity().getComponent().getClassName());

            // The running game itself resumes on a tap.
            grid.performItemClick(null, 0, 0);
            assertEquals(Game.class.getName(),
                    org.robolectric.Shadows.shadowOf(screen).getNextStartedActivity().getComponent().getClassName());
        } finally {
            controller.pause().stop().destroy();
        }
    }

    @Test public void aHostThatConfirmsReplacementIsLeftToAskItself() {
        Intent intent = new Intent(RuntimeEnvironment.getApplication(), Library.class)
                .putExtra(AppView.UUID_EXTRA, "running-host").putExtra(AppView.NAME_EXTRA, "PC");
        ActivityController<Library> controller = Robolectric.buildActivity(Library.class, intent).setup();
        try {
            Library screen = controller.get();
            android.widget.GridView grid = libraryWithRunningGame(screen, "rubylight-serverinfo.xml");
            String first = sheetFor(grid, "Puzzle Night").get(0);
            assertEquals(screen.getString(R.string.library_play) + "\n" +
                    screen.getString(R.string.library_host_asks_named, "Racing Game"), first);
            org.robolectric.shadows.ShadowDialog.reset();
            int puzzle = position(grid, "Puzzle Night");
            grid.performItemClick(null, puzzle, puzzle);
            assertNull("The host asks; the client does not", org.robolectric.shadows.ShadowDialog.getLatestDialog());
            assertEquals(Game.class.getName(),
                    org.robolectric.Shadows.shadowOf(screen).getNextStartedActivity().getComponent().getClassName());
        } finally {
            controller.pause().stop().destroy();
        }
    }

    @Test
    public void onAPhoneResumeStandsOverTheCoversAndSearchBesideTheWayBack() {
        ActivityController<Library> controller = runningLibrary();
        try {
            Library screen = controller.get();
            android.widget.GridView grid = libraryWithRunningGame(screen, "sunshine-serverinfo.xml");
            org.robolectric.Shadows.shadowOf(android.os.Looper.getMainLooper()).idle();
            assertSame("Up from the grid reaches Resume", screen.findViewById(R.id.library_resume_button), grid.focusSearch(View.FOCUS_UP));
            assertEquals(R.id.library_games_header, grid.getAccessibilityTraversalAfter());
            assertEquals(View.VISIBLE, screen.findViewById(R.id.library_resume).getVisibility());
            assertEquals("Racing Game", ((TextView) screen.findViewById(R.id.library_resume_name)).getText().toString());
            assertEquals(screen.getString(R.string.applist_menu_resume), ((TextView) screen.findViewById(R.id.library_resume_button)).getText().toString());
            assertSame(screen.findViewById(R.id.home_top_row), screen.findViewById(R.id.home_search).getParent());
            assertEquals(View.VISIBLE, screen.findViewById(R.id.shell_back).getVisibility());
            assertEquals("a phone's games carry their names", View.GONE, screen.findViewById(R.id.page_name).getVisibility());
        } finally {
            controller.pause().stop().destroy();
        }
    }

    @Test
    public void thePcsTabGoesBackToTheListOfPcs() {
        ActivityController<Library> controller = runningLibrary();
        try {
            Library screen = controller.get();
            assertTrue(screen.findViewById(R.id.shell_pcs).performClick());
            assertTrue(screen.isFinishing());
        } finally {
            controller.pause().stop().destroy();
        }
    }

    @Test
    @Config(qualifiers = "w960dp-h540dp-land-television-xhdpi")
    public void onATelevisionTheRunningGameIsResumedFromItsTileWithTheKeysSayingSo() {
        ActivityController<Library> controller = runningLibrary();
        try {
            Library screen = controller.get();
            libraryWithRunningGame(screen, "sunshine-serverinfo.xml");
            org.robolectric.shadows.ShadowLooper.idleMainLooper(100, java.util.concurrent.TimeUnit.MILLISECONDS);
            assertEquals(View.GONE, screen.findViewById(R.id.library_resume).getVisibility());
            assertEquals("Racing Game", ((TextView) screen.findViewById(R.id.page_name)).getText().toString());
            String line = ((TextView) screen.findViewById(R.id.library_focus_status)).getText().toString();
            assertTrue(line, line.startsWith(screen.getString(R.string.app_running)));
            assertTrue(line, line.contains(screen.getString(R.string.applist_menu_resume)));
        } finally {
            controller.pause().stop().destroy();
        }
    }

    @Test
    @Config(qualifiers = "w960dp-h540dp-land-television-xhdpi")
    @org.robolectric.annotation.GraphicsMode(org.robolectric.annotation.GraphicsMode.Mode.NATIVE)
    public void onATelevisionTheAppGridKeepsItsTextReadableAndInsideTheOverscan() throws Exception {
        Intent intent = new Intent(RuntimeEnvironment.getApplication(), Library.class)
                .putExtra(AppView.UUID_EXTRA, "running-host").putExtra(AppView.NAME_EXTRA, "PC");
        ActivityController<Library> controller = Robolectric.buildActivity(Library.class, intent).setup().visible();
        try {
            Library screen = controller.get();
            android.widget.GridView grid = libraryWithRunningGame(screen, "sunshine-serverinfo.xml");
            org.robolectric.Shadows.shadowOf(android.os.Looper.getMainLooper()).idle();
            assertEquals(Collections.emptyList(), com.limelight.ui.TvAudit.findings(screen));
            com.limelight.ui.TvScreensPreviewTest.previewIfRequested(screen, "AppView-library");
            // The head's tools stay one press away: Up from the first row reaches them or the bar. A remote has Back, so the page has none:
            // Right walks from Refresh to the options, and Left walks back.
            assertNull(screen.findViewById(R.id.shell_back));
            View refresh = screen.findViewById(R.id.library_refresh);
            View options = screen.findViewById(R.id.library_options);
            com.limelight.ui.TvScreensPreviewTest.leaveTouchMode(screen);
            assertTrue(grid.requestFocus());
            grid.setSelection(0);
            com.limelight.ui.TvScreensPreviewTest.settle(screen);
            View up = grid.focusSearch(View.FOCUS_UP);
            boolean inTabs = false;
            for (android.view.ViewParent at = up.getParent(); at != null; at = at.getParent()) inTabs |= at == screen.findViewById(R.id.shell_bar);
            assertTrue("Up from the grid reaches the page's head: " + up, up == refresh || up == options || inTabs);
            assertSame(options, refresh.focusSearch(View.FOCUS_RIGHT));
            assertSame(refresh, options.focusSearch(View.FOCUS_LEFT));
            assertSame("Down goes back to the covers", grid, refresh.focusSearch(View.FOCUS_DOWN));
        } finally {
            controller.pause().stop().destroy();
        }
    }

    /**
     * nightjar#445, reported from a Shield TV: a PC with five games got large wide cards, one with seven got covers, and nothing
     * could be chosen. The list's options offer the layout and the covers' size, for every PC and at once.
     */
    @Test
    @Config(qualifiers = "w960dp-h540dp-land-television-xhdpi")
    @org.robolectric.annotation.GraphicsMode(org.robolectric.annotation.GraphicsMode.Mode.NATIVE)
    public void aPcWithAFewGamesOffersCoversAndTheirSize() throws Exception {
        for (String host : new String[] {"sunshine-serverinfo.xml", "rubylight-30-serverinfo.xml"}) {
            android.preference.PreferenceManager.getDefaultSharedPreferences(RuntimeEnvironment.getApplication()).edit().clear().commit();
            ActivityController<Library> controller = runningLibrary();
            try {
                Library screen = controller.get();
                android.widget.GridView grid = libraryWithRunningGame(screen, host);
                settle(screen);
                assertNotNull(host + ": a handful stands as lines until something is chosen", grid.getChildAt(0).findViewById(R.id.library_item_title));

                android.app.Dialog sheet = openOptions(screen);
                com.google.android.material.button.MaterialButton covers = sheetRow(sheet, screen.getString(R.string.home_view_layout_grid));
                assertTrue(host, sheetRow(sheet, screen.getString(R.string.home_view_layout_list)).isChecked());
                assertFalse(host + ": lines have one size", sheetRow(sheet, screen.getString(R.string.home_view_size_large)).isShown());
                covers.performClick();
                settle(screen);
                assertNull(host, grid.getChildAt(0).findViewById(R.id.library_item_title));
                assertEquals(host, 7, grid.getNumColumns());
                assertPosters(grid);
                assertTrue(host, sheetRow(sheet, screen.getString(R.string.home_view_size_medium)).isChecked());

                int medium = grid.getChildAt(0).getHeight();
                sheetRow(sheet, screen.getString(R.string.home_view_size_large)).performClick();
                settle(screen);
                assertEquals(host, 5, grid.getNumColumns());
                assertPosters(grid);
                int large = grid.getChildAt(0).getHeight();
                sheetRow(sheet, screen.getString(R.string.home_view_size_small)).performClick();
                settle(screen);
                assertEquals(host, 9, grid.getNumColumns());
                assertPosters(grid);
                assertTrue(host, grid.getChildAt(0).getHeight() < medium && medium < large);
                assertTrue("Settings' Compact game grid says the same",
                        com.limelight.preferences.PreferenceConfiguration.readPreferences(screen).smallIconMode);
                sheet.dismiss();
            } finally {
                controller.pause().stop().destroy();
            }
            // Kept, for the next PC too.
            ActivityController<Library> again = runningLibrary();
            try {
                android.widget.GridView grid = libraryWithRunningGame(again.get(), "sunshine-serverinfo.xml");
                settle(again.get());
                assertNull(grid.getChildAt(0).findViewById(R.id.library_item_title));
                assertEquals(9, grid.getNumColumns());
            } finally {
                again.pause().stop().destroy();
            }
        }
    }

    /**
     * Another size or layout is another look at the same games. Far down in a long library the selected game stays selected and
     * whole on the screen, and what a finger had scrolled to stays there; Small used to start the list again at its first game.
     */
    @Test
    @Config(qualifiers = "w960dp-h540dp-land-television-xhdpi")
    @org.robolectric.annotation.GraphicsMode(org.robolectric.annotation.GraphicsMode.Mode.NATIVE)
    public void anotherSizeOrLayoutKeepsThePlaceInALongLibrary() throws Exception {
        for (boolean remote : new boolean[] {true, false}) {
            // Leaving touch mode for the remote holds for every window after it: the finger would meet a selected game, which it never has.
            androidx.test.platform.app.InstrumentationRegistry.getInstrumentation().setInTouchMode(true);
            android.preference.PreferenceManager.getDefaultSharedPreferences(RuntimeEnvironment.getApplication()).edit().clear().commit();
            ActivityController<Library> controller = runningLibrary();
            try {
                Library screen = controller.get();
                android.widget.GridView grid = libraryWithRunningGame(screen, "sunshine-serverinfo.xml");
                List<AppView.AppObject> games = new java.util.ArrayList<>();
                for (int i = 0; i < 90; i++) {
                    games.add(new AppView.AppObject(new com.limelight.nvstream.http.NvApp("Game " + i, 1000 + i, false)));
                }
                ((com.limelight.grid.AppGridAdapter) grid.getAdapter()).addApps(games);
                if (remote) com.limelight.ui.TvScreensPreviewTest.leaveTouchMode(screen);
                settle(screen);
                grid.setSelection(52);
                settle(screen);
                assertTrue("far down", grid.getFirstVisiblePosition() > 20);
                assertEquals("only a remote selects a game", remote ? 52 : android.widget.AdapterView.INVALID_POSITION, grid.getSelectedItemPosition());
                int start = firstWhole(grid);

                android.app.Dialog sheet = openOptions(screen);
                for (int choice : new int[] {R.string.home_view_size_small, R.string.home_view_size_medium, R.string.home_view_size_large,
                        R.string.home_view_size_small, R.string.home_view_layout_list, R.string.home_view_layout_grid}) {
                    String state = (remote ? "remote, " : "finger, ") + screen.getString(choice);
                    int before = remote ? 52 : firstWhole(grid);
                    sheetRow(sheet, screen.getString(choice)).performClick();
                    settle(screen);
                    if (remote) assertEquals(state, before, grid.getSelectedItemPosition());
                    View card = grid.getChildAt(before - grid.getFirstVisiblePosition());
                    assertNotNull(state + ": game " + before + " is on the screen, not only " + grid.getFirstVisiblePosition() + " to "
                            + grid.getLastVisiblePosition(), card);
                    if (remote) assertTrue(state + ": whole, " + card.getTop() + " to " + card.getBottom() + " of " + grid.getHeight(),
                            card.getTop() >= 0 && card.getBottom() <= grid.getHeight());
                }
                // Each change may round to the start of a row. It must not add up to a list that creeps back to its top.
                assertTrue("game " + start + " is still on the screen after six choices, not only " + grid.getFirstVisiblePosition() + " to "
                        + grid.getLastVisiblePosition(), start >= grid.getFirstVisiblePosition() && start <= grid.getLastVisiblePosition());
                sheet.dismiss();
            } finally {
                controller.pause().stop().destroy();
                androidx.test.platform.app.InstrumentationRegistry.getInstrumentation().setInTouchMode(true);
            }
        }
    }

    /** The first game whose card starts below the list's upper edge: the strip of the row above it under the fade does not count. */
    private static int firstWhole(android.widget.GridView grid) {
        int first = 0;
        while (grid.getChildAt(first).getTop() < grid.getPaddingTop()) first++;
        return grid.getFirstVisiblePosition() + first;
    }

    private static android.app.Dialog openOptions(Library screen) {
        screen.findViewById(R.id.library_options).performClick();
        idle();
        return org.robolectric.shadows.ShadowDialog.getLatestDialog();
    }

    private static void settle(Library screen) {
        com.limelight.ui.TvScreensPreviewTest.settle(screen);
    }

    /** Every cover is 2:3 of the column it stands in, not of the one it had before. */
    private static void assertPosters(android.widget.GridView grid) {
        for (int i = 0; i < grid.getChildCount(); i++) {
            View cover = grid.getChildAt(i).findViewById(R.id.grid_image);
            assertEquals(Math.round(grid.getColumnWidth() * 3f / 2), cover.getHeight());
        }
    }

    /**
     * On the real TV a focused poster on the bottom row ran into the screen's edge, ring and all: the grid kept only 12 dp
     * under its last row, too little to scroll by. It keeps the overscan plus room for the focus growth and ring, so the
     * focused card can scroll that far clear of the edge.
     */
    @Test
    @Config(qualifiers = "w960dp-h540dp-land-television-xhdpi")
    public void onATelevisionTheGridKeepsRoomUnderItsLastRowForTheFocusedCard() throws Exception {
        Intent intent = new Intent(RuntimeEnvironment.getApplication(), Library.class)
                .putExtra(AppView.UUID_EXTRA, "running-host").putExtra(AppView.NAME_EXTRA, "PC");
        ActivityController<Library> controller = Robolectric.buildActivity(Library.class, intent).setup().visible();
        try {
            Library screen = controller.get();
            android.widget.GridView grid = libraryWithRunningGame(screen, "sunshine-serverinfo.xml");
            org.robolectric.Shadows.shadowOf(android.os.Looper.getMainLooper()).idle();
            float density = screen.getResources().getDisplayMetrics().density;
            int edge = screen.getResources().getDimensionPixelSize(R.dimen.shell_overscan_vertical);
            assertTrue("room under the last row: " + grid.getPaddingBottom(),
                    grid.getPaddingBottom() >= edge + Math.round(24 * density));
        } finally {
            controller.pause().stop().destroy();
        }
    }

    /**
     * On the real TV the scrolled grid's top row stopped on a hard line under the title: its fade was 14 dp. Rows fade out
     * under the title over All games' length, from the grid's own top edge.
     */
    @Test
    @Config(qualifiers = "w960dp-h540dp-land-television-xhdpi")
    public void onATelevisionScrolledRowsFadeUnderTheTitleAsOnAllGames() throws Exception {
        Intent intent = new Intent(RuntimeEnvironment.getApplication(), Library.class)
                .putExtra(AppView.UUID_EXTRA, "running-host").putExtra(AppView.NAME_EXTRA, "PC");
        ActivityController<Library> controller = Robolectric.buildActivity(Library.class, intent).setup().visible();
        try {
            Library screen = controller.get();
            android.widget.GridView grid = libraryWithRunningGame(screen, "sunshine-serverinfo.xml");
            org.robolectric.Shadows.shadowOf(android.os.Looper.getMainLooper()).idle();
            assertTrue(grid.isVerticalFadingEdgeEnabled());
            assertEquals(screen.getResources().getDimensionPixelSize(R.dimen.all_games_fade), grid.getVerticalFadingEdgeLength());
            assertFalse("the fade starts at the grid's edge, past its padding", grid.getClipToPadding());
        } finally {
            controller.pause().stop().destroy();
        }
    }

    /** The tabs were installed again after the chrome styled them: larger words, another width, stacked on PCs and inline here. */
    @Test
    @Config(qualifiers = "w960dp-h540dp-land-television-xhdpi")
    public void onATelevisionTheCapsuleIsTheSameAsOnHome() {
        Intent intent = new Intent(RuntimeEnvironment.getApplication(), Library.class)
                .putExtra(AppView.NAME_EXTRA, "Tower").putExtra(AppView.UUID_EXTRA, "uuid");
        ActivityController<Library> controller = Robolectric.buildActivity(Library.class, intent).setup();
        try {
            assertEquals(com.limelight.console.HomeShellTest.tvCapsule(), com.limelight.ui.TvAudit.topCapsule(controller.get()));
        } finally {
            controller.pause().stop().destroy();
        }
    }

    @Test
    @Config(qualifiers = "w412dp-h915dp-port-xxhdpi")
    public void onAPhoneTheTabsStackIconOverWord() {
        Intent intent = new Intent(RuntimeEnvironment.getApplication(), Library.class)
                .putExtra(AppView.NAME_EXTRA, "Tower").putExtra(AppView.UUID_EXTRA, "uuid");
        ActivityController<Library> controller = Robolectric.buildActivity(Library.class, intent).setup();
        try {
            com.google.android.material.button.MaterialButton tab = controller.get().findViewById(R.id.shell_settings);
            assertEquals(com.google.android.material.button.MaterialButton.ICON_GRAVITY_TEXT_TOP, tab.getIconGravity());
        } finally {
            controller.pause().stop().destroy();
        }
    }

    /** A remote reaches Search and the PC picker from the destinations, and they end in a wall. */
    @Test
    @Config(qualifiers = "w960dp-h540dp-land-television-xhdpi")
    public void onATelevisionRightWalksTheTopRow() {
        Intent intent = new Intent(RuntimeEnvironment.getApplication(), Library.class)
                .putExtra(AppView.NAME_EXTRA, "Tower").putExtra(AppView.UUID_EXTRA, "uuid");
        ActivityController<Library> controller = Robolectric.buildActivity(Library.class, intent).setup();
        try {
            Library screen = controller.get();
            assertEquals(R.id.home_search, screen.findViewById(R.id.shell_settings).getNextFocusRightId());
            assertEquals(R.id.home_pc, screen.findViewById(R.id.home_search).getNextFocusRightId());
            assertEquals(R.id.home_pc, screen.findViewById(R.id.home_pc).getNextFocusRightId());
        } finally {
            controller.pause().stop().destroy();
        }
    }

    /** Resume's ring reaches past the button; a clip on the way up would cut it. */
    @Test
    public void resumesRingIsNotCutInItsLine() {
        Intent intent = new Intent(RuntimeEnvironment.getApplication(), Library.class)
                .putExtra(AppView.NAME_EXTRA, "Tower").putExtra(AppView.UUID_EXTRA, "uuid");
        ActivityController<Library> controller = Robolectric.buildActivity(Library.class, intent).setup();
        try {
            android.view.View line = controller.get().findViewById(R.id.library_resume);
            android.view.View view = controller.get().findViewById(R.id.library_resume_button);
            while (view != line) {
                android.view.ViewGroup parent = (android.view.ViewGroup) view.getParent();
                assertFalse(parent.getClipChildren());
                view = parent;
            }
        } finally {
            controller.pause().stop().destroy();
        }
    }

    @Test
    @Config(qualifiers = "w960dp-h540dp-land-television-xhdpi")
    public void theRingIsNotCutWhereTheHeadEnds() {
        Intent intent = new Intent(RuntimeEnvironment.getApplication(), Library.class)
                .putExtra(AppView.NAME_EXTRA, "Tower").putExtra(AppView.UUID_EXTRA, "uuid");
        ActivityController<Library> controller = Robolectric.buildActivity(Library.class, intent).setup();
        try {
            android.view.ViewGroup frame = controller.get().findViewById(R.id.appFragmentContainer);
            assertFalse(frame.getClipChildren());
        } finally {
            controller.pause().stop().destroy();
        }
    }

    @Test
    @Config(qualifiers = "w411dp-h891dp-port-xxhdpi")
    public void onAPhoneTheGridEndsAboveTheBar() {
        Intent intent = new Intent(RuntimeEnvironment.getApplication(), Library.class)
                .putExtra(AppView.NAME_EXTRA, "Tower").putExtra(AppView.UUID_EXTRA, "uuid");
        ActivityController<Library> controller = Robolectric.buildActivity(Library.class, intent).setup().visible();
        try {
            Library screen = controller.get();
            android.widget.GridView grid = libraryWithRunningGame(screen, "sunshine-serverinfo.xml");
            int minFoot = screen.getResources().getDimensionPixelSize(R.dimen.nj_size_tab_bar_height)
                    + screen.getResources().getDimensionPixelSize(R.dimen.space_m);
            assertTrue("grid bottom padding (" + grid.getPaddingBottom() + ") >= " + minFoot,
                    grid.getPaddingBottom() >= minFoot);
        } finally {
            controller.pause().stop().destroy();
        }
    }

    /** A phone's page says what its games do: the keys have no line there, whatever was in the hand last. */
    @Test
    @Config(qualifiers = "w411dp-h891dp-port-xxhdpi")
    public void onAPhoneThereIsNoLineForTheKeys() {
        Intent intent = new Intent(RuntimeEnvironment.getApplication(), Library.class)
                .putExtra(AppView.NAME_EXTRA, "Tower").putExtra(AppView.UUID_EXTRA, "uuid");
        ActivityController<Library> controller = Robolectric.buildActivity(Library.class, intent).setup().visible();
        try {
            Library screen = controller.get();
            libraryWithRunningGame(screen, "sunshine-serverinfo.xml", 0);
            org.robolectric.Shadows.shadowOf(android.os.Looper.getMainLooper()).idle();
            screen.dispatchKeyEvent(new android.view.KeyEvent(0, 0, android.view.KeyEvent.ACTION_DOWN, android.view.KeyEvent.KEYCODE_BUTTON_A, 0, 0, 1, 0, 0,
                    android.view.InputDevice.SOURCE_GAMEPAD));
            assertEquals(View.GONE, screen.findViewById(R.id.library_focus_status).getVisibility());
        } finally {
            controller.pause().stop().destroy();
        }
    }

    /** At 2.0x font scale on TV, library_focus_status expands cleanly so KeyCapSpan pill borders are never clipped. */
    @Test
    @Config(qualifiers = "w960dp-h540dp-land-television-xhdpi", fontScale = 2.0f)
    @org.robolectric.annotation.GraphicsMode(org.robolectric.annotation.GraphicsMode.Mode.NATIVE)
    public void onATelevisionAtDoubleFontScaleKeycapHintsAreNotClipped() throws Exception {
        Intent intent = new Intent(RuntimeEnvironment.getApplication(), Library.class)
                .putExtra(AppView.UUID_EXTRA, "running-host").putExtra(AppView.NAME_EXTRA, "PC");
        ActivityController<Library> controller = Robolectric.buildActivity(Library.class, intent).setup().visible();
        try {
            Library screen = controller.get();
            libraryWithRunningGame(screen, "sunshine-serverinfo.xml");
            org.robolectric.shadows.ShadowLooper.idleMainLooper(100, java.util.concurrent.TimeUnit.MILLISECONDS);
            android.view.View root = screen.getWindow().getDecorView();
            int w = screen.getResources().getDisplayMetrics().widthPixels;
            int h = screen.getResources().getDisplayMetrics().heightPixels;
            root.measure(View.MeasureSpec.makeMeasureSpec(w, View.MeasureSpec.EXACTLY),
                    View.MeasureSpec.makeMeasureSpec(h, View.MeasureSpec.EXACTLY));
            root.layout(0, 0, w, h);

            TextView status = screen.findViewById(R.id.library_focus_status);
            assertEquals(View.VISIBLE, status.getVisibility());
            assertNotNull(status.getLayout());
            int capHeight = (int) Math.ceil(status.getPaint().getTextSize() * 20f / 14f);
            assertTrue("library_focus_status height (" + status.getHeight() + ") must hold KeyCapSpan capHeight (" + capHeight + ")",
                    status.getHeight() >= capHeight);
            assertTrue("library_focus_status height (" + status.getHeight() + ") must hold line bottom (" + status.getLayout().getLineBottom(0) + ")",
                    status.getHeight() >= status.getLayout().getLineBottom(0));
        } finally {
            controller.pause().stop().destroy();
        }
    }

    @Test
    @Config(qualifiers = "w960dp-h540dp-land-television-xhdpi")
    public void onATelevisionDpadDownFromThePcsTabFocusesTheFirstAppCard() {
        Intent intent = new Intent(RuntimeEnvironment.getApplication(), Library.class)
                .putExtra(AppView.UUID_EXTRA, "running-host").putExtra(AppView.NAME_EXTRA, "PC");
        ActivityController<Library> controller = Robolectric.buildActivity(Library.class, intent).setup().visible();
        try {
            Library screen = controller.get();
            android.widget.GridView grid = libraryWithRunningGame(screen, "sunshine-serverinfo.xml");
            com.limelight.ui.TvScreensPreviewTest.leaveTouchMode(screen);
            grid.setSelection(1);
            View pcsTab = screen.findViewById(R.id.shell_pcs);
            assertNotNull(pcsTab);
            assertTrue(pcsTab.requestFocus());
            assertTrue(pcsTab.isFocused());

            long now = android.os.SystemClock.uptimeMillis();
            assertTrue(screen.dispatchKeyEvent(new android.view.KeyEvent(now, now,
                    android.view.KeyEvent.ACTION_DOWN, android.view.KeyEvent.KEYCODE_DPAD_DOWN, 0)));
            assertTrue("grid takes focus on D-pad Down from PCs tab", grid.hasFocus());
            assertEquals("D-pad Down lands on the first app card", 0, grid.getSelectedItemPosition());
        } finally {
            controller.pause().stop().destroy();
        }
    }

    @Test
    @Config(qualifiers = "w960dp-h540dp-land-television-xhdpi")
    public void onATelevisionDownFromTheHeadsToolsReturnsToTheGameUpLeft() {
        downReturnsToTheGameUpLeft(R.id.library_refresh, R.id.library_options);
    }

    @Test
    @Config(qualifiers = "w800dp-h400dp-land-xhdpi")
    public void onAHandheldDownFromResumeReturnsToTheGameUpLeft() {
        downReturnsToTheGameUpLeft(R.id.library_resume_button, R.id.library_resume_button);
    }

    /** Up from the second game of the first row to {@code over}, and Down again; then the same Down from {@code beside}. */
    private static void downReturnsToTheGameUpLeft(int over, int beside) {
        ActivityController<Library> controller = runningLibrary();
        try {
            Library screen = controller.get();
            android.widget.GridView grid = libraryWithRunningGame(screen, "sunshine-serverinfo.xml");
            com.limelight.ui.TvScreensPreviewTest.leaveTouchMode(screen);
            idle();
            assertTrue("two games share the first row", grid.getNumColumns() > 1);
            assertTrue(grid.requestFocus());
            grid.setSelection(1);
            idle();
            com.limelight.ui.TvScreensPreviewTest.key(screen, android.view.KeyEvent.KEYCODE_DPAD_UP);
            assertTrue("Up reaches the head", screen.findViewById(over).isFocused());
            com.limelight.ui.TvScreensPreviewTest.key(screen, android.view.KeyEvent.KEYCODE_DPAD_DOWN);
            idle();
            assertTrue(grid.isFocused());
            assertEquals("Down comes back to the game Up left", 1, grid.getSelectedItemPosition());

            assertTrue(screen.findViewById(beside).requestFocus());
            com.limelight.ui.TvScreensPreviewTest.key(screen, android.view.KeyEvent.KEYCODE_DPAD_DOWN);
            idle();
            assertTrue(grid.isFocused());
            assertEquals(1, grid.getSelectedItemPosition());
        } finally {
            controller.pause().stop().destroy();
        }
    }
}
