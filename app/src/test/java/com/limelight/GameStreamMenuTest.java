/** Checks the Control Center against a running stream activity. */
package com.limelight;

import android.app.Application;
import android.view.View;

import androidx.appcompat.app.AlertDialog;
import androidx.core.view.ViewCompat;

import com.limelight.binding.video.PerformanceOverlay;
import com.limelight.nvstream.NvConnection;
import com.limelight.nvstream.StreamConfiguration;
import com.limelight.nvstream.http.ComputerDetails;
import com.limelight.nvstream.http.NvApp;
import com.limelight.nvstream.http.TestHosts;
import com.limelight.preferences.PreferenceConfiguration;
import com.limelight.ui.ControlCenterModel;
import com.limelight.ui.StreamMenu;
import com.limelight.ui.VideoScaling;

import org.junit.Test;
import org.junit.runner.RunWith;
import org.robolectric.Robolectric;
import org.robolectric.RobolectricTestRunner;
import org.robolectric.annotation.Config;
import org.robolectric.util.ReflectionHelpers;

import static org.junit.Assert.*;

@RunWith(RobolectricTestRunner.class)
@Config(sdk = 29, application = Application.class,
        shadows = PcViewLifecycleTest.NoNativeMoonBridge.class,
        instrumentedPackages = "com.limelight.nvstream.jni")
public class GameStreamMenuTest {
    private static Game streamingGame(String fixture) {
        return streamingGame(Game.class, fixture);
    }

    private static <T extends Game> T streamingGame(Class<T> type, String fixture) {
        return streamingGame(type, fixture, null);
    }

    /** {@code keys} records each key sent to the PC, {key, direction}; null leaves the connection's own input path. */
    private static <T extends Game> T streamingGame(Class<T> type, String fixture, java.util.List<int[]> keys) {
        T game = Robolectric.buildActivity(type).get();
        game.setTheme(R.style.StreamTheme);
        game.setContentView(R.layout.activity_game);
        PreferenceConfiguration prefs = new PreferenceConfiguration();
        ReflectionHelpers.setField(game, "prefConfig", prefs);
        NvApp app = new NvApp("Game", 73, false);
        ReflectionHelpers.setField(game, "app", app);
        ReflectionHelpers.setField(game, "foreground", true);
        ReflectionHelpers.setField(game, "connected", true);
        ReflectionHelpers.setField(game, "performanceOverlayView", game.findViewById(R.id.performanceOverlay));
        ReflectionHelpers.setField(game, "performanceOverlayScroll", game.findViewById(R.id.performanceOverlayScroll));
        NvConnection connection = new NvConnection(null, new ComputerDetails.AddressTuple("192.0.2.1", 47989), 47984,
                "test", new StreamConfiguration.Builder().setApp(app).build(), null, null) {
            @Override public void stop() {}
            @Override public boolean canSendInput() { return keys != null || super.canSendInput(); }
            @Override public void sendKeyboardInput(short key, byte direction, byte modifiers, byte flags) {
                if (keys != null) keys.add(new int[] {key & 0xffff, direction});
                else super.sendKeyboardInput(key, direction, modifiers, flags);
            }
        };
        ReflectionHelpers.setField(connection, "hostDetails", TestHosts.details(fixture));
        ReflectionHelpers.setField(game, "conn", connection);
        return game;
    }

    private static StreamMenu open(Game game) {
        game.showStreamMenu();
        StreamMenu menu = ReflectionHelpers.getField(game.menuActions, "streamMenuSheet");
        assertNotNull(menu);
        assertSame(menu.sheet(), ReflectionHelpers.getField(game, "streamMenu"));
        assertTrue(menu.sheet().isShowing());
        return menu;
    }

    @Test
    public void backOpensOneSectionedSheetTitledForTheStream() {
        Game game = streamingGame("rubylight-serverinfo.xml");
        game.onBackPressed();
        StreamMenu menu = ReflectionHelpers.getField(game.menuActions, "streamMenuSheet");
        assertNotNull("Back opens the stream menu", menu);
        assertEquals(StreamMenu.Page.MAIN, menu.page());
        assertEquals(com.limelight.ui.ControlCenterModel.QUICK, menu.module());
        assertNotNull(menu.row(StreamMenu.Item.QUIT_GAME));
        assertNotNull(menu.reveal(StreamMenu.Item.BITRATE));
        menu.sheet().dismiss();
        idle();
        assertNull(ReflectionHelpers.getField(game.menuActions, "streamMenuSheet"));
        assertNull(ReflectionHelpers.getField(game, "streamMenu"));
    }

    /** Hold Guide after a tap: the first tile shows focus at once, so the first D-pad press moves it. */
    @Test
    public void aControllerOpenedMenuShowsFocusOnItsFirstTile() {
        Game game = streamingGame("rubylight-serverinfo.xml");
        game.showStreamMenuFromController();
        StreamMenu menu = ReflectionHelpers.getField(game.menuActions, "streamMenuSheet");
        assertNotNull(menu);
        idle();
        View focused = menu.sheet().getWindow().getDecorView().findFocus();
        assertNotNull("a tile has focus", focused);
        assertSame(menu.grid().getChildAt(0), focused);
        assertFalse(focused.isInTouchMode());
        menu.sheet().dismiss();
        idle();
    }

    /** Records how an unhandled Back opened the menu; the stream's own key handling is left out. */
    public static class BackGame extends Game {
        String opened;
        @Override public boolean handleKeyUp(android.view.KeyEvent event) { return false; }
        @Override public void showStreamMenu() { opened = "touch"; }
        @Override public void showStreamMenuFromController() { opened = "controller"; }
    }

    private static String openedByBack(int source) {
        BackGame game = streamingGame(BackGame.class, "rubylight-serverinfo.xml");
        android.view.KeyEvent up = new android.view.KeyEvent(0, 0, android.view.KeyEvent.ACTION_UP,
                android.view.KeyEvent.KEYCODE_BACK, 0, 0, 3, 0, android.view.KeyEvent.FLAG_TRACKING, source);
        assertTrue(game.onKeyUp(android.view.KeyEvent.KEYCODE_BACK, up));
        return game.opened;
    }

    /**
     * On the Retroid a menu opened by the controller's Back showed no focus, unlike one opened by Guide: a Back from a
     * controller, D-pad or remote opens it as a controller does (first tile focused), the touch Back as a touch does.
     */
    @Test
    public void aControllerOrRemoteBackOpensTheMenuFocusedAndTheTouchBackDoesNot() {
        assertEquals("gamepad Back", "controller",
                openedByBack(android.view.InputDevice.SOURCE_GAMEPAD | android.view.InputDevice.SOURCE_KEYBOARD));
        assertEquals("D-pad Back", "controller", openedByBack(android.view.InputDevice.SOURCE_DPAD));
        assertEquals("navigation bar or gesture Back", "touch", openedByBack(android.view.InputDevice.SOURCE_KEYBOARD));
    }

    @Test
    public void anActionRunsAfterTheMenuClosesAndQuickTogglesStayOpen() {
        Game game = streamingGame("rubylight-serverinfo.xml");
        StreamMenu menu = open(game);
        PreferenceConfiguration prefs = ReflectionHelpers.getField(game, "prefConfig");
        assertFalse(prefs.enablePerfOverlay);
        menu.reveal(StreamMenu.Item.OVERLAY).performClick();
        assertTrue("The overlay toggles in place", prefs.enablePerfOverlay);
        assertEquals(View.VISIBLE, game.findViewById(R.id.performanceOverlayScroll).getVisibility());
        assertTrue(menu.sheet().isShowing());
        assertTrue(menu.row(StreamMenu.Item.OVERLAY).isChecked());

        menu.reveal(StreamMenu.Item.CLIPBOARD_RECEIVE).performClick();
        assertFalse(menu.sheet().isShowing());
        idle();
        assertNull(ReflectionHelpers.getField(game.menuActions, "streamMenuSheet"));
    }

    @Test
    public void theOverlayPageStaysOpenAndShowsEachNewChoice() {
        Game game = streamingGame("rubylight-serverinfo.xml");
        PreferenceConfiguration prefs = ReflectionHelpers.getField(game, "prefConfig");
        android.content.SharedPreferences stored = android.preference.PreferenceManager.getDefaultSharedPreferences(game);
        prefs.enablePerfOverlay = true;
        game.findViewById(R.id.performanceOverlayScroll).setVisibility(View.VISIBLE);
        StreamMenu menu = open(game);
        menu.reveal(StreamMenu.Item.OVERLAY_PAGE).performClick();
        menu.row(StreamMenu.Item.OVERLAY_BOTTOM_RIGHT).performClick();
        idle();
        assertSame(menu.sheet(), game.streamMenu);
        assertEquals(StreamMenu.Page.OVERLAY, menu.page());
        assertEquals(game.getString(R.string.stream_choice_selected),
                ViewCompat.getStateDescription(menu.row(StreamMenu.Item.OVERLAY_BOTTOM_RIGHT)));
        assertEquals("bottom_right", stored.getString("performance_overlay_position", ""));
        assertEquals("bottom_right", prefs.overlayPosition);
        assertTrue("A corner leaves the overlay on", prefs.enablePerfOverlay);

        menu.row(StreamMenu.Item.OVERLAY_OFF).performClick();
        idle();
        assertTrue(menu.sheet().isShowing());
        assertEquals(game.getString(R.string.stream_choice_selected),
                ViewCompat.getStateDescription(menu.row(StreamMenu.Item.OVERLAY_OFF)));
        assertFalse(prefs.enablePerfOverlay);
        assertFalse(stored.getBoolean("checkbox_enable_perf_overlay", true));
        assertEquals(View.GONE, game.findViewById(R.id.performanceOverlayScroll).getVisibility());

        StreamMenu.Options options = ReflectionHelpers.callInstanceMethod(game.menuActions, "streamMenuOptions");
        assertFalse(options.overlayShown);
        assertEquals("bottom_right", options.overlayPosition);
        menu.sheet().dismiss();
        idle();
    }

    @Test
    public void theOpenMenusLightFollowsTheMeasuredStreamWithTheOverlayOffAndMutingLeavesItAlone() {
        Game game = GameRecoveryTestSupport.establishedGame();
        game.setTheme(R.style.StreamTheme);
        game.setContentView(R.layout.activity_game);
        ReflectionHelpers.setField(game.conn, "hostDetails", TestHosts.details("rubylight-serverinfo.xml"));
        game.prefConfig.enablePerfOverlay = false;
        game.localStreamMuted = true;
        Object telemetry = ReflectionHelpers.getField(game.decoderRenderer, "telemetry");
        ReflectionHelpers.setField(telemetry, "health", PerformanceOverlay.Health.GOOD);
        StreamMenu menu = open(game);
        StreamMenu.Options muted = ReflectionHelpers.callInstanceMethod(game.menuActions, "streamMenuOptions");
        assertEquals(PerformanceOverlay.Health.GOOD, muted.health);
        assertFalse(muted.pictureGone);
        int[] refreshes = {0};
        ReflectionHelpers.setField(menu, "options", (java.util.function.Supplier<StreamMenu.Options>) () -> {
            refreshes[0]++;
            return ReflectionHelpers.callInstanceMethod(game.menuActions, "streamMenuOptions");
        });
        org.robolectric.shadows.ShadowLooper.idleMainLooper(7, java.util.concurrent.TimeUnit.SECONDS);
        assertEquals("nothing changed, nothing is drawn", 0, refreshes[0]);
        ReflectionHelpers.setField(telemetry, "health", PerformanceOverlay.Health.POOR);
        org.robolectric.shadows.ShadowLooper.idleMainLooper(4, java.util.concurrent.TimeUnit.SECONDS);
        assertEquals("told once", 1, refreshes[0]);
        menu.sheet().dismiss();
        idle();
    }

    @Test
    public void choosingAndCancellingScalingReturnToPictureAndBackRetracesMore() {
        Game game = GameRecoveryTestSupport.establishedGame();
        game.setTheme(R.style.StreamTheme);
        game.setContentView(R.layout.activity_game);
        ReflectionHelpers.setField(game.conn, "hostDetails", TestHosts.details("rubylight-serverinfo.xml"));
        game.prefConfig.upscalingMode = com.limelight.binding.video.UpscalingPolicy.Mode.OFF;
        game.prefConfig.videoScaling = VideoScaling.FIT;
        game.renderView = game.findViewById(R.id.surfaceView);
        StreamMenu menu = open(game);
        menu.row(StreamMenu.Item.MORE).performClick();
        menu.select(ControlCenterModel.PICTURE);
        View scaling = menu.row(StreamMenu.Item.VIDEO_SCALING);
        assertTrue(scaling.requestFocusFromTouch());
        scaling.performClick();
        idle();
        assertFalse("Only the picker is on screen", menu.sheet().isShowing());
        assertEquals(1, game.suppressPipRefCount);
        android.widget.ListView choices = ((AlertDialog) game.streamMenu).getListView();
        choices.performItemClick(choices.getAdapter().getView(VideoScaling.FILL, null, choices),
                VideoScaling.FILL, choices.getAdapter().getItemId(VideoScaling.FILL));
        idle();
        assertEquals(VideoScaling.FILL, game.prefConfig.videoScaling);
        assertSame(menu.sheet(), game.streamMenu);
        assertTrue(menu.sheet().isShowing());
        assertEquals(ControlCenterModel.PICTURE, menu.module());
        assertTrue(menu.row(StreamMenu.Item.VIDEO_SCALING).hasFocus());
        assertEquals(1, game.suppressPipRefCount);

        menu.row(StreamMenu.Item.VIDEO_SCALING).performClick();
        game.streamMenu.onBackPressed();
        idle();
        assertSame(menu.sheet(), game.streamMenu);
        assertNotNull(menu.row(StreamMenu.Item.VIDEO_SCALING));
        assertEquals(VideoScaling.FILL, game.prefConfig.videoScaling);
        menu.sheet().onBackPressed();
        assertNull("Back goes to the modules", menu.row(StreamMenu.Item.MORE));
        menu.sheet().onBackPressed();
        assertNotNull(menu.row(StreamMenu.Item.MORE));
        menu.sheet().onBackPressed();
        idle();
        assertNull(game.streamMenu);
        assertEquals(0, game.suppressPipRefCount);
    }

    @Test
    public void firstRowEditorTakesTheControllerAndReturnsToQuick() {
        Game game = streamingGame("rubylight-serverinfo.xml");
        StreamMenu menu = open(game);
        menu.row(StreamMenu.Item.MORE).performClick();
        menu.select(ControlCenterModel.QUICK);
        for (int visit = 0; visit < 2; visit++) {
            java.util.ArrayList<View> buttons = new java.util.ArrayList<>();
            menu.sheet().getWindow().getDecorView().findViewsWithText(buttons,
                    game.getString(R.string.title_control_center_favorites), View.FIND_VIEWS_WITH_TEXT);
            assertEquals(1, buttons.size());
            assertTrue(buttons.get(0).requestFocusFromTouch());
            buttons.get(0).performClick();
            idle();
            assertTrue(game.streamMenu instanceof com.limelight.ui.ActionSheet);
            assertEquals(1, game.suppressPipRefCount);
            assertFalse(menu.sheet().isShowing());
            android.app.Dialog editor = game.streamMenu;
            assertSame(game, editor.getOwnerActivity());
            View body = ReflectionHelpers.getField(editor, "body");
            assertNotNull("keeps clear of the fold and a TV's edges", body.getTag(R.id.adaptive_layout));
            if (visit == 0) {
                game.steerStreamMenu(android.view.KeyEvent.KEYCODE_BUTTON_B);
                idle();
                assertSame(menu.sheet(), game.streamMenu);
                assertEquals(ControlCenterModel.QUICK, menu.module());
                assertTrue(menu.row(StreamMenu.Item.FIRST_ROW).hasFocus());
            } else {
                game.connected = false;
                game.streamMenu.dismiss();
                idle();
                assertNull(game.streamMenu);
                assertEquals(0, game.suppressPipRefCount);
            }
            assertFalse(editor.isShowing());
        }
    }

    @Test
    public void aSettingCannotReopenTheMenuAfterTheStreamEnds() {
        Game game = streamingGame("rubylight-serverinfo.xml");
        StreamMenu menu = open(game);
        menu.reveal(StreamMenu.Item.TOUCH_MODE).performClick();
        assertTrue(game.streamMenu instanceof AlertDialog);
        game.connected = false;
        game.streamMenu.dismiss();
        idle();
        assertFalse(menu.sheet().isShowing());
        assertNull(game.streamMenu);
        assertEquals(0, game.suppressPipRefCount);
    }

    @Test
    public void backInTheOverlayPageReturnsToTheStreamMenu() {
        Game game = streamingGame("rubylight-serverinfo.xml");
        StreamMenu menu = open(game);
        menu.reveal(StreamMenu.Item.OVERLAY_PAGE).performClick();
        assertEquals(StreamMenu.Page.OVERLAY, menu.page());
        menu.sheet().onBackPressed();
        assertEquals(StreamMenu.Page.MAIN, menu.page());
        assertTrue(menu.sheet().isShowing());
        assertSame(menu.sheet(), ReflectionHelpers.getField(game, "streamMenu"));
        menu.sheet().onBackPressed();
        assertNotNull(menu.row(StreamMenu.Item.MORE));
        menu.sheet().onBackPressed();
        assertFalse(menu.sheet().isShowing());
        idle();
        assertNull(ReflectionHelpers.getField(game, "streamMenu"));
    }

    @Test
    public void aUsbDriverPadStepsBackAndChoosesInTheMenu() {
        Game game = streamingGame("rubylight-serverinfo.xml");
        StreamMenu menu = open(game);
        menu.reveal(StreamMenu.Item.OVERLAY_PAGE).performClick();
        game.steerStreamMenu(android.view.KeyEvent.KEYCODE_BUTTON_B);
        assertEquals("B returns from the page", StreamMenu.Page.MAIN, menu.page());
        assertTrue(menu.sheet().isShowing());
        View disconnect = menu.row(StreamMenu.Item.DISCONNECT);
        disconnect.setFocusableInTouchMode(true);
        assertTrue(disconnect.requestFocus());
        game.steerStreamMenu(android.view.KeyEvent.KEYCODE_DPAD_CENTER);
        assertFalse("A chooses the focused row", menu.sheet().isShowing());
        idle();
        assertNull(ReflectionHelpers.getField(game, "streamMenu"));
        game.steerStreamMenu(android.view.KeyEvent.KEYCODE_BUTTON_B);
        assertFalse(game.isFinishing());
    }

    @Test
    public void quitGameAsksFirstInTheErrorColour() {
        Game game = streamingGame("rubylight-serverinfo.xml");
        StreamMenu menu = open(game);
        MaterialButtonColors.assertRedCapsule(menu.row(StreamMenu.Item.QUIT_GAME));
        ReflectionHelpers.callInstanceMethod(game.menuActions, "confirmQuitApp");
        androidx.appcompat.app.AlertDialog dialog = ReflectionHelpers.getField(game, "streamMenu");
        try {
            assertTrue(dialog.isShowing());
            assertEquals(game.getString(R.string.stream_quit_game),
                    dialog.getButton(androidx.appcompat.app.AlertDialog.BUTTON_POSITIVE).getText().toString());
            dialog.getButton(androidx.appcompat.app.AlertDialog.BUTTON_NEGATIVE).performClick();
            assertNull("Cancelling quits nothing", ReflectionHelpers.getField(game, "streamMenuAction"));
        } finally {
            dialog.dismiss();
        }
    }

    @Test
    public void aWheelQualityShortcutUsesTheSameSliderAndBackAsTheFirstPage() {
        Game game = streamingGame("rubylight-serverinfo.xml");
        game.currentBitrate = 32000;
        game.menuActions.runWheelTile("bitrate");
        idle();
        StreamMenu menu = ReflectionHelpers.getField(game.menuActions, "streamMenuSheet");
        assertNotNull(menu);
        assertEquals(com.limelight.ui.ControlCenterModel.PICTURE, menu.module());
        android.view.View slider = ReflectionHelpers.callInstanceMethod(menu, "bitrateSlider");
        assertNotNull(slider);
        assertSame(menu.row(StreamMenu.Item.BITRATE).getParent().getParent(), slider.getParent().getParent());
        menu.back();
        assertNotNull(menu.row(StreamMenu.Item.MORE));
        assertNull(ReflectionHelpers.callInstanceMethod(menu, "bitrateSlider"));
        menu.row(StreamMenu.Item.BITRATE).performClick();
        assertNotNull(ReflectionHelpers.callInstanceMethod(menu, "bitrateSlider"));
        menu.sheet().dismiss();
    }

    @Test
    public void gameStreamGetsNoHostSectionAndNoQualitySection() {
        Game game = streamingGame("gamestream-serverinfo.xml");
        StreamMenu menu = open(game);
        for (String module : menu.modules()) {
            menu.select(module);
            for (StreamMenu.Entry entry : menu.entries()) {
                assertNotEquals(entry.toString(), StreamMenu.Section.HOST, entry.section);
                assertNotEquals(entry.toString(), StreamMenu.Section.QUALITY, entry.section);
            }
        }
        assertFalse("nothing of the PC's to show", menu.modules().contains(com.limelight.ui.ControlCenterModel.PC));
        menu.sheet().dismiss();
    }

    /**
     * A shortcut tile ran nothing when input had been released before the menu opened: the shortcut waits for the menu
     * to close, captures input and then reaches the PC.
     */
    @Test
    public void aShortcutTileReachesThePcAfterTheMenuClosesEvenWithInputReleasedBefore() {
        java.util.List<int[]> keys = new java.util.ArrayList<>();
        Game game = streamingGame(Game.class, "rubylight-serverinfo.xml", keys);
        ReflectionHelpers.setField(game, "keyboardTranslator", new com.limelight.binding.input.KeyboardTranslator());
        ReflectionHelpers.setField(game, "inputCaptureProvider", new com.limelight.binding.input.capture.InputCaptureProvider() { });
        ReflectionHelpers.setField(game, "grabbedInput", false);
        com.limelight.binding.input.KeyboardShortcuts.save(game, java.util.Collections.singletonList(new com.limelight.binding.input.KeyboardShortcuts.Shortcut(
                "a", "Switch", com.limelight.binding.input.KeyboardShortcuts.parseChord("ALT+TAB"))));
        StreamMenu menu = open(game);
        // The library puts saved chords first. Opening it alone must never send one.
        menu.reveal(StreamMenu.Item.SHORTCUTS).performClick();
        assertEquals(StreamMenu.Page.SHORTCUTS, menu.page());
        assertTrue(keys.isEmpty());
        java.util.ArrayDeque<View> pending = new java.util.ArrayDeque<>();
        pending.add(menu.sheet().getWindow().getDecorView());
        View tile = null;
        while (!pending.isEmpty()) {
            View child = pending.remove();
            // The edit row bears the same saved name but opens the editor.
            if (child instanceof com.limelight.ui.TileGrid.Tile button
                    && button.getText().toString().startsWith("Switch")) {
                tile = child;
                break;
            }
            if (child instanceof android.view.ViewGroup) {
                android.view.ViewGroup group = (android.view.ViewGroup) child;
                for (int i = 0; i < group.getChildCount(); i++) pending.add(group.getChildAt(i));
            }
        }
        assertNotNull("the saved shortcut is a tile in Shortcuts", tile);
        assertTrue(tile.performClick());
        assertFalse(menu.sheet().isShowing());
        assertTrue("nothing goes out while the menu is up", keys.isEmpty());
        runMenuAction(game);
        assertEquals("pressed, and held for a moment", 2, keys.size());
        org.robolectric.Shadows.shadowOf(android.os.Looper.getMainLooper()).idleFor(java.time.Duration.ofMillis(GameKeyboardInput.SHORTCUT_HOLD_MS));
        assertEquals(4, keys.size());
        assertTrue(ReflectionHelpers.<Boolean>getField(game, "grabbedInput"));
    }

    /**
     * The header named the size asked for in Settings: a host without 4K streams 1080p, native and host-chosen sizes
     * differ from the setting, and a reconfigure changes it mid-stream. It names the size the decoder gets.
     */
    @Test
    public void theHeaderNamesTheNegotiatedSizeNotTheOneAskedFor() {
        Game game = streamingGame("rubylight-serverinfo.xml");
        PreferenceConfiguration prefs = ReflectionHelpers.getField(game, "prefConfig");
        prefs.width = 3840;
        prefs.height = 2160;
        StreamMenu.Options unknown = ReflectionHelpers.callInstanceMethod(game.menuActions, "streamMenuOptions");
        assertEquals("unknown until the decoder is set up", 0, unknown.streamWidth);
        // The decoder set up for what the host negotiated: 1080p.
        ReflectionHelpers.setField(game, "streamWidth", 1920);
        ReflectionHelpers.setField(game, "streamHeight", 1080);
        StreamMenu.Options options = ReflectionHelpers.callInstanceMethod(game.menuActions, "streamMenuOptions");
        assertEquals(1920, options.streamWidth);
        assertEquals(1080, options.streamHeight);
        // Every size the decoder reports is kept, also one the window already follows.
        prefs.width = 2560;
        prefs.height = 1440;
        game.videoOutput.applyStreamSize(2560, 1440);
        options = ReflectionHelpers.callInstanceMethod(game.menuActions, "streamMenuOptions");
        assertEquals(2560, options.streamWidth);
        assertEquals(1440, options.streamHeight);
    }

    /**
     * The header must follow a split screen reconfiguration from 1600 × 900 to 948 × 970 while the menu stays open.
     */
    @Test
    public void theOpenMenusHeaderFollowsAReconfigure() {
        Game game = streamingGame("rubylight-serverinfo.xml");
        PreferenceConfiguration prefs = ReflectionHelpers.getField(game, "prefConfig");
        prefs.width = 1600;
        prefs.height = 900;
        ReflectionHelpers.setField(game, "streamWidth", 1600);
        ReflectionHelpers.setField(game, "streamHeight", 900);
        ReflectionHelpers.setField(game, "streamFps", 60);
        StreamMenu menu = open(game);
        assertTrue(menu.sheet().subtitle().getText().toString(),
                menu.sheet().subtitle().getText().toString().startsWith("1600 × 900 · 60 fps"));
        // As the window already shows it, so only the size the frames come in changes.
        prefs.width = 948;
        prefs.height = 970;
        game.videoOutput.applyStreamSize(948, 970);
        assertTrue(menu.sheet().subtitle().getText().toString(),
                menu.sheet().subtitle().getText().toString().startsWith("948 × 970 · 60 fps"));
        menu.sheet().dismiss();
        idle();
    }

    // The chosen item runs once the menu is gone and the stream has focus: give it that focus.
    /**
     * Issue 142: the menu takes the system keyboard away while it is open, so its Keyboard tile (Y) read it as closed
     * and opened it again. The tile closes a keyboard that was open when the menu opened.
     */
    @Test
    public void theKeyboardTileClosesASystemKeyboardThatWasOpenWhenTheMenuOpened() {
        java.util.List<int[]> keys = new java.util.ArrayList<>();
        Game game = streamingGame(Game.class, "rubylight-serverinfo.xml", keys);
        ReflectionHelpers.setField(game, "keyboardTranslator", new com.limelight.binding.input.KeyboardTranslator());
        ReflectionHelpers.setField(game, "inputCaptureProvider", new com.limelight.binding.input.capture.InputCaptureProvider() { });
        com.limelight.ui.StreamView stream = game.findViewById(R.id.surfaceView);
        ReflectionHelpers.setField(game, "streamView", stream);
        com.limelight.ui.LegacyKeyboardInsets legacy = new com.limelight.ui.LegacyKeyboardInsets(game,
                game.findViewById(android.R.id.content), (visible, bottom) -> { });
        ReflectionHelpers.setField(game, "legacyKeyboard", legacy);
        android.view.inputmethod.InputMethodManager input = (android.view.inputmethod.InputMethodManager)
                game.getSystemService(android.content.Context.INPUT_METHOD_SERVICE);
        stream.requestFocus();
        input.showSoftInput(stream, 0);
        ReflectionHelpers.setField(legacy, "visible", true);

        StreamMenu menu = open(game);
        // The menu window has the focus: the keyboard is gone until the stream has it again.
        ReflectionHelpers.setField(legacy, "visible", false);
        assertTrue("Y runs the Keyboard tile", menu.hotkey(android.view.KeyEvent.KEYCODE_BUTTON_Y));
        assertFalse(menu.sheet().isShowing());
        runMenuAction(game);
        assertFalse("The tile closed the keyboard", org.robolectric.Shadows.shadowOf(input).isSoftInputVisible());

        // With the keyboard closed as the menu opens, the same tile opens it.
        menu = open(game);
        assertTrue(menu.hotkey(android.view.KeyEvent.KEYCODE_BUTTON_Y));
        runMenuAction(game);
        assertTrue(org.robolectric.Shadows.shadowOf(input).isSoftInputVisible());
    }

    @Test
    public void streamMenuShowsResetZoomWhenPannedAtOneXOrZoomedOut() {
        Game game = streamingGame("rubylight-serverinfo.xml");
        com.limelight.ui.StreamView stream = game.findViewById(R.id.surfaceView);
        ReflectionHelpers.setField(game, "streamView", stream);
        com.limelight.ui.DesktopGestures desktop = new com.limelight.ui.DesktopGestures(game, stream, () -> { }, () -> { });
        desktop.viewport().resize(800, 400);
        ReflectionHelpers.setField(game, "desktopGestures", desktop);

        StreamMenu.Options idleOptions = ReflectionHelpers.callInstanceMethod(game.menuActions, "streamMenuOptions");
        assertFalse(idleOptions.zoomed);

        desktop.viewport().pan(-100, 50);
        StreamMenu.Options pannedOptions = ReflectionHelpers.callInstanceMethod(game.menuActions, "streamMenuOptions");
        assertTrue(pannedOptions.zoomed);

        desktop.viewport().reset();
        desktop.viewport().zoom(0.6f, 400, 200);
        StreamMenu.Options zoomedOutOptions = ReflectionHelpers.callInstanceMethod(game.menuActions, "streamMenuOptions");
        assertTrue(zoomedOutOptions.zoomed);
    }

    @Test
    public void controlStreamQuickSuspendUpdatesOpenMenuAndStatusLine() {
        Game game = streamingGame("rubylight-serverinfo.xml");
        StreamMenu menu = open(game);
        com.limelight.nvstream.jni.MoonBridge.setupBridge(null, null, game, null);
        try {
            com.limelight.nvstream.jni.MoonBridge.bridgeClQuickSuspend(0, 1, 0, 0, 0L);
            idle();
            assertNull("an unsolicited state cannot grant permission", menu.reveal(StreamMenu.Item.SUSPEND_GAME));
            ReflectionHelpers.setField(game.conn, "nativeQuickSuspend", true);
            com.limelight.nvstream.jni.MoonBridge.bridgeClQuickSuspend(0, 2, 0, 2, 1_763_772_200_000L);
            idle();
            assertNotNull("open Control Center switches to Resume game", menu.reveal(StreamMenu.Item.RESUME_GAME));
            assertTrue("paused status stays in stream notes",
                    game.messages.notes().contains(game.getString(R.string.quick_suspend_paused)));

            com.limelight.nvstream.jni.MoonBridge.bridgeClQuickSuspend(0, 1, 0, 0, 0L);
            idle();
            assertNotNull("open Control Center switches back to Suspend game", menu.reveal(StreamMenu.Item.SUSPEND_GAME));
            assertFalse("paused status clears on resume",
                    game.messages.notes().contains(game.getString(R.string.quick_suspend_paused)));
        } finally {
            com.limelight.nvstream.jni.MoonBridge.cleanupBridge();
            menu.sheet().dismiss();
            idle();
        }
    }

    @Test
    public void oneHzStreamDvrStateTickUsesTextOnlyRefreshWithoutRebuildingStreamMenu() {
        Game game = streamingGame("rubylight-serverinfo.xml");
        game.streamDvr = new com.limelight.ui.StreamMenuDvrSection(
                game, (id, op, dur) -> true, text -> { }, android.os.SystemClock::elapsedRealtime);
        game.streamDvr.setOnChange(game.menuActions::refreshStreamMenu);
        StreamMenu menu = open(game);
        try {
            com.limelight.nvstream.jni.MoonBridge.setupBridge(null, null, game, null);
            // StreamMenuDvrSection.RECORDING = 2, NONE = 0
            com.limelight.nvstream.jni.MoonBridge.bridgeClDvrState(0, 2, 0, 30, 0, 5, 0L, 0L);
            idle();

            com.google.android.material.button.MaterialButton saveBefore = menu.reveal(StreamMenu.Item.SAVE_CLIP);
            com.google.android.material.button.MaterialButton recordBefore = menu.reveal(StreamMenu.Item.RECORD);
            assertNotNull(saveBefore);
            assertNotNull(recordBefore);
            saveBefore.requestFocus();
            assertTrue(saveBefore.hasFocus());

            // 1 Hz timer tick while still recording updates labels in-place without rebuilding views or losing focus.
            com.limelight.nvstream.jni.MoonBridge.bridgeClDvrState(0, 2, 0, 30, 0, 6, 0L, 0L);
            idle();

            assertSame("Save clip view must be retained across 1 Hz ticks", saveBefore, menu.reveal(StreamMenu.Item.SAVE_CLIP));
            assertSame("Record view must be retained across 1 Hz ticks", recordBefore, menu.reveal(StreamMenu.Item.RECORD));
            assertTrue("Focus must remain on Save clip across 1 Hz ticks", saveBefore.hasFocus());
            assertFalse("notifyingTextOnly flag resets cleanly", game.streamDvr.isNotifyingTextOnly());

            java.util.List<String> shownTexts = new java.util.ArrayList<>();
            java.util.ArrayDeque<View> queue = new java.util.ArrayDeque<>();
            queue.add(menu.sheet().getWindow().getDecorView());
            while (!queue.isEmpty()) {
                View v = queue.pop();
                if (v instanceof android.widget.TextView) {
                    shownTexts.add(((android.widget.TextView) v).getText().toString());
                }
                if (v instanceof android.view.ViewGroup) {
                    for (int i = 0; i < ((android.view.ViewGroup) v).getChildCount(); i++) {
                        queue.add(((android.view.ViewGroup) v).getChildAt(i));
                    }
                }
            }
            assertTrue(shownTexts.toString(), shownTexts.contains("Recording 00:06"));
            assertTrue(shownTexts.toString(), shownTexts.contains("Last 30 s ready"));
        } finally {
            com.limelight.nvstream.jni.MoonBridge.cleanupBridge();
            menu.sheet().dismiss();
            idle();
        }
    }

    private static void runMenuAction(Game game) {
        idle();
        WindowFocusActionQueue queue = ReflectionHelpers.getField(game, "windowFocusActions");
        queue.runPending(true, android.os.SystemClock.uptimeMillis());
    }

    private static void idle() {
        org.robolectric.Shadows.shadowOf(android.os.Looper.getMainLooper()).idle();
    }

    /** The one way out that ends the game wears the Obsidian Ruby outlined soft-danger capsule ink. */
    static final class MaterialButtonColors {
        static void assertRedCapsule(com.google.android.material.button.MaterialButton button) {
            int ink = androidx.core.content.ContextCompat.getColor(button.getContext(), R.color.nj_color_danger_text);
            assertEquals(ink, button.getCurrentTextColor());
        }
    }
}
