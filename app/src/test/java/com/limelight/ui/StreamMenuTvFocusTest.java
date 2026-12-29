package com.limelight.ui;

import android.app.Activity;
import android.app.Application;
import android.view.View;

import com.limelight.R;
import com.limelight.binding.input.KeyboardShortcuts;
import com.limelight.nvstream.http.ComputerDetails;
import com.limelight.nvstream.http.NvApp;
import com.limelight.nvstream.http.TestHosts;

import org.junit.Test;
import org.junit.runner.RunWith;
import org.robolectric.Robolectric;
import org.robolectric.RobolectricTestRunner;
import org.robolectric.annotation.Config;
import org.robolectric.annotation.GraphicsMode;
import org.robolectric.shadows.ShadowLooper;
import org.robolectric.util.ReflectionHelpers;

import java.io.File;
import java.util.ArrayList;
import java.util.List;
import java.util.concurrent.TimeUnit;

import static com.limelight.ui.StreamMenu.Item.*;
import static org.junit.Assert.*;

/**
 * The Control Center on a 1080p TV (nightjar#52, nightjar#63, redesigned as a dock for 7.0): Back opens it with focus on
 * its first card, Down walks the cards and rows to Return to stream and Disconnect, the arrow toward the rail reaches
 * the lit module, and Back again closes it without leaving. Set NIGHTJAR_PREVIEW_OUTPUT to capture the dock, on a TV
 * and on a handheld held sideways.
 */
@RunWith(RobolectricTestRunner.class)
@Config(sdk = 34, application = Application.class, qualifiers = "w960dp-h540dp-land-television-xhdpi")
@GraphicsMode(GraphicsMode.Mode.NATIVE)
public class StreamMenuTvFocusTest {
    /** Each label key of the shared model resolves to a non-empty Android string. */
    // keep class body clean

    private static StreamMenu open(Activity activity, List<StreamMenu.Item> chosen) {
        activity.setTheme(R.style.StreamTheme);
        ComputerDetails host = TestHosts.details("rubylight-serverinfo.xml");
        StreamMenu.Options state = new StreamMenu.Options(NvApp.Role.STREAM, host);
        state.appName = "Open World";
        state.streamWidth = 2560;
        state.streamHeight = 1440;
        state.streamFps = 144;
        state.videoFormat = 0x200;
        state.hdr = true;
        state.webUiAddress = true;
        state.hostMenu = true;
        state.overlayShown = true;
        state.controllerMouseAvailable = true;
        state.microphoneOffered = true;
        List<KeyboardShortcuts.Shortcut> saved = new ArrayList<>();
        saved.add(new KeyboardShortcuts.Shortcut("a", "Task view", KeyboardShortcuts.parseChord("WIN+TAB")));
        saved.add(new KeyboardShortcuts.Shortcut("b", "Snip", KeyboardShortcuts.parseChord("WIN+SHIFT+S")));
        StreamMenu menu = new StreamMenu(activity, () -> state, chosen::add, null, new StreamMenu.Shortcuts() {
            @Override public List<KeyboardShortcuts.Shortcut> saved() { return new ArrayList<>(saved); }
            @Override public void save(List<KeyboardShortcuts.Shortcut> shortcuts) { }
            @Override public void send(int[] keys) { }
        });
        menu.show();
        menu.row(StreamMenu.Item.MORE).performClick();
        menu.sheet().railEntry(menu.module()).performClick();
        ShadowLooper.idleMainLooper(100, TimeUnit.MILLISECONDS);
        return menu;
    }

    private static void capture(Activity activity, StreamMenu menu, String name) throws Exception {
        String output = System.getenv("NIGHTJAR_PREVIEW_OUTPUT");
        if (output == null || output.isBlank()) return;
        File directory = new File(output, "day");
        assertTrue(directory.isDirectory() || directory.mkdirs());
        TvScreensPreviewTest.captureDialog(activity, menu.sheet(), new File(directory, name));
    }

    @Test
    public void focusStartsOnTheFirstTileAndDownWalksTheGridToTheWaysOut() throws Exception {
        try (var controller = Robolectric.buildActivity(Activity.class).setup().visible()) {
            Activity activity = controller.get();
            List<StreamMenu.Item> chosen = new ArrayList<>();
            StreamMenu menu = open(activity, chosen);
            // A remote's press leaves the sheet's own window in focus mode before its first focus lands.
            Object root = ReflectionHelpers.callInstanceMethod(menu.sheet().getWindow().getDecorView(), "getViewRootImpl");
            ReflectionHelpers.callInstanceMethod(root, "ensureTouchMode", ReflectionHelpers.ClassParameter.from(boolean.class, false));
            layOut(menu);
            // What the sheet does once it is attached, or a page is shown, outside touch mode.
            menu.sheet().focusFirstAction();
            View focused = menu.sheet().getWindow().getDecorView().findFocus();
            assertEquals(ControlCenterModel.DOCK, menu.sheet().placement());
            assertSame("focus starts on the first card, not on Disconnect", menu.row(KEYBOARD), focused);
            assertSame(menu.grid().getChildAt(0), focused);
            assertEquals("the header says the stream's mode, as desktop Nightjar's", "2560 × 1440 · 144 fps · HEVC HDR",
                    menu.sheet().subtitle().getText().toString());
            assertSame("Right is the next card", menu.grid().getChildAt(1), focused.focusSearch(View.FOCUS_RIGHT));
            assertSame("Up from the first row reaches the way back to the modules",
                    menu.sheet().panel().findViewById(R.id.action_sheet_back), focused.focusSearch(View.FOCUS_UP));

            View next = focused;
            boolean passedReturn = false;
            for (int row = 0; row < 16 && next != null && next != menu.row(DISCONNECT); row++) {
                // As a remote's press does, the page scrolls the focused card into view before the next move.
                assertTrue(next.requestFocus());
                passedReturn |= next == menu.row(CLOSE);
                next = next.focusSearch(View.FOCUS_DOWN);
            }
            assertSame("Down through the cards and rows reaches Disconnect", menu.row(DISCONNECT), next);
            assertTrue("past Return to stream, the first control under the page", passedReturn);
            assertTrue(focused.requestFocus());
            ShadowLooper.idleMainLooper(400, TimeUnit.MILLISECONDS);
            menu.row(KEYBOARD).jumpDrawablesToCurrentState();
            capture(activity, menu, "tv-stream-menu.png");

            menu.sheet().onBackPressed();
            assertEquals("Back is on the module it came from", ControlCenterModel.QUICK, menu.sheet().focusedModule());
            menu.sheet().onBackPressed();
            assertNotNull(menu.row(StreamMenu.Item.MORE));
            menu.sheet().onBackPressed();
            assertFalse(menu.sheet().isShowing());
            assertTrue("Back closes the menu and nothing else", chosen.isEmpty());
        }
    }

    /**
     * A handheld such as the Retroid Pocket held sideways: the dock at its compact width against the end edge, its cards
     * two to a row at the design's height, the ways out in sight under them; then the shortcuts page.
     */
    @Test @Config(qualifiers = "w640dp-h360dp-land-xxhdpi")
    public void aHandheldShowsTheCompactDockWithItsCardsTwoToARow() throws Exception {
        try (var controller = Robolectric.buildActivity(Activity.class).setup().visible()) {
            Activity activity = controller.get();
            StreamMenu menu = open(activity, new ArrayList<>());
            layOut(menu);
            android.content.res.Resources res = activity.getResources();
            assertEquals(ControlCenterModel.DOCK, menu.sheet().placement());
            View panel = menu.sheet().panel();
            assertEquals(res.getDimensionPixelSize(R.dimen.nj_size_control_center_width_compact), panel.getWidth());
            assertEquals("against the end edge, its margin clear of it",
                    1920 - res.getDimensionPixelSize(R.dimen.control_center_margin), panel.getRight());
            assertTrue("the picture stays in sight beside it", panel.getLeft() >= 1920 / 3);
            assertTrue("inside the window", panel.getTop() >= 0 && panel.getBottom() <= 1080);
            assertEquals(2, menu.grid().columns());
            float density = res.getDisplayMetrics().density;
            View tile = menu.row(KEYBOARD);
            // A window this low gets the low card, so two rows of cards show between the header and the ways out.
            int card = res.getDimensionPixelSize(R.dimen.control_center_card_low);
            assertTrue("a card has the low window's height: " + tile.getHeight() / density + "dp",
                    tile.getHeight() >= card && tile.getHeight() <= card + 24 * density);
            View page = menu.sheet().page().scroll(), third = menu.grid().getChildAt(2);
            assertTrue("two rows of cards are in sight: " + (topIn(third, page) + third.getHeight()) / density + " of "
                    + page.getHeight() / density + "dp", topIn(third, page) + third.getHeight() <= page.getHeight());
            assertTrue("Return to stream is in sight", menu.sheet().primary().isShown()
                    && menu.sheet().primary().getHeight() >= 48 * density);
            assertEquals("Keyboard", ((android.widget.TextView) tile).getText().toString());
            assertNoLabelCut(menu);
            capture(activity, menu, "handheld-stream-menu.png");
            menu.reveal(SHORTCUTS).performClick();
            layOut(menu);
            capture(activity, menu, "handheld-stream-shortcuts.png");
            // The modules stand on their own page, each a full touch target with its whole name.
            menu.back();
            menu.back();
            layOut(menu);
            assertNoModuleCut(menu);
            for (String module : menu.modules()) {
                View entry = menu.sheet().railEntry(module);
                assertTrue(module + " is a touch target", entry.getHeight() >= 48 * density && entry.getWidth() >= 48 * density);
            }
            menu.sheet().dismiss();
        }
    }

    /**
     * A card, the module with the focus and Return to stream paint their own colours. A MaterialButton hands a background that is
     * not its own the tint of its style, clear at rest: that once painted every card and Return to stream away.
     */
    @Test
    public void theCardsTheFocusedModuleAndReturnToStreamPaintTheirOwnColours() throws Exception {
        try (var controller = Robolectric.buildActivity(Activity.class).setup().visible()) {
            Activity activity = controller.get();
            StreamMenu menu = open(activity, new ArrayList<>());
            layOut(menu);
            int moon = androidx.core.content.ContextCompat.getColor(activity, R.color.nj_color_moon);
            assertEquals("Return to stream is the ruby action", moon, middle(menu.sheet().primary()));
            assertNotEquals("a card at rest has its tint", 0, android.graphics.Color.alpha(middle(menu.row(KEYBOARD))));
            menu.back();
            layOut(menu);
            View module = menu.sheet().railEntry(ControlCenterModel.QUICK);
            ControlCenterTest.byKeys(module);
            assertTrue(menu.sheet().railEntry(ControlCenterModel.PICTURE).requestFocus());
            module.jumpDrawablesToCurrentState();
            assertEquals("a module at rest is flat", 0, painted(module));
            assertTrue(module.requestFocus());
            module.jumpDrawablesToCurrentState();
            int ring = Math.round(2 * (module.getWidth() + module.getHeight()) * activity.getResources().getDisplayMetrics().density);
            assertTrue("the module with the focus paints its ring: " + painted(module) + " of " + ring, painted(module) >= ring);
            menu.back();
            layOut(menu);
            assertEquals("and so has the row", moon, middle(menu.row(CLOSE)));
            assertNotEquals("and a switch that is on", 0, android.graphics.Color.alpha(middle(menu.row(OVERLAY))));
            menu.sheet().dismiss();
        }
    }

    // A view's top inside an ancestor, by their layout alone.
    private static int topIn(View view, View ancestor) {
        int top = 0;
        for (View at = view; at != ancestor; at = (View) at.getParent()) top += at.getTop();
        return top;
    }

    // How many solid pixels a view's background paints, with the ring's room around it.
    private static int painted(View view) {
        int room = Math.round(8 * view.getResources().getDisplayMetrics().density), wide = view.getWidth() + 2 * room, high = view.getHeight() + 2 * room;
        android.graphics.Bitmap bitmap = android.graphics.Bitmap.createBitmap(wide, high, android.graphics.Bitmap.Config.ARGB_8888);
        android.graphics.Canvas canvas = new android.graphics.Canvas(bitmap);
        canvas.translate(room, room);
        view.getBackground().setBounds(0, 0, view.getWidth(), view.getHeight());
        view.getBackground().draw(canvas);
        int[] pixels = new int[wide * high];
        bitmap.getPixels(pixels, 0, wide, 0, 0, wide, high);
        int solid = 0;
        for (int pixel : pixels) if (android.graphics.Color.alpha(pixel) > 200) solid++;
        return solid;
    }

    // What a view's background paints at its middle, in the bounds the view gives it when it draws.
    private static int middle(View view) {
        android.graphics.Bitmap bitmap = android.graphics.Bitmap.createBitmap(view.getWidth(), view.getHeight(),
                android.graphics.Bitmap.Config.ARGB_8888);
        android.graphics.drawable.Drawable background = view.getBackground();
        background.setBounds(0, 0, view.getWidth(), view.getHeight());
        background.draw(new android.graphics.Canvas(bitmap));
        return bitmap.getPixel(view.getWidth() / 2, view.getHeight() / 2);
    }

    /** German words run longest: every tile and the ways out keep their whole label. */
    @Test @Config(qualifiers = "de-w640dp-h360dp-land-xxhdpi")
    public void germanLabelsFitTheirTiles() throws Exception {
        try (var controller = Robolectric.buildActivity(Activity.class).setup().visible()) {
            Activity activity = controller.get();
            StreamMenu menu = open(activity, new ArrayList<>());
            layOut(menu);
            assertEquals("Tastatur", ((android.widget.TextView) menu.row(KEYBOARD)).getText().toString());
            assertNoLabelCut(menu);
            // Beside Return to stream's icon the ways out are their names alone, so Spiel beenden fits beside Trennen.
            assertNull(menu.row(DISCONNECT).getIcon());
            assertFalse("Quit game stands beside Disconnect, not on a row of its own",
                    ((ActionSheet.FooterBar) menu.row(DISCONNECT).getParent()).split());
            capture(activity, menu, "handheld-stream-menu-de.png");
            menu.back();
            layOut(menu);
            assertNoModuleCut(menu);
            menu.sheet().dismiss();
        }
    }

    /** Each label key of the shared model resolves to a non-empty Android string. */
    @Test
    public void everyModelLabelKeyHasItsEnglishString() throws Exception {
        try (var controller = Robolectric.buildActivity(Activity.class).setup()) {
            java.util.Map<String, String> labels = StreamMenuModel.labels();
            assertTrue(labels.size() > 20);
            for (String key : new java.util.LinkedHashSet<>(labels.values())) {
                int id = StreamMenu.tileLabel(key);
                assertNotEquals("no string for " + key, 0, id);
                assertFalse(key, controller.get().getString(id).trim().isEmpty());
            }
        }
    }

    private static void assertNoLabelCut(StreamMenu menu) {
        List<android.widget.TextView> labels = new ArrayList<>();
        for (int i = 0; i < menu.grid().getChildCount(); i++) labels.add((android.widget.TextView) menu.grid().getChildAt(i));
        View footer = (View) menu.row(DISCONNECT).getParent();
        for (int i = 0; i < ((android.view.ViewGroup) footer).getChildCount(); i++) {
            labels.add((android.widget.TextView) ((android.view.ViewGroup) footer).getChildAt(i));
        }
        labels.add(menu.sheet().primary());
        assertWhole(labels);
    }

    // The same for the modules' names, on the page behind More.
    private static void assertNoModuleCut(StreamMenu menu) {
        List<android.widget.TextView> labels = new ArrayList<>();
        for (String module : menu.modules()) labels.add(menu.sheet().railEntry(module));
        assertTrue(menu.sheet().railView().isShown());
        assertWhole(labels);
    }

    private static void assertWhole(List<android.widget.TextView> labels) {
        for (android.widget.TextView label : labels) {
            android.text.Layout layout = label.getLayout();
            assertNotNull(label.getText().toString(), layout);
            for (int line = 0; line < layout.getLineCount(); line++) {
                assertEquals("\"" + label.getText() + "\" is cut", 0, layout.getEllipsisCount(line));
            }
            assertTrue("\"" + label.getText() + "\" runs past its lines", layout.getLineCount() <= label.getMaxLines());
        }
    }

    // The sheet's window draws no frames here: measure and lay it out at 1080p so focus search sees the rows.
    private static void layOut(StreamMenu menu) {
        ShadowLooper.idleMainLooper(400, TimeUnit.MILLISECONDS);
        View sheet = menu.sheet().getWindow().getDecorView();
        sheet.measure(View.MeasureSpec.makeMeasureSpec(1920, View.MeasureSpec.AT_MOST),
                View.MeasureSpec.makeMeasureSpec(1080, View.MeasureSpec.AT_MOST));
        sheet.layout(0, 0, sheet.getMeasuredWidth(), sheet.getMeasuredHeight());
        ShadowLooper.idleMainLooper(400, TimeUnit.MILLISECONDS);
    }
}
