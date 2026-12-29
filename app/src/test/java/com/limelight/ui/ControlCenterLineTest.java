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
        final StreamMenu menu;

        Stream() throws Exception {
            this(full());
        }

        Stream(StreamMenu.Options state) {
            this.state = state;
            if (state.bitrateChange != null) {
                state.bitrateChange = kbps -> {
                    rates.add(kbps);
                    state.bitrateKbps = kbps;
                    return kbps;
                };
            }
            state.bitrateModeChange = mode -> {
                state.automaticBitrateOn = mode == StreamMenuModel.LiveBitrate.AUTO;
                state.keepBitrateOn = mode == StreamMenuModel.LiveBitrate.KEEP;
            };
            activity.setTheme(R.style.StreamTheme);
            menu = new StreamMenu(activity, () -> state, item -> {
                chosen.add(item);
                if (item == OVERLAY) state.overlayShown = !state.overlayShown;
                if (item == STREAM_MUTE) state.streamAudioMuted = !state.streamAudioMuted;
            }, null, new SavedShortcuts().add("Snip", "WIN+SHIFT+S"));
            menu.show();
            layOut();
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

    @Test
    public void theLineSaysHowTheStreamIsDoingAndOpensItsDiagnostics() throws Exception {
        try (Stream stream = new Stream()) {
            Shadows.shadowOf((android.os.BatteryManager) stream.activity.getSystemService(Context.BATTERY_SERVICE))
                    .setIntProperty(android.os.BatteryManager.BATTERY_PROPERTY_CAPACITY, 76);
            byKeys(stream.dock().panel());
            stream.menu.refresh();
            stream.layOut();
            MaterialButton facts = stream.line().pill.facts;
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
    public void aStrugglingStreamOffersOnlyTheHelpThatReallyExists() throws Exception {
        StreamMenu.Options state = Stream.full();
        try (Stream stream = new Stream(state)) {
            byKeys(stream.dock().panel());
            state.problems = "The network is slow";
            stream.menu.refresh();
            stream.layOut();
            ControlCenterPill pill = stream.line().pill;
            assertTrue(stream.menu.showsProblems());
            assertEquals("The network is slow", stream.menu.problems().getText().toString());
            assertTrue(stream.menu.problems().isShown());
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
            state.problemsReconnect = true;
            stream.menu.refresh();
            assertEquals("Reconnect stream", name(stream.line().pill.fix()));
            stream.line().pill.fix().performClick();
            assertEquals(Arrays.asList(RECONNECT), stream.chosen);
        }
        StreamMenu.Options none = Stream.full();
        none.rateChangeBitrate = false;
        none.host.encoderBitrateSupported = false;
        none.problems = "The network is slow";
        try (Stream stream = new Stream(none)) {
            assertNull("no Auto on this PC, so no button for it", stream.line().pill.fix());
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

    // --- More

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
            state.problems = "The network is slow";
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
                stream.state.problems = "The network is slow";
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
            state.problems = "The network is slow";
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
        File directory = ScreenShots.directory("center-line");
        String[][] screens = {{"phone", PHONE}, {"phone-small", PHONE_SMALL}, {"handheld", HANDHELD}, {"phone-side", PHONE_SIDE}, {"tv", TELEVISION}, {"tablet", TABLET}};
        for (String language : new String[] {"en", "de", "ja"}) {
            for (String[] screen : screens) {
                RuntimeEnvironment.setQualifiers(language + "-" + screen[1]);
                for (boolean high : new boolean[] {false, true}) {
                    if (high && !language.equals("en")) continue;
                    pref(AppTheme.HIGH_CONTRAST, high);
                    StreamMenu.gamepadForTest = screen[0].equals("handheld");
                    StreamMenu.Options state = Stream.full();
                    try (Stream stream = new Stream(state)) {
                        Shadows.shadowOf((android.os.BatteryManager) stream.activity.getSystemService(Context.BATTERY_SERVICE))
                                .setIntProperty(android.os.BatteryManager.BATTERY_PROPERTY_CAPACITY, 76);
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
                        state.problems = "The network drops data";
                        stream.menu.refresh();
                        stream.layOut();
                        shoot(stream, new File(directory, name + "struggling.png"));
                        state.problems = null;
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

    private static void shoot(Stream stream, File file) throws Exception {
        android.util.DisplayMetrics size = stream.activity.getResources().getDisplayMetrics();
        ScreenShots.capture(stream.activity, stream.dock(), size.widthPixels, size.heightPixels, file);
    }
}
