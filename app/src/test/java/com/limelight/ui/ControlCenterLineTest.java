package com.limelight.ui;

import android.app.Activity;
import android.app.Application;
import android.content.Context;
import android.graphics.Bitmap;
import android.graphics.Canvas;
import android.graphics.Color;
import android.graphics.RectF;
import android.preference.PreferenceManager;
import android.text.Spanned;
import android.text.style.ForegroundColorSpan;
import android.view.KeyEvent;
import android.view.View;
import android.view.ViewGroup;
import android.view.inspector.WindowInspector;
import android.widget.TextView;

import androidx.core.graphics.ColorUtils;

import com.google.android.material.button.MaterialButton;
import com.google.android.material.color.MaterialColors;
import com.limelight.R;
import com.limelight.binding.video.PerformanceOverlay;
import com.limelight.console.ConnectionInfo;
import com.limelight.nvstream.http.NvApp;

import org.junit.After;
import org.junit.Before;
import org.junit.Test;
import org.junit.runner.RunWith;
import org.robolectric.Robolectric;
import org.robolectric.RobolectricTestRunner;
import org.robolectric.RuntimeEnvironment;
import org.robolectric.Shadows;
import org.robolectric.annotation.Config;
import org.robolectric.annotation.GraphicsMode;

import java.io.File;
import java.util.ArrayDeque;
import java.util.ArrayList;
import java.util.Arrays;
import java.util.LinkedHashSet;
import java.util.List;
import java.util.Set;

import static com.limelight.ui.ControlCenterTest.*;
import static com.limelight.ui.StreamMenu.Item.*;
import static com.limelight.ui.StreamMenuTestSupport.*;
import static org.junit.Assert.*;

/**
 * The Control Center's first page: one row at the bottom of a game nothing dims, Return to stream in its exact middle. An upright phone
 * has it wholly under the picture, a phone on its side as two rails at the picture's sides. Picture turns the row into one slider whose
 * Undo brings back what was set, the line over it says how the stream is doing and helps where something real can, and More is a grid of
 * three to a row. A remote reaches everything and is held nowhere, and closing leaves nothing behind.
 */
@RunWith(RobolectricTestRunner.class)
@Config(sdk = 34, application = Application.class, qualifiers = ControlCenterLineTest.TABLET)
@GraphicsMode(GraphicsMode.Mode.NATIVE)
public class ControlCenterLineTest {
    static final String TABLET = "w1280dp-h800dp-land-hdpi", PHONE = "w412dp-h915dp-port-xhdpi", PHONE_SMALL = "w360dp-h640dp-port-xhdpi",
            PHONE_SIDE = "w915dp-h412dp-land-xhdpi", PHONE_SIDE_LOW = "w800dp-h360dp-land-xhdpi";
    private static final String[] EVERY = {TABLET, HANDHELD, TELEVISION, PHONE, PHONE_UPRIGHT, PHONE_SMALL, PHONE_SIDE, PHONE_SIDE_LOW};
    /** The row as the design has it, from the start to the end. */
    private static final List<StreamMenu.Item> ROW = Arrays.asList(KEYBOARD, SCREENSHOT, OVERLAY, MICROPHONE, STREAM_MUTE, CLOSE,
            RATE_CHANGE, CLIPBOARD_SEND, MORE, DISCONNECT, QUIT_GAME);

    /** A stream that can do all the row has, and the menu over it. */
    private static final class Stream implements AutoCloseable {
        final org.robolectric.android.controller.ActivityController<Activity> controller =
                Robolectric.buildActivity(Activity.class).setup().visible();
        final Activity activity = controller.get();
        final StreamMenu.Options state;
        final List<StreamMenu.Item> chosen = new ArrayList<>();
        final List<Integer> rates = new ArrayList<>();
        // What the PC still has to answer, where a test holds its answers back.
        final ArrayDeque<Runnable> answers = new ArrayDeque<>();
        boolean slow;
        int read;
        final StreamMenu menu;

        Stream() throws Exception {
            this(full());
        }

        Stream(StreamMenu.Options state) {
            this.state = state;
            if (state.bitrateChange != null) state.bitrateChange = this::ask;
            state.bitrateRestore = (mode, kbps) -> {
                if (mode != StreamMenuModel.LiveBitrate.AUTO) state.bitrateModeChange.accept(mode);
                if (kbps > 0) ask(kbps);
                if (mode == StreamMenuModel.LiveBitrate.AUTO) later(() -> state.bitrateModeChange.accept(mode));
            };
            state.bitrateModeChange = mode -> {
                state.automaticBitrateOn = mode == StreamMenuModel.LiveBitrate.AUTO;
                state.keepBitrateOn = mode == StreamMenuModel.LiveBitrate.KEEP;
            };
            activity.setTheme(R.style.StreamTheme);
            menu = new StreamMenu(activity, () -> {
                read++;
                return state;
            }, item -> {
                chosen.add(item);
                if (item == OVERLAY) state.overlayShown = !state.overlayShown;
                if (item == STREAM_MUTE) state.streamAudioMuted = !state.streamAudioMuted;
            }, null, new SavedShortcuts().add("Snip", "WIN+SHIFT+S"));
            menu.show();
            layOut();
        }

        private int ask(int kbps) {
            rates.add(kbps);
            later(() -> state.bitrateKbps = kbps);
            return kbps;
        }

        // In the order it was asked for, as the PC does it.
        private void later(Runnable change) {
            if (!slow) {
                change.run();
                return;
            }
            state.bitrateBusy = true;
            answers.add(change);
        }

        /** The PC's next answer; the menu hears of it once nothing else is on its way, as from the stream. */
        void answer() {
            answers.remove().run();
            state.bitrateBusy = !answers.isEmpty();
            if (answers.isEmpty()) menu.refreshBitrate();
        }

        static StreamMenu.Options full() throws Exception {
            StreamMenu.Options state = everything(NvApp.Role.STREAM);
            state.rateChange = state.rateChangeBitrate = true;
            state.screenshotAvailable = state.streamMuteAvailable = true;
            state.streamVolumePct = 80;
            state.streamVolumeChange = percent -> { };
            state.streamWidth = 2560;
            state.streamHeight = 1440;
            state.streamFps = 144;
            state.videoFormat = 0x0200;
            state.connection = new ConnectionInfo("Gaming PC", 0x0200, 2560, 1440, 144, 20000, null, 8);
            return state;
        }

        ControlCenterDock dock() {
            return menu.sheet();
        }

        ControlCenterLine line() {
            return dock().line();
        }

        void layOut() {
            ControlCenterTest.layOut(activity, menu);
        }

        void click(StreamMenu.Item item) {
            assertNotNull(item + " is there", menu.row(item));
            assertTrue(menu.row(item).performClick());
            layOut();
        }

        float dp(float dp) {
            return dp * activity.getResources().getDisplayMetrics().density;
        }

        /** What the first page is drawn on, in the window's pixels: its surfaces, or the whole panel. */
        List<RectF> surfaces() {
            List<RectF> boxes = new ArrayList<>();
            int[] frame = inWindow(dock().frame()), at = inWindow(line());
            for (ControlCenterLine.Part part : line().parts()) {
                RectF box = new RectF(part.box);
                box.offset(at[0] - frame[0], at[1] - frame[1]);
                boxes.add(box);
            }
            View panel = dock().panel();
            if (boxes.isEmpty()) boxes.add(new RectF(panel.getLeft(), panel.getTop(), panel.getRight(), panel.getBottom()));
            return boxes;
        }

        /** Where a 16:9 game stands in this window. */
        RectF picture() {
            float width = dock().frame().getWidth(), height = dock().frame().getHeight();
            float wide = Math.min(width, height * 16 / 9f), high = Math.min(height, width * 9 / 16f);
            return new RectF((width - wide) / 2f, (height - high) / 2f, (width + wide) / 2f, (height + high) / 2f);
        }

        /** The share of the game under a surface. */
        float covered() {
            RectF picture = picture();
            float over = 0f;
            for (RectF box : surfaces()) {
                RectF both = new RectF();
                if (both.setIntersect(box, picture)) over += both.width() * both.height();
            }
            return over / (picture.width() * picture.height());
        }

        @Override public void close() {
            if (dock().isShowing()) dock().dismiss();
            controller.close();
        }
    }

    @Before
    public void quiet() {
        quietDevice();
    }

    @After
    public void forget() {
        RuntimeEnvironment.setFontScale(1f);
        forgetDevice();
    }

    private static void press(StreamMenu menu, int key) {
        StreamMenuTestSupport.press(menu, key);
        settle();
    }

    private static void pref(String key, Object value) {
        android.content.SharedPreferences.Editor edit =
                PreferenceManager.getDefaultSharedPreferences(RuntimeEnvironment.getApplication()).edit();
        if (value instanceof Boolean) edit.putBoolean(key, (Boolean) value);
        else edit.putString(key, (String) value);
        edit.commit();
    }

    private static List<View> pressable(View root) {
        List<View> found = new ArrayList<>();
        if (!root.isShown()) return found;
        if ((root instanceof MaterialButton || root instanceof StepSlider) && root.isFocusable()) found.add(root);
        if (root instanceof ViewGroup group) {
            for (int i = 0; i < group.getChildCount(); i++) found.addAll(pressable(group.getChildAt(i)));
        }
        return found;
    }

    private static String name(View view) {
        return view instanceof TextView text && text.getText().length() > 0 ? text.getText().toString() : String.valueOf(view.getContentDescription());
    }

    private static void assertWhole(String where, View root) {
        if (!root.isShown()) return;
        if (root instanceof TextView text && text.getText().length() > 0) {
            android.text.Layout layout = text.getLayout();
            assertNotNull(where + text.getText(), layout);
            for (int line = 0; line < layout.getLineCount(); line++) {
                assertEquals(where + "cut: " + text.getText(), 0, layout.getEllipsisCount(line));
            }
            assertEquals(where + "words lost after its last line: " + text.getText(), text.length(), layout.getLineEnd(layout.getLineCount() - 1));
            assertTrue(where + "taller than its view: " + text.getText(),
                    layout.getHeight() <= text.getHeight() - text.getCompoundPaddingTop() - text.getCompoundPaddingBottom() + 1);
        }
        if (root instanceof ViewGroup group) for (int i = 0; i < group.getChildCount(); i++) assertWhole(where, group.getChildAt(i));
    }

    /** Whether a line of it ends inside a word. */
    private static boolean broken(TextView text) {
        android.text.Layout layout = text.getLayout();
        String words = text.getText().toString();
        for (int line = 0; line < layout.getLineCount() - 1; line++) {
            int end = layout.getLineEnd(line);
            if (end > 0 && end < words.length() && !Character.isWhitespace(words.charAt(end - 1)) && !Character.isWhitespace(words.charAt(end))) return true;
        }
        return false;
    }

    private static List<StreamMenu.Item> itemsOf(StreamMenu menu, List<? extends View> tiles) {
        List<StreamMenu.Item> items = new ArrayList<>();
        for (View tile : tiles) {
            for (StreamMenu.Item item : StreamMenu.Item.values()) if (menu.row(item) == tile) items.add(item);
        }
        return items;
    }

    private static List<StreamMenu.Item> itemsOf(Stream stream) {
        List<View> tiles = new ArrayList<>(stream.line().startTiles());
        tiles.add(stream.line().middle());
        tiles.addAll(stream.line().endTiles());
        return itemsOf(stream.menu, tiles);
    }

    // --- The row

    @Test
    public void undoRestoresKeepAfterTurningAutoOnAndBackOffAtTheSameRate() throws Exception {
        StreamMenu.Options state = Stream.full();
        state.keepBitrateOn = true;
        try (Stream stream = new Stream(state)) {
            stream.click(RATE_CHANGE);
            MaterialButton auto = stream.menu.row(AUTOMATIC_BITRATE);
            auto.performClick();
            auto.performClick();
            assertFalse(state.automaticBitrateOn);
            assertFalse(state.keepBitrateOn);
            MaterialButton undo = stream.line().endTiles().get(0);
            assertTrue(undo.isEnabled());
            undo.performClick();
            assertTrue(state.keepBitrateOn);
            assertFalse(undo.isEnabled());
        }
    }

    @Test
    public void theRowHasReturnInItsExactMiddleAndEverythingInTheDesignsOrder() throws Exception {
        // A TV has room for four beside Return, a small handheld for three before it; what is needed least stays behind More.
        List<StreamMenu.Item> tv = new ArrayList<>(ROW), small = new ArrayList<>(ROW);
        tv.removeAll(Arrays.asList(KEYBOARD, CLIPBOARD_SEND));
        small.removeAll(Arrays.asList(KEYBOARD, SCREENSHOT, CLIPBOARD_SEND));
        for (String screen : new String[] {TABLET, TELEVISION, HANDHELD}) {
            RuntimeEnvironment.setQualifiers(screen);
            try (Stream stream = new Stream()) {
                ControlCenterLine line = stream.line();
                assertEquals(ControlCenterLine.Form.ROW, line.form());
                assertEquals(screen, screen.equals(TABLET) ? ROW : screen.equals(TELEVISION) ? tv : small, itemsOf(stream));
                View home = stream.dock().primary();
                assertSame(home, stream.menu.row(CLOSE));
                assertSame(home, line.middle());
                assertEquals("Return to stream", name(home));
                float middle = inWindow(home)[0] + home.getWidth() / 2f;
                assertEquals(screen + ": in the window's middle", stream.dock().frame().getWidth() / 2f, middle, 1.5f);
                int top = inWindow(home)[1], high = home.getHeight(), before = Integer.MIN_VALUE;
                List<View> all = new ArrayList<>(line.startTiles());
                all.add(home);
                all.addAll(line.endTiles());
                for (View tile : all) {
                    assertEquals(name(tile) + " on the row", top, inWindow(tile)[1]);
                    assertEquals(high, tile.getHeight());
                    assertTrue(name(tile) + " beside the one before", inWindow(tile)[0] >= before);
                    before = inWindow(tile)[0] + tile.getWidth();
                }
                // Both sides are as wide, whatever stands there.
                View first = line.startTiles().get(0), last = line.endTiles().get(line.endTiles().size() - 1);
                assertEquals(screen, inWindow(home)[0] - inWindow(first)[0], inWindow(last)[0] + last.getWidth() - inWindow(home)[0] - home.getWidth(), 2);
                if (!screen.equals(HANDHELD)) assertEquals(line.startTiles().size(), line.endTiles().size());
                for (View tile : all) assertFalse(screen + ": no word is broken: " + name(tile), broken((TextView) tile));
                assertTrue("the focus starts on Return", stream.dock().page().firstAction() == home);
                assertEquals(1, stream.dock().frame().getChildCount());
            }
        }
    }

    @Test
    public void onlyWhatThisStreamReallyHasIsOnTheRowAndEachDoesWhatItDid() throws Exception {
        try (Stream stream = new Stream()) {
            for (StreamMenu.Item item : Arrays.asList(OVERLAY, STREAM_MUTE)) {
                stream.click(item);
                assertTrue("a switch leaves the menu open", stream.dock().isShowing());
            }
            assertTrue(stream.menu.row(OVERLAY).isChecked());
            assertEquals("Overlay\nOn", name(stream.menu.row(OVERLAY)));
            assertEquals("Sound\nMuted", name(stream.menu.row(STREAM_MUTE)));
            assertTrue("a screen reader hears what the switch does",
                    stream.menu.row(STREAM_MUTE).getContentDescription().toString().contains(stream.activity.getString(R.string.stream_audio_mute)));
            stream.click(STREAM_MUTE);
            assertEquals("Sound\n80%", name(stream.menu.row(STREAM_MUTE)));
            assertFalse(stream.menu.row(STREAM_MUTE).isChecked());
            for (StreamMenu.Item item : Arrays.asList(MICROPHONE, SCREENSHOT, KEYBOARD, CLIPBOARD_SEND, DISCONNECT, QUIT_GAME)) stream.click(item);
            assertEquals(Arrays.asList(OVERLAY, STREAM_MUTE, STREAM_MUTE, MICROPHONE, SCREENSHOT, KEYBOARD, CLIPBOARD_SEND, DISCONNECT, QUIT_GAME), stream.chosen);
            stream.menu.row(CLOSE).performClick();
            assertFalse("Return is one press", stream.dock().isShowing());
        }
        StreamMenu.Options bare = Stream.full();
        bare.screenshotAvailable = bare.streamMuteAvailable = bare.microphoneOffered = false;
        try (Stream stream = new Stream(bare)) {
            assertEquals(Arrays.asList(KEYBOARD, OVERLAY, CLOSE, RATE_CHANGE, CLIPBOARD_SEND, MORE, DISCONNECT, QUIT_GAME), itemsOf(stream));
            float middle = inWindow(stream.dock().primary())[0] + stream.dock().primary().getWidth() / 2f;
            assertEquals("with fewer at one side it is still the middle", stream.dock().frame().getWidth() / 2f, middle, 1.5f);
        }
    }

    @Test
    public void aPausedGameOffersResumeAndPauseTakesOnlyAFreePlace() throws Exception {
        StreamMenu.Options state = Stream.full();
        state.quickSuspendOffered = true;
        state.gates = java.util.Collections.singleton("quick_suspend");
        try (Stream stream = new Stream(state)) {
            assertEquals("a full row stays as it is", ROW, itemsOf(stream));
            state.quickSuspendPaused = true;
            stream.menu.refresh();
            stream.layOut();
            assertEquals("beside the way back to it, in the last quick control's place", Arrays.asList(SCREENSHOT, OVERLAY, MICROPHONE,
                    STREAM_MUTE, RESUME_GAME, CLOSE, RATE_CHANGE, CLIPBOARD_SEND, MORE, DISCONNECT, QUIT_GAME), itemsOf(stream));
            state.quickSuspendPaused = state.screenshotAvailable = false;
            stream.menu.refresh();
            stream.layOut();
            assertEquals(Arrays.asList(SUSPEND_GAME, KEYBOARD, OVERLAY, MICROPHONE, STREAM_MUTE), itemsOf(stream).subList(0, 5));
        }
    }

    // --- Where it stands

    @Test
    public void everyScreenKeepsItsTargetsAndPaintsNothingBesideItsSurfaces() throws Exception {
        for (String screen : EVERY) {
            RuntimeEnvironment.setQualifiers(screen);
            try (Stream stream = new Stream()) {
                View frame = stream.dock().frame();
                float least = stream.dp(screen.equals(TELEVISION) ? 72 : 48) - 1f;
                List<RectF> surfaces = stream.surfaces();
                for (View button : pressable(stream.line())) {
                    assertTrue(screen + ": " + name(button) + " is " + button.getWidth() + " x " + button.getHeight(),
                            button.getHeight() >= least && button.getWidth() >= (screen.equals(TELEVISION) ? least : stream.dp(48) - 1f));
                    RectF box = new RectF(0, 0, button.getWidth(), button.getHeight());
                    box.offset(inWindow(button)[0] - inWindow(frame)[0], inWindow(button)[1] - inWindow(frame)[1]);
                    boolean on = false;
                    for (RectF surface : surfaces) {
                        RectF grown = new RectF(surface);
                        grown.inset(-1f, -1f);
                        on |= grown.contains(box);
                    }
                    assertTrue(screen + ": " + name(button) + " stands on a surface", on);
                    assertTrue(screen + ": " + name(button) + " is in the window", box.left >= 0 && box.top >= 0
                            && box.right <= frame.getWidth() && box.bottom <= frame.getHeight());
                }
                assertWhole(screen + ": ", stream.dock().panel());
                assertTrue(screen + ": Sound, Picture, More and the ways out always have their place", itemsOf(stream)
                        .containsAll(Arrays.asList(STREAM_MUTE, CLOSE, RATE_CHANGE, MORE, DISCONNECT, QUIT_GAME)));
                Bitmap drawn = Bitmap.createBitmap(frame.getWidth(), frame.getHeight(), Bitmap.Config.ARGB_8888);
                frame.draw(new Canvas(drawn));
                int step = Math.round(stream.dp(4));
                for (int y = 1; y < drawn.getHeight(); y += step) {
                    for (int x = 1; x < drawn.getWidth(); x += step) {
                        boolean near = false;
                        for (RectF surface : surfaces) {
                            near |= x >= surface.left - 2 && x <= surface.right + 2 && y >= surface.top - 2 && y <= surface.bottom + 2;
                        }
                        if (!near) assertEquals(screen + ": the game is untouched at " + x + ", " + y, 0, drawn.getPixel(x, y));
                    }
                }
                for (RectF surface : surfaces) {
                    assertEquals(screen + ": a surface hides the game", 255,
                            Color.alpha(drawn.getPixel(Math.round(surface.left + 3), Math.round(surface.centerY()))));
                }
                drawn.recycle();
            }
        }
    }

    @Test
    public void anUprightPhoneHasItWhollyUnderThePicture() throws Exception {
        for (String screen : new String[] {PHONE, PHONE_UPRIGHT, PHONE_SMALL}) {
            RuntimeEnvironment.setQualifiers(screen);
            try (Stream stream = new Stream()) {
                assertEquals(ControlCenterLine.Form.STACK, stream.line().form());
                assertEquals(screen + ": none of the game", 0f, stream.covered(), 0f);
                assertEquals("nothing to scroll", 0, Math.max(0, stream.dock().page().holder().getHeight() - stream.dock().page().scroll().getHeight()));
                if (screen.equals(PHONE_SMALL)) {
                    assertEquals("one row has room there", Arrays.asList(MICROPHONE, STREAM_MUTE, CLOSE, RATE_CHANGE, MORE, DISCONNECT, QUIT_GAME), itemsOf(stream));
                } else {
                    assertEquals("all eight tiles", 8, stream.line().startTiles().size() + stream.line().endTiles().size() - 2);
                }
                for (View tile : pressable(stream.line())) assertTrue(screen + " " + name(tile), tile.getHeight() >= stream.dp(48) - 1 && tile.getWidth() >= stream.dp(48) - 1);
                View home = stream.dock().primary(), leave = stream.menu.row(DISCONNECT), quit = stream.menu.row(QUIT_GAME);
                assertTrue("Leave, Return, Quit", inWindow(leave)[0] < inWindow(home)[0] && inWindow(home)[0] < inWindow(quit)[0]);
                assertEquals(stream.dock().frame().getWidth() / 2f, inWindow(home)[0] + home.getWidth() / 2f, 1.5f);
                stream.click(RATE_CHANGE);
                assertEquals(screen + ": the slider neither", 0f, stream.covered(), 0f);
                ControlCenterTrack track = stream.menu.track();
                List<MaterialButton> under = new ArrayList<>(stream.line().startTiles());
                under.addAll(stream.line().endTiles());
                assertEquals("Auto, Undo and Done", 3, under.size());
                for (MaterialButton tile : under) {
                    assertEquals("in one row under it", inWindow(under.get(0))[1], inWindow(tile)[1], 0);
                    assertTrue(inWindow(tile)[1] >= inWindow(track)[1] + track.getHeight());
                }
            }
        }
    }

    @Test
    public void aPhoneOnItsSideHasTwoRailsUnderItsThumbs() throws Exception {
        for (String screen : new String[] {PHONE_SIDE, PHONE_SIDE_LOW}) {
            RuntimeEnvironment.setQualifiers(screen);
            try (Stream stream = new Stream()) {
                ControlCenterLine line = stream.line();
                assertEquals(ControlCenterLine.Form.RAILS, line.form());
                int width = stream.dock().frame().getWidth();
                for (View tile : line.startTiles()) assertTrue(name(tile), inWindow(tile)[0] + tile.getWidth() < width / 6);
                for (View tile : line.endTiles()) assertTrue(name(tile), inWindow(tile)[0] > width * 5 / 6);
                assertTrue(screen + " covers " + stream.covered(), stream.covered() < .14f);
                RectF picture = stream.picture();
                RectF middle = new RectF(picture.centerX() - picture.width() / 4, picture.top, picture.centerX() + picture.width() / 4, picture.height() * .75f);
                for (RectF surface : stream.surfaces()) assertFalse("the middle of the game is free", RectF.intersects(surface, middle));
            }
        }
        // As wide a window as a camera's cutout leaves: the tiles stand in the bars beside the game.
        RuntimeEnvironment.setQualifiers(PHONE_SIDE);
        try (Stream stream = new Stream()) {
            float before = stream.covered();
            stream.dock().frame().setInsets(Math.round(stream.dp(40)), 0, 0, 0);
            stream.layOut();
            for (RectF surface : stream.surfaces()) assertTrue("clear of the cutout", surface.left >= stream.dp(40));
            assertTrue("the end rail stays", stream.covered() < before + .06f);
        }
    }

    @Test
    public void widerScreensKeepMostOfTheGame() throws Exception {
        float[] most = {.16f, .32f, .25f};
        String[] screens = {TABLET, HANDHELD, TELEVISION};
        for (int i = 0; i < screens.length; i++) {
            RuntimeEnvironment.setQualifiers(screens[i]);
            try (Stream stream = new Stream()) {
                assertTrue(screens[i] + " covers " + stream.covered(), stream.covered() <= most[i]);
            }
        }
    }

    @Test
    public void whatANarrowWindowLeavesOutIsStillReachedBehindMore() throws Exception {
        RuntimeEnvironment.setQualifiers(HANDHELD);
        StreamMenu.gamepadForTest = true;
        try (Stream stream = new Stream()) {
            List<StreamMenu.Item> shown = itemsOf(stream);
            for (StreamMenu.Item item : ROW) {
                if (shown.contains(item) || item == SCREENSHOT || item == STREAM_MUTE) continue;
                assertEquals(item + " has no place", View.GONE, stream.menu.row(item).getVisibility());
                MaterialButton row = stream.menu.reveal(item);
                assertEquals(item + " is on its module", View.VISIBLE, row.getVisibility());
                assertNull(stream.dock().line());
                stream.menu.back();
                stream.layOut();
            }
            // A button's tile comes into sight before it runs.
            stream.chosen.clear();
            assertTrue(stream.menu.hotkey(KeyEvent.KEYCODE_BUTTON_Y));
            assertEquals(Arrays.asList(KEYBOARD), stream.chosen);
        }
    }

    @Test
    public void aTapBesideTheSurfacesClosesAndOneOnThemDoesNot() throws Exception {
        for (String screen : new String[] {TABLET, PHONE_SIDE, PHONE}) {
            RuntimeEnvironment.setQualifiers(screen);
            try (Stream stream = new Stream()) {
                RectF surface = stream.surfaces().get(0);
                tap(stream.dock().frame(), surface.left + 3, surface.centerY());
                assertTrue(screen, stream.dock().isShowing());
                tap(stream.dock().frame(), stream.picture().centerX(), stream.picture().centerY());
                settle();
                assertFalse(screen + ": the game was tapped", stream.dock().isShowing());
            }
        }
    }

    private static void tap(View frame, float x, float y) {
        long now = android.os.SystemClock.uptimeMillis();
        for (int action : new int[] {android.view.MotionEvent.ACTION_DOWN, android.view.MotionEvent.ACTION_UP}) {
            android.view.MotionEvent event = android.view.MotionEvent.obtain(now, now + action * 20, action, x, y, 0);
            frame.dispatchTouchEvent(event);
            event.recycle();
        }
    }

    // --- What the stream says

    // Asking the battery driver itself can hold up the UI thread for seconds, so its answer must not show.
    private static void batteryAt76() {
        Context app = RuntimeEnvironment.getApplication();
        Shadows.shadowOf((android.os.BatteryManager) app.getSystemService(Context.BATTERY_SERVICE))
                .setIntProperty(android.os.BatteryManager.BATTERY_PROPERTY_CAPACITY, 11);
        app.sendStickyBroadcast(new android.content.Intent(android.content.Intent.ACTION_BATTERY_CHANGED)
                .putExtra(android.os.BatteryManager.EXTRA_PRESENT, true)
                .putExtra(android.os.BatteryManager.EXTRA_LEVEL, 76)
                .putExtra(android.os.BatteryManager.EXTRA_SCALE, 100));
    }

    @Test
    public void theLineSaysHowTheStreamIsDoingAndOpensItsDiagnostics() throws Exception {
        try (Stream stream = new Stream()) {
            batteryAt76();
            byKeys(stream.dock().panel());
            stream.menu.refresh();
            stream.layOut();
            MaterialButton facts = stream.line().pill.facts;
            assertEquals("the battery was read as it opened and not again yet", "Stream good  144 fps · 8 ms · HEVC", name(facts));
            org.robolectric.shadows.ShadowLooper.idleMainLooper(StreamMenuLinePage.BATTERY_MS, java.util.concurrent.TimeUnit.MILLISECONDS);
            stream.menu.refresh();
            stream.layOut();
            assertEquals("Stream good  144 fps · 8 ms · HEVC · Battery 76%", name(facts));
            String said = facts.getContentDescription().toString();
            for (String part : Arrays.asList("Skybound", "Stream good", "2560 × 1440", "Battery 76%")) assertTrue(said, said.contains(part));
            assertNull("nothing to help", stream.line().pill.fix());
            stream.state.streamFps = 120;
            stream.menu.refresh();
            assertSame("in place", facts, stream.line().pill.facts);
            stream.layOut();
            assertTrue(name(facts), name(facts).contains("120 fps"));
            facts.performClick();
            assertEquals(StreamMenu.Page.OVERLAY, stream.menu.page());
            stream.menu.back();
            stream.layOut();
            assertTrue("back on the line it was opened from", stream.line().pill.facts.hasFocus());
        }
        StreamMenu.Options unknown = Stream.full();
        unknown.streamWidth = unknown.videoFormat = 0;
        unknown.connection = null;
        try (Stream stream = new Stream(unknown)) {
            assertEquals("no figure of the stream before it has one", "Stream starting  Battery 76%", name(stream.line().pill.facts));
        }
    }

    @Test
    public void theLineFindsWhatFitsWithoutAskingTheWindowForAnotherPass() throws Exception {
        for (String screen : new String[] {TABLET, TELEVISION, PHONE_SIDE}) {
            RuntimeEnvironment.setQualifiers(screen);
            try (Stream stream = new Stream()) {
                ControlCenterPill pill = stream.line().pill;
                MaterialButton facts = pill.facts;
                boolean television = screen.equals(TELEVISION), rails = screen.equals(PHONE_SIDE);
                Set<String> seen = new LinkedHashSet<>();
                String whole = name(facts);
                int most = pill.getMeasuredWidth();
                for (int width = most; width > 0; width -= 7) {
                    pill.measure(View.MeasureSpec.makeMeasureSpec(width, View.MeasureSpec.AT_MOST), View.MeasureSpec.makeMeasureSpec(0, View.MeasureSpec.UNSPECIFIED));
                    pill.layout(0, 0, pill.getMeasuredWidth(), pill.getMeasuredHeight());
                    String shown = name(facts);
                    seen.add(shown);
                    assertTrue(screen + " " + shown, pill.getMeasuredWidth() <= width);
                    assertFalse(screen + ": a pass over the whole window for " + shown, stream.dock().frame().isLayoutRequested());
                    // All of it stands there but for the very last word, which is cut rather than gone.
                    if (facts.getLayout().getEllipsisCount(facts.getLayout().getLineCount() - 1) == 0) assertWhole(screen + ": ", facts);
                    else assertEquals(screen, rails ? "144 fps" : "Stream good", shown);
                }
                List<String> steps = new ArrayList<>(seen);
                assertEquals(whole, steps.get(0));
                assertEquals(screen + steps, rails ? Arrays.asList("144 fps · 8 ms · HEVC", "144 fps · 8 ms", "144 fps")
                        : television ? Arrays.asList("Stream good\n144 fps · 8 ms · HEVC", "Stream good\n144 fps · 8 ms", "144 fps · 8 ms", "144 fps", "Stream good")
                        : Arrays.asList("Stream good  144 fps · 8 ms · HEVC", "144 fps · 8 ms · HEVC", "144 fps · 8 ms", "144 fps", "Stream good"), steps);
            }
        }
    }

    @Test
    public void aStrugglingStreamOffersOnlyTheHelpThatReallyExists() throws Exception {
        StreamMenu.Options state = Stream.full();
        try (Stream stream = new Stream(state)) {
            byKeys(stream.dock().panel());
            state.health = PerformanceOverlay.Health.POOR;
            stream.menu.refresh();
            stream.layOut();
            ControlCenterPill pill = stream.line().pill;
            assertNull("measured, with no note", stream.menu.problems());
            assertTrue(name(pill.facts), name(pill.facts).startsWith("Stream struggling"));
            assertEquals("Use Auto bitrate", name(pill.fix()));
            assertTrue(pill.fix().requestFocus());
            pill.fix().performClick();
            stream.layOut();
            assertTrue("the real Auto", state.automaticBitrateOn);
            assertNull("done, it is gone", stream.line().pill.fix());
            assertTrue("and the focus is not lost", stream.dock().panel().findFocus() == stream.line().pill.facts);
            assertEquals("Picture\nAuto", name(stream.menu.row(RATE_CHANGE)));
            // The PC knows that connecting again helps.
            state.problems = "No sound";
            state.problemsReconnect = true;
            stream.menu.refresh();
            assertEquals("Reconnect stream", name(stream.line().pill.fix()));
            stream.line().pill.fix().performClick();
            assertEquals(Arrays.asList(RECONNECT), stream.chosen);
        }
        StreamMenu.Options none = Stream.full();
        none.rateChangeBitrate = false;
        none.host.encoderBitrateSupported = false;
        none.health = PerformanceOverlay.Health.POOR;
        try (Stream stream = new Stream(none)) {
            assertNull("no Auto on this PC, so no button for it", stream.line().pill.fix());
        }
    }

    // Regression: muting the stream made it "Stream struggling" with "Use Auto bitrate" beside it.
    @Test
    public void aNoteAloneIsNoStrugglingStream() throws Exception {
        StreamMenu.Options state = Stream.full();
        try (Stream stream = new Stream(state)) {
            state.streamAudioMuted = true;
            state.problems = stream.activity.getString(R.string.stream_problem_sound_off);
            stream.menu.refresh();
            stream.layOut();
            assertTrue(name(stream.line().pill.facts), name(stream.line().pill.facts).startsWith("Stream good"));
            assertNull("Auto bitrate brings no sound back", stream.line().pill.fix());
            assertEquals(state.problems, stream.menu.problems().getText().toString());
            assertTrue(stream.menu.problems().isShown());
            // The PC's sound stopped: connecting again helps, and the picture is as good as before.
            state.problemsReconnect = true;
            stream.menu.refresh();
            assertTrue(name(stream.line().pill.facts).startsWith("Stream good"));
            assertEquals("Reconnect stream", name(stream.line().pill.fix()));
        }
    }

    @Test
    public void theLightFollowsWhatWasMeasuredAndAPictureThatIsGone() throws Exception {
        StreamMenu.Options state = Stream.full();
        try (Stream stream = new Stream(state)) {
            Object[][] lights = {{PerformanceOverlay.Health.UNKNOWN, "Stream starting"}, {PerformanceOverlay.Health.GOOD, "Stream good"},
                    {PerformanceOverlay.Health.FAIR, "Stream fair"}, {PerformanceOverlay.Health.POOR, "Stream struggling"}};
            for (Object[] light : lights) {
                state.health = (PerformanceOverlay.Health) light[0];
                stream.menu.refresh();
                stream.layOut();
                assertTrue(name(stream.line().pill.facts), name(stream.line().pill.facts).startsWith((String) light[1]));
                assertEquals(light[1] + "", light[0] == PerformanceOverlay.Health.POOR, stream.line().pill.fix() != null);
            }
            state.health = PerformanceOverlay.Health.GOOD;
            state.pictureGone = true;
            stream.menu.refresh();
            stream.layOut();
            assertTrue(name(stream.line().pill.facts), name(stream.line().pill.facts).startsWith("Stream struggling"));
            assertNull("no bitrate brings the picture back", stream.line().pill.fix());
        }
    }

    // --- Picture

    @Test
    public void pictureIsOneSliderOverTheRunningGameAndUndoBringsBackWhatWasSet() throws Exception {
        for (String screen : EVERY) {
            RuntimeEnvironment.setQualifiers(screen);
            try (Stream stream = new Stream()) {
                byKeys(stream.dock().panel());
                float before = stream.covered();
                // In sight wherever it has a line for it; a screen reader hears it everywhere.
                assertEquals("Picture, 20 Mbps", stream.menu.row(RATE_CHANGE).getContentDescription().toString());
                if (!screen.equals(PHONE_SMALL)) assertEquals(screen, "Picture\n20 Mbps", name(stream.menu.row(RATE_CHANGE)));
                stream.click(RATE_CHANGE);
                ControlCenterTrack track = stream.menu.track();
                assertNotNull(screen, track);
                assertSame(track, stream.line().middle());
                assertEquals(ControlCenterModel.PICTURE, stream.menu.module());
                assertSame(track.slider, stream.menu.bitrateSlider());
                assertTrue(screen + ": the slider has the focus", track.slider.hasFocus());
                assertTrue(screen + " covers " + stream.covered() + " after " + before, stream.covered() <= before + .02f);
                boolean between = stream.line().form() == ControlCenterLine.Form.RAILS;
                assertEquals(screen + ": between the rails the slider is the one line over the game", !between, stream.line().pill.isShown());
                assertWhole(screen + ": ", stream.dock().panel());
                MaterialButton undo = stream.line().endTiles().get(0), done = stream.line().endTiles().get(1);
                assertEquals("Undo", name(undo));
                assertEquals("Done", name(done));
                assertFalse("nothing to bring back yet", undo.isEnabled());
                track.more.performClick();
                track.more.performClick();
                settle();
                assertEquals("20 to 24 in the slider's own steps", "24 Mbps", track.value.getText().toString());
                assertEquals("sent once it settled", Arrays.asList(24000), stream.rates);
                assertTrue(undo.isEnabled());
                undo.performClick();
                assertEquals(Arrays.asList(24000, 20000), stream.rates);
                assertEquals("20 Mbps", track.value.getText().toString());
                assertFalse(undo.isEnabled());
                assertTrue(stream.chosen.isEmpty());
                track.less.performClick();
                settle();
                assertEquals("19 Mbps", track.value.getText().toString());
                assertTrue("X is Undo", stream.menu.hotkey(KeyEvent.KEYCODE_BUTTON_X));
                assertEquals(20000, stream.state.bitrateKbps);
                assertFalse("and nothing else", stream.menu.hotkey(KeyEvent.KEYCODE_BUTTON_X));
                assertFalse(stream.menu.hotkey(KeyEvent.KEYCODE_BUTTON_Y));
                done.performClick();
                stream.layOut();
                assertNull(stream.menu.track());
                assertTrue("back on its tile", stream.menu.row(RATE_CHANGE).hasFocus());
                assertTrue(stream.dock().isShowing());
            }
        }
    }

    @Test
    public void autoTakesTheSliderOverAndUndoGivesItBack() throws Exception {
        try (Stream stream = new Stream()) {
            byKeys(stream.dock().panel());
            stream.click(RATE_CHANGE);
            ControlCenterTrack track = stream.menu.track();
            MaterialButton auto = stream.menu.row(AUTOMATIC_BITRATE);
            assertFalse(auto.isChecked());
            track.more.performClick();
            settle();
            auto.performClick();
            assertTrue(stream.state.automaticBitrateOn);
            assertTrue(auto.isChecked());
            assertFalse("Auto sets it now", track.slider.isEnabled() || track.less.isEnabled() || track.more.isEnabled());
            assertTrue("the focus is on what does", auto.hasFocus());
            stream.state.bitrateKbps = 60000;
            stream.menu.refreshBitrate();
            assertEquals("60 Mbps", track.value.getText().toString());
            stream.line().endTiles().get(0).performClick();
            assertFalse(stream.state.automaticBitrateOn);
            assertEquals("as it was when it opened", 20000, stream.state.bitrateKbps);
            assertTrue(track.slider.isEnabled());
            assertEquals("20 Mbps", track.value.getText().toString());
            // A PC that refuses leaves the switch as the stream says it is.
            stream.state.bitrateModeChange = mode -> { };
            auto.performClick();
            assertFalse(auto.isChecked());
            assertTrue(track.slider.isEnabled());
        }
        // Without Auto on this PC there is no switch for it, and without a way to set the rate the tile opens the module.
        StreamMenu.Options none = Stream.full();
        none.rateChangeBitrate = false;
        none.host.encoderBitrateSupported = false;
        try (Stream stream = new Stream(none)) {
            stream.click(RATE_CHANGE);
            assertNotNull(stream.menu.track());
            assertNull(stream.menu.row(AUTOMATIC_BITRATE));
        }
        StreamMenu.Options fixed = Stream.full();
        fixed.bitrateChange = null;
        try (Stream stream = new Stream(fixed)) {
            stream.click(RATE_CHANGE);
            assertNull(stream.menu.track());
            assertEquals(ControlCenterModel.PICTURE, stream.menu.module());
            assertNull(stream.dock().line());
            stream.menu.back();
            assertNotNull("one step back", stream.dock().line());
        }
    }

    @Test
    public void theSliderFollowsThePcAndIsNeverBuiltAgainByARefresh() throws Exception {
        try (Stream stream = new Stream()) {
            stream.click(RATE_CHANGE);
            StepSlider slider = stream.menu.bitrateSlider();
            stream.state.bitrateKbps = 30000;
            stream.menu.refresh();
            stream.menu.refreshBitrate();
            assertSame(slider, stream.menu.bitrateSlider());
            assertEquals(BitrateSlider.progress(30000), slider.getPosition());
            stream.menu.showBitrate(40000, false);
            assertFalse("the PC has not said yet", slider.isEnabled());
            assertEquals("40 Mbps", stream.menu.track().value.getText().toString());
            for (Runnable back : Arrays.<Runnable>asList(() -> stream.dock().onBackPressed(), () -> press(stream.menu, KeyEvent.KEYCODE_BUTTON_B),
                    () -> press(stream.menu, KeyEvent.KEYCODE_ESCAPE))) {
                if (stream.menu.track() == null) stream.click(RATE_CHANGE);
                back.run();
                assertNull(stream.menu.track());
                assertTrue(stream.dock().isShowing());
            }
            stream.dock().onBackPressed();
            assertFalse(stream.dock().isShowing());
        }
    }

    /** The ways off the slider that the player takes, the last three out of the menu. */
    private static List<java.util.function.Consumer<Stream>> waysOff() {
        return Arrays.asList(stream -> stream.dock().onBackPressed(), stream -> press(stream.menu, KeyEvent.KEYCODE_BUTTON_B),
                stream -> stream.line().endTiles().get(1).performClick(),
                stream -> tap(stream.dock().frame(), stream.picture().centerX(), stream.picture().centerY()),
                stream -> press(stream.menu, KeyEvent.KEYCODE_BUTTON_MODE), stream -> stream.dock().onDraggedAway());
    }

    @Test
    public void aStepThatHasNotSettledIsSentOnceAsThePlayerLeavesTheSlider() throws Exception {
        for (var way : waysOff()) {
            try (Stream stream = new Stream()) {
                stream.click(RATE_CHANGE);
                StepSlider slider = stream.menu.bitrateSlider();
                stream.menu.track().more.performClick();
                stream.menu.track().more.performClick();
                assertTrue("not settled yet", stream.rates.isEmpty());
                way.accept(stream);
                assertEquals("at once, and once", Arrays.asList(24000), stream.rates);
                settle();
                settle();
                assertEquals(Arrays.asList(24000), stream.rates);
                if (!stream.dock().isShowing()) continue;
                stream.layOut();
                assertNull(stream.menu.track());
                assertEquals("Picture\n24 Mbps", name(stream.menu.row(RATE_CHANGE)));
                // What is left of the old slider reaches nothing any more.
                assertTrue(slider.positionChangeListener() instanceof BitrateSlider.Settle);
                slider.positionChangeListener().onPositionChanged(slider, 3);
                settle();
                assertEquals(Arrays.asList(24000), stream.rates);
            }
        }
    }

    @Test
    public void whatClosesTheMenuByItselfDropsAStepThatHasNotSettled() throws Exception {
        try (Stream stream = new Stream()) {
            stream.click(RATE_CHANGE);
            stream.menu.track().more.performClick();
            stream.dock().dismiss();
            settle();
            settle();
            assertTrue("the stream ended or its screen went: nothing more goes out", stream.rates.isEmpty());
        }
    }

    @Test
    public void aRefusedOrLoweredStepOfASliderThatIsGoneNeverMovesTheNextOne() throws Exception {
        for (int answered : new int[] {20000, 15000}) {
            for (boolean done : new boolean[] {false, true}) {
                try (Stream stream = new Stream()) {
                    // It answers later, and with less than was asked for or with nothing changed at all.
                    stream.state.bitrateChange = kbps -> {
                        stream.rates.add(kbps);
                        stream.state.bitrateBusy = true;
                        stream.answers.add(() -> stream.state.bitrateKbps = answered);
                        return answered == 20000 ? 20000 : kbps;
                    };
                    stream.click(RATE_CHANGE);
                    ControlCenterTrack first = stream.menu.track();
                    first.more.performClick();
                    if (done) stream.line().endTiles().get(1).performClick();
                    else stream.dock().onBackPressed();
                    stream.layOut();
                    stream.click(RATE_CHANGE);
                    ControlCenterTrack second = stream.menu.track();
                    assertNotSame(first, second);
                    String shown = answered == 20000 ? "20 Mbps" : "22 Mbps";
                    assertEquals("what was asked for, until the PC answers", shown, second.value.getText().toString());
                    settle();
                    stream.answer();
                    settle();
                    assertEquals(Arrays.asList(22000), stream.rates);
                    assertEquals(answered / 1000 + " Mbps", second.value.getText().toString());
                    assertEquals(BitrateSlider.progress(answered), second.slider.getPosition());
                    // The new one works on, on its own.
                    second.less.performClick();
                    settle();
                    assertEquals(2, stream.rates.size());
                }
            }
        }
    }

    @Test
    public void undoCountsOverAStepThePcHasNotAnsweredYet() throws Exception {
        try (Stream stream = new Stream()) {
            stream.click(RATE_CHANGE);
            ControlCenterTrack track = stream.menu.track();
            MaterialButton undo = stream.line().endTiles().get(0);
            stream.slow = true;
            track.more.performClick();
            settle();
            assertEquals(Arrays.asList(22000), stream.rates);
            assertEquals("the stream still says the old one", 20000, stream.state.bitrateKbps);
            stream.menu.refresh();
            assertEquals("22 Mbps", track.value.getText().toString());
            assertTrue(undo.isEnabled());
            undo.performClick();
            assertEquals("the old one goes out again", Arrays.asList(22000, 20000), stream.rates);
            assertEquals("20 Mbps", track.value.getText().toString());
            assertFalse(undo.isEnabled());
            stream.answer();
            assertEquals("the step lands after Undo", 22000, stream.state.bitrateKbps);
            stream.menu.refresh();
            assertEquals("and is not shown: Undo's is on its way", "20 Mbps", track.value.getText().toString());
            assertFalse(undo.isEnabled());
            stream.answer();
            assertEquals(20000, stream.state.bitrateKbps);
            assertEquals("20 Mbps", track.value.getText().toString());
            assertFalse(undo.isEnabled());

            // Undone before it settled, a step was never sent and nothing is brought back.
            track.more.performClick();
            assertTrue(undo.isEnabled());
            undo.performClick();
            settle();
            assertEquals(Arrays.asList(22000, 20000), stream.rates);
            assertEquals("20 Mbps", track.value.getText().toString());

            // A step after Undo is the newer choice.
            track.more.performClick();
            settle();
            undo.performClick();
            track.less.performClick();
            settle();
            assertEquals(Arrays.asList(22000, 20000, 22000, 20000, 19000), stream.rates);
            while (!stream.answers.isEmpty()) stream.answer();
            assertEquals(19000, stream.state.bitrateKbps);
            assertEquals("19 Mbps", track.value.getText().toString());
            assertTrue(undo.isEnabled());
        }
    }

    @Test
    public void undoBringsAutoBackOverAStepThePcHasNotAnsweredYet() throws Exception {
        StreamMenu.Options state = Stream.full();
        state.automaticBitrateOn = true;
        try (Stream stream = new Stream(state)) {
            stream.click(RATE_CHANGE);
            ControlCenterTrack track = stream.menu.track();
            MaterialButton undo = stream.line().endTiles().get(0), auto = stream.menu.row(AUTOMATIC_BITRATE);
            assertTrue(auto.isChecked());
            auto.performClick();
            stream.slow = true;
            track.more.performClick();
            settle();
            assertFalse(auto.isChecked());
            undo.performClick();
            assertTrue("shown at once", auto.isChecked());
            assertFalse(track.slider.isEnabled());
            assertFalse(undo.isEnabled());
            stream.answer();
            stream.menu.refresh();
            assertFalse("not yet", state.automaticBitrateOn);
            assertTrue(auto.isChecked());
            stream.answer();
            stream.answer();
            assertTrue(state.automaticBitrateOn);
            assertEquals("from the rate it had", 20000, state.bitrateKbps);
            assertTrue(auto.isChecked());
            assertFalse(undo.isEnabled());
        }
    }

    /** Who only sends a rate, or that and who sets it, has Undo all the same. */
    @Test
    public void undoAlsoWorksWhereNobodyTakesItAsAWhole() throws Exception {
        try (Stream stream = new Stream()) {
            stream.state.bitrateRestore = null;
            stream.state.bitrateModeChange = null;
            stream.click(RATE_CHANGE);
            ControlCenterTrack track = stream.menu.track();
            assertNull(stream.menu.row(AUTOMATIC_BITRATE));
            MaterialButton undo = stream.line().endTiles().get(0);
            track.more.performClick();
            settle();
            undo.performClick();
            assertEquals(Arrays.asList(22000, 20000), stream.rates);
            assertEquals(20000, stream.state.bitrateKbps);
            assertEquals("20 Mbps", track.value.getText().toString());
            assertFalse(undo.isEnabled());
            track.more.performClick();
            undo.performClick();
            settle();
            assertEquals("a step that was never sent is only dropped", 2, stream.rates.size());
            stream.slow = true;
            track.more.performClick();
            settle();
            undo.performClick();
            assertEquals("shown at once", "20 Mbps", track.value.getText().toString());
            while (!stream.answers.isEmpty()) stream.answer();
            assertEquals(20000, stream.state.bitrateKbps);
            assertEquals("20 Mbps", track.value.getText().toString());
            assertFalse(undo.isEnabled());
        }
        for (boolean automatic : new boolean[] {false, true}) {
            StreamMenu.Options state = Stream.full();
            state.automaticBitrateOn = automatic;
            try (Stream stream = new Stream(state)) {
                state.bitrateRestore = null;
                // As a PC does it: while Auto is on it takes no rate.
                state.bitrateChange = kbps -> state.automaticBitrateOn ? state.bitrateKbps : stream.ask(kbps);
                stream.click(RATE_CHANGE);
                ControlCenterTrack track = stream.menu.track();
                MaterialButton undo = stream.line().endTiles().get(0), auto = stream.menu.row(AUTOMATIC_BITRATE);
                auto.performClick();
                assertEquals(!automatic, state.automaticBitrateOn);
                if (automatic) {
                    undo.performClick();
                    assertTrue(state.automaticBitrateOn);
                    assertTrue("only Auto was off", stream.rates.isEmpty());
                    auto.performClick();
                    track.more.performClick();
                    settle();
                } else {
                    state.bitrateKbps = 60000;
                    stream.menu.refreshBitrate();
                }
                undo.performClick();
                assertEquals(automatic, state.automaticBitrateOn);
                assertEquals(automatic, auto.isChecked());
                assertEquals("from the rate it had", 20000, state.bitrateKbps);
                assertEquals("20 Mbps", track.value.getText().toString());
                assertEquals(!automatic, track.slider.isEnabled());
                assertFalse(undo.isEnabled());
            }
        }
    }

    @Test
    public void theSliderIsDrawnAgainForWhatTheStreamCanDoNow() throws Exception {
        StreamMenu.Options state = Stream.full();
        state.host.encoderBitrateSupported = false;
        state.rateChangeBitrate = false;
        try (Stream stream = new Stream(state)) {
            byKeys(stream.dock().panel());
            stream.click(RATE_CHANGE);
            assertNull("no Auto on this PC", stream.menu.row(AUTOMATIC_BITRATE));
            StepSlider slider = stream.menu.bitrateSlider();
            int most = slider.getMax();
            assertTrue(slider.hasFocus());

            state.rateChangeBitrate = true;
            stream.menu.refresh();
            stream.layOut();
            assertNotNull("Auto came", stream.menu.row(AUTOMATIC_BITRATE));
            assertTrue("where the focus was", stream.menu.bitrateSlider().hasFocus());
            state.rateChangeBitrate = false;
            stream.menu.refresh();
            assertNull("and went", stream.menu.row(AUTOMATIC_BITRATE));

            state.bitrateLimitKbps = 30000;
            stream.menu.refresh();
            assertEquals(BitrateSlider.progress(30000), stream.menu.bitrateSlider().getMax());
            state.bitrateLimitKbps = 0;
            stream.menu.refresh();
            assertEquals(most, stream.menu.bitrateSlider().getMax());

            state.bitratePyroWave = true;
            stream.menu.refresh();
            assertTrue("PyroWave takes more", stream.menu.bitrateSlider().getMax() > most);
            assertEquals("20 Mbps", stream.menu.track().value.getText().toString());
            state.bitratePyroWave = false;
            stream.menu.refreshBitrate();
            assertEquals("also with the PC's answer", most, stream.menu.bitrateSlider().getMax());

            StepSlider same = stream.menu.bitrateSlider();
            stream.menu.refresh();
            assertSame("nothing changed", same, stream.menu.bitrateSlider());

            // Undo is still for what was set as the slider opened, and a step under way goes out first.
            stream.menu.track().more.performClick();
            state.bitrateLimitKbps = 100000;
            stream.menu.refresh();
            assertEquals(Arrays.asList(22000), stream.rates);
            assertTrue(stream.line().endTiles().get(0).isEnabled());
            stream.line().endTiles().get(0).performClick();
            assertEquals(20000, state.bitrateKbps);
        }
    }

    @Test
    public void aStepIsDrawnWithoutReadingTheStreamAgainOrLayingAnythingOut() throws Exception {
        for (String screen : new String[] {TABLET, PHONE_SIDE, PHONE}) {
            RuntimeEnvironment.setQualifiers(screen);
            try (Stream stream = new Stream()) {
                stream.click(RATE_CHANGE);
                ControlCenterTrack track = stream.menu.track();
                track.more.performClick();
                settle();
                stream.layOut();
                int read = stream.read;
                BitrateSlider.Settle listener = (BitrateSlider.Settle) track.slider.positionChangeListener();
                listener.onStartTrackingTouch(track.slider);
                // Up to three figures and back, as a finger sweeps it.
                for (int position = 0; position <= track.slider.getMax(); position += 5) {
                    track.slider.setPosition(position);
                    listener.onPositionChanged(track.slider, position);
                    assertEquals(BitrateSlider.text(stream.activity, BitrateSlider.kbps(position)), track.value.getText().toString());
                    assertFalse(screen + ": a layout for " + track.value.getText(), stream.dock().frame().isLayoutRequested() || track.isLayoutRequested());
                }
                assertEquals(screen + ": the stream was read again", read, stream.read);
                listener.onStopTrackingTouch(track.slider);
                assertEquals(BitrateSlider.kbps(track.slider.getPosition()), (int) stream.rates.get(stream.rates.size() - 1));
            }
        }
    }

    @Test
    public void aDraggedPanelIsMovedAndNeverPutTogetherAgain() {
        Context context = new android.view.ContextThemeWrapper(RuntimeEnvironment.getApplication(), R.style.ControlCenterWindow);
        int[] calls = new int[2];
        View panel = new View(context);
        ControlCenterFrame frame = new ControlCenterFrame(context, panel, new ControlCenterFrame.Listener() {
            @Override public void onOutsideTap() { }
            @Override public void onDraggedAway() { }
            @Override public void onSwipe(boolean forward) { }
            @Override public void onPanelLaidOut() { calls[0]++; }
            @Override public void onPanelMoved() { calls[1]++; }
            @Override public boolean onSurface(float x, float y) { return true; }
            @Override public void onInsets() { }
            @Override public void onResized(int width, int height) { }
        });
        frame.place(ControlCenterFrame.Place.STACK, true, false, null);
        frame.measure(View.MeasureSpec.makeMeasureSpec(400, View.MeasureSpec.EXACTLY), View.MeasureSpec.makeMeasureSpec(800, View.MeasureSpec.EXACTLY));
        frame.layout(0, 0, 400, 800);
        assertArrayEquals(new int[] {1, 0}, calls);
        for (int i = 0; i < 20; i++) frame.dragBy(1f);
        assertEquals("its surfaces are found once for where it rests", 1, calls[0]);
        assertEquals("what lies under it follows each move", 20, calls[1]);
        frame.release(0f);
        settle();
        assertEquals(0f, panel.getTranslationY(), 0f);
        assertEquals(1, calls[0]);
    }

    // --- More

    @Test
    public void howeverLowTheWindowMoreAndTheWaysOutAreThere() throws Exception {
        for (int wide : new int[] {480, 560, 640, 740, 915}) {
            for (int high : new int[] {140, 160, 176, 184, 200, 220, 260, 300}) {
                for (boolean pad : new boolean[] {false, true}) {
                    RuntimeEnvironment.setQualifiers("w" + wide + "dp-h" + high + "dp-land-xhdpi");
                    StreamMenu.gamepadForTest = pad;
                    try (Stream stream = new Stream()) {
                        String where = wide + "x" + high + (pad ? " with a controller" : "");
                        List<StreamMenu.Item> shown = itemsOf(stream);
                        assertTrue(where + shown, shown.containsAll(Arrays.asList(CLOSE, MORE, DISCONNECT, QUIT_GAME)));
                        // Each stands whole in the page, which scrolls where the window is lower than it.
                        View page = stream.dock().page().content();
                        for (StreamMenu.Item item : new StreamMenu.Item[] {CLOSE, MORE, DISCONNECT, QUIT_GAME}) {
                            View tile = stream.menu.row(item);
                            int[] at = inWindow(tile), content = inWindow(page);
                            assertTrue(where + " " + item + " is as high as a finger", tile.getHeight() >= stream.dp(48) - 1);
                            assertTrue(where + " " + item, at[1] >= content[1] && at[1] + tile.getHeight() <= content[1] + page.getHeight());
                        }
                        if (stream.line().form() == ControlCenterLine.Form.RAILS) {
                            for (View tile : stream.line().endTiles()) {
                                int[] at = inWindow(tile);
                                assertTrue(where + " in the window", at[1] >= 0 && at[1] + tile.getHeight() <= stream.dock().frame().getHeight());
                            }
                        }
                        byKeys(stream.dock().panel());
                        assertTrue(where, reached(stream, stream.menu.row(CLOSE)).contains(stream.menu.row(MORE)));
                        stream.click(MORE);
                        assertTrue(where, stream.dock().railEntry(ControlCenterModel.AUDIO).isShown());
                    }
                }
            }
        }
    }

    @Test
    public void theModulesFollowASecondMonitorAndThePrivacyCurtain() throws Exception {
        var two = com.limelight.nativeapi.NativeDisplays.Response.parse(com.limelight.nvstream.jni.Json.parseObject(
                "{\"eligible\":true,\"current_display\":\"One\",\"displays\":[{\"index\":1,\"name\":\"One\",\"width\":3840,\"height\":2160},"
                        + "{\"index\":2,\"name\":\"Two\",\"width\":2560,\"height\":1440}]}"));
        assertTrue(two.canSwitch());
        // A role with no Picture module of its own, on the row, over the modules and on another one's page.
        for (int level = 0; level < 3; level++) {
            StreamMenu.Options state = options("sunshine-serverinfo.xml", NvApp.Role.INPUT_ONLY);
            try (Stream stream = new Stream(state)) {
                byKeys(stream.dock().panel());
                assertFalse(stream.menu.modules().toString(), stream.menu.modules().contains(ControlCenterModel.PICTURE));
                if (level > 0) stream.click(MORE);
                if (level > 1) {
                    stream.dock().railEntry(ControlCenterModel.CONTROLLER).performClick();
                    stream.layOut();
                }
                String where = "level " + level, module = stream.menu.module();
                ControlCenterLine line = stream.line();
                state.monitorDisplays = two;
                stream.menu.refresh();
                stream.layOut();
                assertTrue(where, stream.menu.modules().contains(ControlCenterModel.PICTURE));
                assertEquals(where + " stays on what it was on", module, stream.menu.module());
                assertSame(where + ": the row stays as it is", line, stream.line());
                if (level == 0) stream.click(MORE);
                if (level == 2) {
                    stream.menu.back();
                    stream.layOut();
                }
                assertTrue(where, stream.dock().railEntry(ControlCenterModel.PICTURE).isShown());
                stream.dock().railEntry(ControlCenterModel.PICTURE).performClick();
                stream.layOut();
                assertTrue(where, stream.menu.row(SWITCH_DISPLAY).isShown());

                // It goes while its page is open: another module's page stands there, and nothing leads to it any more.
                state.monitorDisplays = null;
                stream.menu.refresh();
                stream.layOut();
                assertFalse(where, stream.menu.modules().contains(ControlCenterModel.PICTURE));
                assertNotEquals(where, ControlCenterModel.PICTURE, stream.menu.module());
                assertNull(where, stream.menu.row(SWITCH_DISPLAY));

                // The curtain comes and goes on the page of the PC, which every stream has.
                stream.menu.back();
                stream.layOut();
                assertNull(where, stream.dock().railEntry(ControlCenterModel.PICTURE));
                stream.dock().railEntry(ControlCenterModel.PC).performClick();
                stream.layOut();
                assertNull(where, stream.menu.row(PRIVACY_CURTAIN));
                state.privacyCurtainOffered = true;
                stream.menu.refresh();
                stream.layOut();
                assertTrue(where, stream.menu.row(PRIVACY_CURTAIN).isShown());
                state.privacyCurtainOffered = false;
                stream.menu.refresh();
                assertNull(where, stream.menu.row(PRIVACY_CURTAIN));
                assertEquals(ControlCenterModel.PC, stream.menu.module());
            }
        }
    }

    @Test
    public void theFactsOverAModuleAreWholeAndBreakOnlyBetweenTwoOfThem() throws Exception {
        for (String language : new String[] {"en", "de", "es", "fr", "it", "ja", "ko", "pl", "pt-rBR", "ru", "tr", "uk", "vi", "zh-rCN", "zh-rTW"}) {
            for (String screen : new String[] {HANDHELD, PHONE_SIDE_LOW, PHONE_SMALL, TELEVISION}) {
                RuntimeEnvironment.setQualifiers(language + "-" + screen);
                StreamMenu.gamepadForTest = true;
                StreamMenu.Options state = Stream.full();
                state.hdr = true;
                try (Stream stream = new Stream(state)) {
                    stream.click(MORE);
                    for (boolean page : new boolean[] {false, true}) {
                        if (page) {
                            stream.dock().railEntry(ControlCenterModel.AUDIO).performClick();
                            stream.layOut();
                        }
                        for (int delay : new int[] {8, 184}) {
                            state.connection = new ConnectionInfo("Gaming PC", 0x0200, 2560, 1440, 144, 20000, null, delay);
                            stream.menu.refresh();
                            stream.layOut();
                            TextView facts = stream.dock().subtitle();
                            String said = facts.getText().toString(), where = language + " " + screen + " " + said;
                            assertTrue(where, said.endsWith(" " + delay + " ms · 2560 × 1440 · 144 fps · HEVC HDR"));
                            assertFalse("a screen reader hears plain words", said.contains("\u00a0"));
                            assertWhole(where + ": ", facts);
                            android.text.Layout layout = facts.getLayout();
                            assertTrue(where + " in " + layout.getLineCount(), layout.getLineCount() <= (page && delay < 100 && !screen.equals(PHONE_SMALL) ? 2 : 3));
                            for (int line = 0; line < layout.getLineCount() - 1; line++) {
                                String until = said.substring(0, layout.getLineEnd(line));
                                assertTrue(where + " breaks after " + until, until.endsWith(" · "));
                            }
                        }
                    }
                }
            }
        }
    }

    @Test
    public void moreIsAGridOfThreeToARowThatIsMadeOnlyWhenAskedFor() throws Exception {
        for (String screen : EVERY) {
            RuntimeEnvironment.setQualifiers(screen);
            try (Stream stream = new Stream()) {
                byKeys(stream.dock().panel());
                assertNull("nothing of it before More", stream.dock().railView());
                stream.click(MORE);
                List<String> modules = stream.menu.modules();
                assertEquals(allButClips(), modules);
                assertEquals("More", stream.dock().heading().toString());
                assertTrue("Return stays one press away", stream.dock().primary().isShown());
                assertFalse("the ways out are on the row", stream.dock().exits().isShown());
                for (int i = 0; i < modules.size(); i++) {
                    MaterialButton tile = stream.dock().railEntry(modules.get(i));
                    assertTrue(screen + ": " + name(tile), tile.isShown() && tile.getHeight() >= stream.dp(screen.equals(TELEVISION) ? 72 : 48) - 1);
                    if (i % 3 == 0) continue;
                    MaterialButton before = stream.dock().railEntry(modules.get(i - 1));
                    assertEquals(screen + ": three to a row", before.getTop(), tile.getTop());
                    assertTrue(tile.getLeft() >= before.getRight());
                }
                assertTrue(stream.dock().railEntry(modules.get(3)).getTop() >= stream.dock().railEntry(modules.get(0)).getBottom());
                assertWhole(screen + ": ", stream.dock().panel());
                assertEquals("Audio\n80%", name(stream.dock().railEntry(ControlCenterModel.AUDIO)));
                assertEquals("Picture\n20 Mbps", name(stream.dock().railEntry(ControlCenterModel.PICTURE)));
                assertEquals("nothing to say", "Power", name(stream.dock().railEntry(ControlCenterModel.POWER)));
                // Into a module, on to the next one, and back over the grid to More.
                stream.dock().railEntry(ControlCenterModel.AUDIO).performClick();
                stream.layOut();
                assertEquals("Audio", stream.dock().heading().toString());
                assertFalse(stream.dock().railView().isShown());
                assertTrue(stream.dock().exits().isShown());
                press(stream.menu, KeyEvent.KEYCODE_BUTTON_R2);
                assertEquals(ControlCenterModel.PC, stream.menu.module());
                stream.dock().onBackPressed();
                stream.layOut();
                assertTrue("on the module it came from", stream.dock().railEntry(ControlCenterModel.PC).hasFocus());
                stream.dock().onBackPressed();
                stream.layOut();
                assertTrue(stream.menu.row(MORE).hasFocus());
                assertTrue(stream.chosen.isEmpty());
            }
        }
    }

    @Test
    public void theGridFollowsTheStreamWithoutBeingBuiltAgain() throws Exception {
        try (Stream stream = new Stream()) {
            byKeys(stream.dock().panel());
            stream.click(MORE);
            MaterialButton audio = stream.dock().railEntry(ControlCenterModel.AUDIO);
            assertTrue(audio.requestFocus());
            stream.state.streamAudioMuted = true;
            stream.menu.refresh();
            assertSame(audio, stream.dock().railEntry(ControlCenterModel.AUDIO));
            assertEquals("Audio\nMuted", name(audio));
            // Another module came with what the PC says now: the focus keeps its place.
            stream.state.splitScreenOffered = true;
            stream.menu.refresh();
            assertNotNull(stream.dock().railEntry(ControlCenterModel.SPLIT));
            assertTrue(stream.dock().railEntry(ControlCenterModel.AUDIO).hasFocus());
        }
    }

    // --- A remote and a controller

    private static final int[] ARROWS = {KeyEvent.KEYCODE_DPAD_UP, KeyEvent.KEYCODE_DPAD_DOWN, KeyEvent.KEYCODE_DPAD_LEFT, KeyEvent.KEYCODE_DPAD_RIGHT};

    // Robolectric moves no focus by itself: what the menu leaves alone goes to the window's own search, as on a device.
    private static void arrow(Stream stream, int key) {
        if (stream.dock().dispatchKeyEvent(new KeyEvent(KeyEvent.ACTION_DOWN, key))) return;
        View focus = stream.dock().panel().findFocus();
        int way = key == KeyEvent.KEYCODE_DPAD_UP ? View.FOCUS_UP : key == KeyEvent.KEYCODE_DPAD_DOWN ? View.FOCUS_DOWN
                : key == KeyEvent.KEYCODE_DPAD_LEFT ? View.FOCUS_LEFT : View.FOCUS_RIGHT;
        View next = focus == null ? null : focus.focusSearch(way);
        if (next != null) next.requestFocus(way);
    }

    /** What the arrows reach from {@code start}. */
    private static Set<View> reached(Stream stream, View start) {
        Set<View> seen = new LinkedHashSet<>();
        ArrayDeque<View> open = new ArrayDeque<>();
        open.add(start);
        seen.add(start);
        while (!open.isEmpty()) {
            View from = open.poll();
            for (int arrow : ARROWS) {
                assertTrue(name(from) + " takes the focus", from.requestFocus());
                arrow(stream, arrow);
                View now = stream.dock().panel().findFocus();
                assertNotNull("an arrow never loses the focus from " + name(from), now);
                if (seen.add(now)) open.add(now);
            }
        }
        return seen;
    }

    private static void assertNoTrap(String where, Stream stream) {
        List<View> all = pressable(stream.dock().panel());
        all.removeIf(part -> !part.isEnabled());
        assertFalse(where, all.isEmpty());
        for (View start : all) {
            Set<View> from = reached(stream, start);
            for (View part : all) assertTrue(where + ": " + name(part) + " from " + name(start), from.contains(part));
        }
        for (View part : all) FocusRingReach.assertWhole(part);
    }

    @Test
    public void theArrowsReachEverythingFromEverywhereOnEveryLevel() throws Exception {
        for (String screen : EVERY) {
            RuntimeEnvironment.setQualifiers(screen);
            StreamMenu.Options state = Stream.full();
            state.problems = "The PC is locked";
            state.health = PerformanceOverlay.Health.POOR;
            try (Stream stream = new Stream(state)) {
                byKeys(stream.dock().panel());
                assertNoTrap(screen + " row", stream);
                stream.click(RATE_CHANGE);
                stream.menu.track().more.performClick();
                settle();
                assertNoTrap(screen + " slider", stream);
                stream.menu.back();
                stream.layOut();
                stream.click(MORE);
                assertNoTrap(screen + " modules", stream);
            }
        }
    }

    @Test @Config(qualifiers = TELEVISION)
    public void triggersJumpAlongTheRowAndLeaveIsThreePressesAway() throws Exception {
        StreamMenu.gamepadForTest = true;
        try (Stream stream = new Stream()) {
            byKeys(stream.dock().panel());
            stream.dock().focusFirstAction();
            assertTrue(stream.menu.row(CLOSE).hasFocus());
            press(stream.menu, KeyEvent.KEYCODE_BUTTON_R2);
            assertTrue("what stands right after Return", stream.menu.row(RATE_CHANGE).hasFocus());
            press(stream.menu, KeyEvent.KEYCODE_BUTTON_R2);
            assertTrue("RT, RT, A leaves", stream.menu.row(DISCONNECT).hasFocus());
            press(stream.menu, KeyEvent.KEYCODE_BUTTON_R2);
            assertTrue("it stops there", stream.menu.row(DISCONNECT).hasFocus());
            for (StreamMenu.Item wanted : Arrays.asList(RATE_CHANGE, CLOSE, STREAM_MUTE, SCREENSHOT, SCREENSHOT)) {
                press(stream.menu, KeyEvent.KEYCODE_BUTTON_L2);
                assertTrue(wanted + "", stream.menu.row(wanted).hasFocus());
            }
            assertTrue(stream.chosen.isEmpty());
            assertEquals("the buttons are on their tiles", "Y", ((TileGrid.Tile) stream.menu.row(KEYBOARD)).hotkey());
            assertTrue(stream.menu.row(KEYBOARD).getContentDescription().toString().endsWith(", Y"));
        }
    }

    // --- Long words and large type

    @Test
    public void longWordsStayWholeInEveryLanguage() throws Exception {
        for (String language : new String[] {"de", "es", "fr", "it", "ja", "ko", "pl", "pt-rBR", "ru", "tr", "uk", "vi", "zh-rCN", "zh-rTW"}) {
            for (String screen : new String[] {PHONE_SMALL, PHONE_SIDE_LOW, HANDHELD, TELEVISION}) {
                RuntimeEnvironment.setQualifiers(language + "-" + screen);
                StreamMenu.Options state = Stream.full();
                state.problems = "!";
                state.health = PerformanceOverlay.Health.POOR;
                try (Stream stream = new Stream(state)) {
                    String where = language + " " + screen + " ";
                    assertWhole(where + "row: ", stream.dock().panel());
                    stream.click(RATE_CHANGE);
                    assertWhole(where + "slider: ", stream.dock().panel());
                    stream.menu.back();
                    stream.click(MORE);
                    assertWhole(where + "modules: ", stream.dock().railView());
                }
            }
        }
    }

    @Test
    public void twiceTheTypeSizeStillReachesEverything() throws Exception {
        RuntimeEnvironment.setFontScale(2f);
        for (String screen : new String[] {PHONE_SMALL, PHONE_SIDE_LOW, HANDHELD, TABLET}) {
            RuntimeEnvironment.setQualifiers("de-" + screen);
            RuntimeEnvironment.setFontScale(2f);
            try (Stream stream = new Stream()) {
                View panel = stream.dock().panel(), frame = stream.dock().frame();
                assertTrue(screen, panel.getTop() >= 0 && panel.getBottom() <= frame.getHeight() + stream.dp(8) + 1);
                assertWhole(screen + ": ", stream.line());
                for (StreamMenu.Item item : Arrays.asList(STREAM_MUTE, CLOSE, RATE_CHANGE, MORE, DISCONNECT, QUIT_GAME)) {
                    View tile = stream.menu.row(item);
                    assertTrue(screen + " " + item, tile.isShown() && tile.getHeight() >= stream.dp(48) - 1);
                }
            }
        }
    }

    // --- Closed, it is gone

    private static int views(View root) {
        int count = 1;
        if (root instanceof ViewGroup group) for (int i = 0; i < group.getChildCount(); i++) count += views(group.getChildAt(i));
        return count;
    }

    @Test
    public void closedFromAnyLevelItLeavesNothingOverTheGame() throws Exception {
        pref(Motion.REDUCE_MOTION, Motion.FULL);
        for (StreamMenu.Item open : new StreamMenu.Item[] {null, RATE_CHANGE, MORE}) {
            try (Stream stream = new Stream()) {
                View root = stream.activity.getWindow().getDecorView();
                int before = views(root), flags = stream.activity.getWindow().getAttributes().flags;
                assertEquals("the menu's one window beside the stream's", 2, WindowInspector.getGlobalWindowViews().size());
                assertEquals("it dims nothing", 0, stream.dock().getWindow().getAttributes().flags & android.view.WindowManager.LayoutParams.FLAG_DIM_BEHIND);
                if (open != null) stream.click(open);
                View content = stream.dock().page().content();
                stream.dock().dismiss();
                settle();
                assertEquals(open + ": no window left", 1, WindowInspector.getGlobalWindowViews().size());
                assertEquals(open + ": no view left over the game", before, views(root));
                assertEquals(open + ": no flag left", flags, stream.activity.getWindow().getAttributes().flags);
                assertNull(stream.dock().blurWindow());
                assertNull(stream.dock().surface().kind());
                assertFalse(content.isAttachedToWindow());
                // What the stream reports next reaches a closed menu, which draws and builds nothing.
                int held = views(content);
                stream.state.problems = "The PC is locked";
                stream.state.streamAudioMuted = true;
                stream.menu.refresh();
                stream.menu.refreshBitrate();
                assertEquals(held, views(content));
                assertNull(stream.menu.problems());
            }
        }
    }

    @Test
    public void itRisesALittleAndLeavesAtOnceAndStandsStillWithReducedMotion() throws Exception {
        pref(Motion.REDUCE_MOTION, Motion.FULL);
        try (Stream stream = new Stream()) {
            assertEquals(R.style.ControlCenterAnimation, stream.dock().getWindow().getAttributes().windowAnimations);
            android.content.res.TypedArray style = stream.activity.obtainStyledAttributes(R.style.ControlCenterAnimation,
                    new int[] {android.R.attr.windowEnterAnimation, android.R.attr.windowExitAnimation});
            assertEquals(R.anim.control_center_enter, style.getResourceId(0, 0));
            assertEquals("closed, it is gone with the next frame", 0, style.getResourceId(1, 0));
            style.recycle();
        }
        pref(Motion.REDUCE_MOTION, Motion.REDUCE);
        try (Stream stream = new Stream()) {
            assertEquals(0, stream.dock().getWindow().getAttributes().windowAnimations);
        }
    }

    // --- Reading it over a bright game

    // The ink on a fill, over the panel, over a white and a black game: the lower of the two.
    private static double contrast(int ink, int fill, int panel) {
        double least = 21;
        for (int game : new int[] {Color.WHITE, Color.BLACK}) {
            int under = ColorUtils.compositeColors(panel, game);
            int on = Color.alpha(fill) == 0 ? under : ColorUtils.compositeColors(fill, under);
            least = Math.min(least, ColorUtils.calculateContrast(ColorUtils.compositeColors(ink, on), on));
        }
        return least;
    }

    private static void assertReads(String what, TextView view, int fill, int panel, double wanted) {
        assertTrue(what + " " + view.getText() + ": " + contrast(view.getCurrentTextColor(), fill, panel), contrast(view.getCurrentTextColor(), fill, panel) >= wanted);
        if (!(view.getText() instanceof Spanned words)) return;
        for (ForegroundColorSpan span : words.getSpans(0, words.length(), ForegroundColorSpan.class)) {
            assertTrue(what + " " + view.getText() + ": " + contrast(span.getForegroundColor(), fill, panel), contrast(span.getForegroundColor(), fill, panel) >= wanted);
        }
    }

    @Test
    public void everyWordReadsOverABrightGameAndMoreSoInHighContrast() throws Exception {
        for (boolean high : new boolean[] {false, true}) {
            pref(AppTheme.HIGH_CONTRAST, high);
            // The least pair of each look as the design names it, to its two decimals.
            double wanted = (high ? 9.14 : 5.38) - .005;
            StreamMenu.Options state = Stream.full();
            state.problems = "The PC is locked";
            state.health = PerformanceOverlay.Health.POOR;
            state.launchNotice = "HDR is off on this PC";
            state.overlayShown = state.streamAudioMuted = true;
            try (Stream stream = new Stream(state)) {
                int panel = stream.dock().surface().glass().fillColor();
                assertEquals("the panel hides the game", 255, Color.alpha(panel));
                String what = high ? "high contrast" : "normal";
                List<View> tiles = new ArrayList<>(stream.line().startTiles());
                tiles.addAll(stream.line().endTiles());
                for (View tile : tiles) {
                    int fill = tile.getBackground() instanceof ControlCenterCards.Tint tint ? tint.fill() : 0;
                    assertReads(what, (TextView) tile, fill, panel, wanted);
                }
                assertReads(what, stream.line().pill.facts, 0, panel, wanted);
                assertReads(what, stream.menu.problems(), 0, panel, wanted);
                assertReads(what, stream.menu.launchNotice(), 0, panel, wanted);
                Context glass = StreamGlass.themed(stream.dock().getContext());
                assertTrue("the focus ring", contrast(MaterialColors.getColor(glass, R.attr.glassRing, 0), 0, panel) >= 3);
                stream.click(RATE_CHANGE);
                assertReads(what, stream.menu.track().name, 0, panel, wanted);
                assertReads(what, stream.menu.track().value, 0, panel, wanted);
                stream.menu.back();
                stream.click(MORE);
                for (String module : stream.menu.modules()) assertReads(what, stream.dock().railEntry(module), 0, panel, wanted);
                assertReads(what, stream.dock().subtitle(), 0, panel, wanted);
            }
        }
    }

    // --- Split screen, right to left, and a stream with nothing of its own

    @Test
    public void aSplitScreensSwitchStandsOverTheRowAndUnderTheTitleBehindIt() throws Exception {
        StreamMenu.Options state = Stream.full();
        List<String> asked = new ArrayList<>();
        state.split = ControlCenterNavigationTest.split(0, asked::add);
        try (Stream stream = new Stream(state)) {
            ControlCenterDock dock = stream.dock();
            assertTrue(dock.side(0).isShown() && dock.side(1).isShown());
            assertTrue("with what the stream says", inWindow(dock.side(0))[1] < inWindow(stream.line().pill.facts)[1]);
            dock.side(1).performClick();
            assertEquals(java.util.Collections.singletonList(null), asked);
            stream.click(MORE);
            assertTrue(dock.side(0).isShown());
            assertSame("behind More it is a part of the panel", dock.panel(), dock.side(0).getParent().getParent());
            stream.menu.back();
            stream.layOut();
            assertTrue(dock.side(0).isShown());
        }
    }

    @Test
    public void rightToLeftItIsTheOtherWayRound() throws Exception {
        for (String screen : new String[] {TABLET, PHONE_SIDE, PHONE}) {
            RuntimeEnvironment.setQualifiers("ldrtl-" + screen);
            RuntimeEnvironment.getApplication().getApplicationInfo().flags |= android.content.pm.ApplicationInfo.FLAG_SUPPORTS_RTL;
            try (Stream stream = new Stream()) {
                View panel = stream.dock().panel();
                panel.getRootView().setLayoutDirection(View.LAYOUT_DIRECTION_RTL);
                stream.layOut();
                assertEquals(View.LAYOUT_DIRECTION_RTL, stream.line().getLayoutDirection());
                assertTrue(screen, inWindow(stream.menu.row(DISCONNECT))[0] >= inWindow(stream.menu.row(QUIT_GAME))[0]);
                assertTrue(screen, inWindow(stream.menu.row(STREAM_MUTE))[0] > inWindow(stream.menu.row(RATE_CHANGE))[0]
                        || screen.equals(PHONE));
                float middle = inWindow(stream.dock().primary())[0] + stream.dock().primary().getWidth() / 2f;
                if (!screen.equals(PHONE_SIDE)) assertEquals(stream.dock().frame().getWidth() / 2f, middle, 1.5f);
                assertWhole(screen + ": ", panel);
            }
        }
    }

    @Test
    public void aStreamWithLittleStartsOnReturnAndNeverOnWhatInterruptsIt() throws Exception {
        for (NvApp.Role role : NvApp.Role.values()) {
            for (String fixture : new String[] {"rubylight-serverinfo.xml", "sunshine-serverinfo.xml", "butterpollo-viewer-serverinfo.xml"}) {
                try (Stream stream = new Stream(options(fixture, role))) {
                    String what = role + " on " + fixture;
                    byKeys(stream.dock().panel());
                    stream.dock().focusFirstAction();
                    assertTrue(what, stream.menu.row(CLOSE).hasFocus());
                    List<StreamMenu.Item> items = itemsOf(stream);
                    assertTrue(what + items, items.contains(MORE) && items.contains(DISCONNECT));
                    for (StreamMenuModel.Cell cell : stream.menu.dock().primary) {
                        assertNotNull(what + ": the policy's " + cell.id, StreamMenuCatalog.find(stream.menu.entries(), cell.id));
                    }
                    assertWhole(what + ": ", stream.dock().panel());
                }
            }
        }
    }

    // --- Pictures to look at, only when asked for

    @Test
    public void previews() throws Exception {
        batteryAt76();
        File directory = ScreenShots.directory("center-line");
        String[][] screens = {{"phone", PHONE}, {"phone-small", PHONE_SMALL}, {"handheld", HANDHELD}, {"phone-side", PHONE_SIDE}, {"tv", TELEVISION}, {"tablet", TABLET}};
        for (String language : new String[] {"en", "de", "ja"}) {
            for (String[] screen : screens) {
                RuntimeEnvironment.setQualifiers(language + "-" + screen[1]);
                for (boolean high : new boolean[] {false, true}) {
                    pref(AppTheme.HIGH_CONTRAST, high);
                    StreamMenu.gamepadForTest = screen[0].equals("handheld");
                    StreamMenu.Options state = Stream.full();
                    try (Stream stream = new Stream(state)) {
                        View game = stream.activity.getWindow().getDecorView();
                        game.setBackground(new android.graphics.drawable.GradientDrawable(android.graphics.drawable.GradientDrawable.Orientation.TL_BR,
                                new int[] {0xFFBFE3FF, 0xFFFFF4D6, 0xFF7FC8A9}));
                        String name = screen[0] + "-" + language + (high ? "-contrast" : "") + "-";
                        boolean keys = screen[0].equals("tv") || screen[0].equals("handheld");
                        if (keys) byKeys(stream.dock().panel());
                        stream.menu.refresh();
                        stream.layOut();
                        if (keys) stream.dock().focusFirstAction();
                        shoot(stream, new File(directory, name + "row.png"));
                        state.health = PerformanceOverlay.Health.POOR;
                        stream.menu.refresh();
                        stream.layOut();
                        shoot(stream, new File(directory, name + "struggling.png"));
                        state.health = PerformanceOverlay.Health.GOOD;
                        stream.menu.refresh();
                        stream.click(RATE_CHANGE);
                        stream.menu.track().more.performClick();
                        settle();
                        shoot(stream, new File(directory, name + "slider.png"));
                        stream.menu.back();
                        stream.click(MORE);
                        shoot(stream, new File(directory, name + "modules.png"));
                        stream.dock().railEntry(ControlCenterModel.AUDIO).performClick();
                        stream.layOut();
                        shoot(stream, new File(directory, name + "audio.png"));
                    }
                }
            }
        }
    }

    @Test
    public void favoritePreviews() throws Exception {
        File directory = ScreenShots.directory("favorites");
        var prefs = android.preference.PreferenceManager.getDefaultSharedPreferences(RuntimeEnvironment.getApplication());
        String pins = "clipboard_receive,controller_mouse,screenshot,microphone,overlay";
        try {
            for (String[] device : new String[][] {{"phone", PHONE}, {"landscape", PHONE_SIDE}, {"tv", TELEVISION}}) {
                RuntimeEnvironment.setQualifiers("en-" + device[1]);
                for (String layout : List.of("default", "row", "compact")) {
                    prefs.edit().putString(ControlCenterFavorites.FAVORITES_KEY, layout.equals("default") ? "" : layout + ":" + pins).commit();
                    try (Stream stream = new Stream()) {
                        stream.activity.getWindow().getDecorView().setBackgroundColor(0xFFBFE3FF);
                        if (device[0].equals("tv")) byKeys(stream.dock().panel());
                        stream.layOut();
                        assertTrue(stream.menu.row(MORE).isShown());
                        assertTrue(stream.menu.row(DISCONNECT).isShown());
                        shoot(stream, new File(directory, device[0] + "-" + layout + ".png"));
                        if (!layout.equals("row")) continue;
                        ControlCenterFavorites.show(stream.activity);
                        var sheet = (ActionSheet) org.robolectric.shadows.ShadowDialog.getLatestDialog();
                        settle();
                        var size = stream.activity.getResources().getDisplayMetrics();
                        ScreenShots.capture(stream.activity, sheet, size.widthPixels, size.heightPixels,
                                new File(directory, device[0] + "-editor.png"));
                        sheet.dismiss();
                    }
                }
            }
        } finally {
            prefs.edit().remove(ControlCenterFavorites.FAVORITES_KEY).commit();
        }
    }

    private static void shoot(Stream stream, File file) throws Exception {
        android.util.DisplayMetrics size = stream.activity.getResources().getDisplayMetrics();
        ScreenShots.capture(stream.activity, stream.dock(), size.widthPixels, size.heightPixels, file);
    }
}
