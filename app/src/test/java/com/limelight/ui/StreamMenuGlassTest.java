package com.limelight.ui;

import android.app.Activity;
import android.app.Application;
import android.graphics.Color;
import android.graphics.ColorFilter;
import android.graphics.PorterDuff;
import android.graphics.PorterDuffColorFilter;
import android.os.Build;
import android.view.View;
import android.view.WindowManager;

import com.google.android.material.button.MaterialButton;
import com.limelight.R;
import com.limelight.console.ConnectionInfo;
import com.limelight.nvstream.http.NvApp;
import com.limelight.nvstream.http.TestHosts;

import org.junit.After;
import org.junit.Test;
import org.junit.runner.RunWith;
import org.robolectric.Robolectric;
import org.robolectric.RobolectricTestRunner;
import org.robolectric.annotation.Config;
import org.robolectric.annotation.GraphicsMode;
import org.robolectric.shadows.ShadowLooper;

import java.util.ArrayList;
import java.util.List;
import java.util.concurrent.TimeUnit;

import static com.limelight.ui.StreamMenu.Item.*;
import static org.junit.Assert.*;

/**
 * The glass stream menu's own rules: closed it leaves nothing on the stream, its blur window lives only while it is open and
 * only where the tier and the system allow, one way out is red, and the bitrate slider commits through the stream's path.
 */
@RunWith(RobolectricTestRunner.class)
@Config(sdk = 34, application = Application.class, qualifiers = "w960dp-h540dp-land-xhdpi")
@GraphicsMode(GraphicsMode.Mode.NATIVE)
public class StreamMenuGlassTest {
    @After
    public void forget() {
        MenuBlurWindow.enabledForTest = null;
    }

    private static StreamMenu open(Activity activity, java.util.function.Consumer<StreamMenu.Options> fill) {
        activity.setTheme(R.style.StreamTheme);
        StreamMenu.Options state = new StreamMenu.Options(NvApp.Role.STREAM, TestHosts.details("rubylight-serverinfo.xml"));
        state.appName = "Skybound";
        state.streamWidth = 1920;
        state.streamHeight = 1080;
        state.streamFps = 120;
        if (fill != null) fill.accept(state);
        StreamMenu menu = new StreamMenu(activity, () -> state, item -> { }, null, null);
        menu.show();
        ShadowLooper.idleMainLooper(100, TimeUnit.MILLISECONDS);
        return menu;
    }

    private static List<View> walk(View root) {
        List<View> all = new ArrayList<>();
        java.util.ArrayDeque<View> left = new java.util.ArrayDeque<>(List.of(root));
        while (!left.isEmpty()) {
            View view = left.pop();
            all.add(view);
            if (view instanceof android.view.ViewGroup) {
                android.view.ViewGroup group = (android.view.ViewGroup) view;
                for (int i = 0; i < group.getChildCount(); i++) left.add(group.getChildAt(i));
            }
        }
        return all;
    }

    @Test
    public void theBlurWindowAsksForAnAndroidATierThatCanAffordItAndTheSystemSwitch() {
        assertTrue(MenuBlurWindow.allowed(Build.VERSION_CODES.S, GlassTier.LIVE, true));
        assertTrue(MenuBlurWindow.allowed(34, GlassTier.LIVE, true));
        assertFalse("older than the call", MenuBlurWindow.allowed(Build.VERSION_CODES.R, GlassTier.LIVE, true));
        assertFalse("the system turned blur off", MenuBlurWindow.allowed(34, GlassTier.LIVE, false));
        assertFalse("the baked tier never adds a window", MenuBlurWindow.allowed(34, GlassTier.BAKED, true));
    }

    /** The bar for the stream path: closed, the blur window and the panel are gone, and the activity's own window has nothing new. */
    @Test
    public void closedTheMenuLeavesNothingOnTheStream() {
        try (var controller = Robolectric.buildActivity(Activity.class).setup().visible()) {
            Activity activity = controller.get();
            int before = walk(activity.getWindow().getDecorView()).size();
            int flagsBefore = activity.getWindow().getAttributes().flags;
            MenuBlurWindow.enabledForTest = true;
            StreamMenu menu = open(activity, null);
            MenuBlurWindow blur = menu.sheet().blurWindow();
            // Robolectric's tier can land on baked; the rule itself is pinned above. When it did open, it must also close.
            menu.sheet().dismiss();
            ShadowLooper.idleMainLooper(400, TimeUnit.MILLISECONDS);
            assertFalse(menu.sheet().isShowing());
            if (blur != null) assertFalse("the blur window is removed, not hidden", blur.isShowing());
            assertNull("and forgotten", menu.sheet().blurWindow());
            assertNull(menu.sheet().surface().kind());
            assertFalse(menu.sheet().surface().listening());
            assertEquals("no view left on the stream's window", before, walk(activity.getWindow().getDecorView()).size());
            assertEquals("no flag left on the stream's window", flagsBefore, activity.getWindow().getAttributes().flags);
        }
    }

    @Test
    public void whenTheSystemHasNoBlurThereIsNoSecondWindowAndTheFillIsBaked() {
        try (var controller = Robolectric.buildActivity(Activity.class).setup().visible()) {
            MenuBlurWindow.enabledForTest = false;
            StreamMenu menu = open(controller.get(), null);
            assertNull(menu.sheet().blurWindow());
            assertEquals(ControlCenterModel.BAKED, menu.sheet().surface().kind());
            assertFalse("without a blur there is nothing to listen for", menu.sheet().surface().listening());
            int fill = menu.sheet().surface().glass().fillColor();
            assertEquals(androidx.core.content.ContextCompat.getColor(controller.get(), R.color.nj_surface_control_center_baked_fill), fill);
            assertTrue("opaque enough to read over any game", Color.alpha(fill) >= 0xE0);
            menu.sheet().dismiss();
        }
    }

    @Test
    public void thePanelDimsNothingAroundItself() {
        try (var controller = Robolectric.buildActivity(Activity.class).setup().visible()) {
            StreamMenu menu = open(controller.get(), null);
            int flags = menu.sheet().getWindow().getAttributes().flags;
            assertEquals("the stream beside the panel stays as bright as it was", 0, flags & WindowManager.LayoutParams.FLAG_DIM_BEHIND);
            menu.sheet().dismiss();
        }
    }

    @Test
    public void theLastWayOutThatEndsSomethingIsTheOneRedControl() {
        try (var controller = Robolectric.buildActivity(Activity.class).setup().visible()) {
            StreamMenu menu = open(controller.get(), null);
            // On the first page's row it is the last tile.
            java.util.List<MaterialButton> row = new java.util.ArrayList<>(menu.sheet().line().startTiles());
            row.addAll(menu.sheet().line().endTiles());
            java.util.List<MaterialButton> ending = new java.util.ArrayList<>(row);
            ending.removeIf(tile -> !(tile.getBackground() instanceof GlassControlDrawable glass) || glass.kind() != GlassControlDrawable.Kind.DANGER);
            assertEquals(java.util.List.of(row.get(row.size() - 1)), ending);
            // Under a module's page it is the last of the ways out.
            menu.row(StreamMenu.Item.MORE).performClick();
            menu.sheet().railEntry(menu.module()).performClick();
            int red = 0;
            MaterialButton last = null;
            android.view.ViewGroup footer = (android.view.ViewGroup) menu.row(DISCONNECT).getParent();
            for (int i = 0; i < footer.getChildCount(); i++) {
                MaterialButton button = (MaterialButton) footer.getChildAt(i);
                last = button;
                if (((GlassControlDrawable) button.getBackground()).kind() == GlassControlDrawable.Kind.DANGER) red++;
            }
            assertEquals(1, red);
            assertEquals(GlassControlDrawable.Kind.DANGER, ((GlassControlDrawable) last.getBackground()).kind());
            menu.sheet().dismiss();
        }
    }

    @Test
    public void theHeaderIsTheGamesNameOverItsFactsAndReturnToStreamClosesTheMenu() {
        try (var controller = Robolectric.buildActivity(Activity.class).setup().visible()) {
            StreamMenu menu = open(controller.get(), o -> {
                o.appName = "Skybound";
                o.streamFps = 120;
            });
            assertEquals("Skybound", menu.sheet().heading().toString());
            assertEquals(View.VISIBLE, menu.sheet().subtitle().getVisibility());
            assertTrue(menu.sheet().subtitle().getText().toString().contains("120 fps"));
            menu.row(CLOSE).performClick();
            assertFalse(menu.sheet().isShowing());
        }
    }

    /** A status row runs the same item as the tile it replaces, and a hotkey on a cell still reaches it. */
    @Test
    public void statusRowsCarryTheirValueAndRunTheirItem() {
        try (var controller = Robolectric.buildActivity(Activity.class).setup().visible()) {
            Activity activity = controller.get();
            activity.setTheme(R.style.StreamTheme);
            StreamMenu.Options state = new StreamMenu.Options(NvApp.Role.STREAM, TestHosts.details("rubylight-serverinfo.xml"));
            state.streamFps = 120;
            state.bitrateKbps = 80000;
            state.overlayShown = true;
            List<StreamMenu.Item> chosen = new ArrayList<>();
            StreamMenu menu = new StreamMenu(activity, () -> state, chosen::add, null, null);
            menu.show();
            int rows = 0;
            for (String tab : menu.modules()) {
                menu.select(tab);
                List<StreamMenuModel.Cell> cards = menu.dock().page(tab).cards;
                for (int at = 0; at < cards.size(); at++) {
                    View view = menu.cell(at);
                    assertNotNull("every card of the model has its view: " + cards.get(at).id, view);
                    if (view instanceof MenuRow) {
                        MenuRow row = (MenuRow) view;
                        rows++;
                        assertTrue("a finger's reach", row.getMinimumHeight() >= 48 * activity.getResources().getDisplayMetrics().density);
                        if ("rate_change".equals(cards.get(at).id)) {
                            assertEquals("120 fps", row.value());
                            assertTrue(row.getContentDescription().toString().endsWith(", 120 fps"));
                        }
                        if ("bitrate".equals(cards.get(at).id)) {
                            String bitrate = BitrateSlider.text(activity, 80000);
                            assertEquals(bitrate, row.value());
                            assertTrue(row.getContentDescription().toString().endsWith(", " + bitrate));
                        }
                    }
                }
            }
            assertTrue("the bitrate and the overlay's page are rows with their values", rows >= 2);
            // A page row opens its page; one that reports says so once.
            menu.reveal(BITRATE).performClick();
            assertEquals(java.util.Arrays.asList(BITRATE), chosen);
            menu.sheet().dismiss();
        }
    }

    @Test
    public void theBitrateSliderCommitsOnceThroughTheStreamsPathAndNamesItsValue() {
        try (var controller = Robolectric.buildActivity(Activity.class).setup().visible()) {
            List<Integer> sent = new ArrayList<>();
            StreamMenu menu = open(controller.get(), o -> {
                o.bitrateKbps = 40000;
                o.bitrateChange = kbps -> {
                    sent.add(kbps);
                    return kbps;
                };
            });
            assertEquals(ControlCenterModel.QUICK, menu.module());
            assertNull("the bitrate has one place, on Picture, as in the desktop app", menu.bitrateSlider());
            assertNotNull(menu.reveal(BITRATE));
            assertEquals(ControlCenterModel.PICTURE, menu.module());
            StepSlider slider = menu.bitrateSlider();
            assertNotNull("the live Bitrate slider stands on its page", slider);
            assertTrue("nothing goes out before the slider moves", sent.isEmpty());
            int at = slider.getPosition();
            long now = android.os.SystemClock.uptimeMillis();
            assertTrue(slider.onKeyDown(android.view.KeyEvent.KEYCODE_DPAD_RIGHT,
                    new android.view.KeyEvent(now, now, android.view.KeyEvent.ACTION_DOWN, android.view.KeyEvent.KEYCODE_DPAD_RIGHT, 0)));
            assertEquals(at + 1, slider.getPosition());
            ShadowLooper.idleMainLooper(5, TimeUnit.SECONDS);
            assertEquals(1, sent.size());
            assertTrue("sent " + sent.get(0), sent.get(0) != 40000);
            menu.sheet().dismiss();
        }
    }

    /** Only a bitrate the player set can be kept; the tile then says what it did and leaves the focus where it is. */
    @Test
    public void aBitrateThePlayerSetCanBeKeptForTheNextStreams() {
        try (var controller = Robolectric.buildActivity(Activity.class).setup().visible()) {
            CharSequence[] text = new CharSequence[1];
            int[] kept = new int[1];
            StreamMenu menu = open(controller.get(), o -> {
                o.bitrateKbps = 40000;
                o.bitrateChange = kbps -> kbps;
                o.startBitrateText = () -> text[0];
                o.startBitrateKeep = () -> {
                    kept[0]++;
                    text[0] = "The next stream starts with 30 Mbps";
                };
            });
            menu.select(ControlCenterModel.PICTURE);
            View tile = menu.startBitrateTile();
            assertEquals("nothing set yet", View.GONE, tile.getVisibility());
            text[0] = "Start with this bitrate from now on";
            menu.showStartBitrate();
            assertEquals(View.VISIBLE, tile.getVisibility());
            assertEquals(text[0], menu.startBitrateTile().getText().toString());
            menu.startBitrateTile().requestFocusFromTouch();
            assertTrue(menu.startBitrateTile().hasFocus());
            menu.startBitrateTile().performClick();
            assertEquals(1, kept[0]);
            assertEquals("The next stream starts with 30 Mbps", menu.startBitrateTile().getText().toString());
            assertTrue(menu.startBitrateTile().hasFocus());
            // Automatic bitrate is on again: the tile goes, and the focus with it to the slider.
            text[0] = null;
            menu.refresh();
            assertEquals(View.GONE, tile.getVisibility());
            assertTrue(menu.bitrateSlider().hasFocus());
            menu.sheet().dismiss();
        }
    }

    /** A busy stream sends nothing: the slider goes back to the rate still applied, not the one it was moved to. */
    @Test
    public void aRateNotSentSnapsTheSliderBack() {
        try (var controller = Robolectric.buildActivity(Activity.class).setup().visible()) {
            StreamMenu menu = open(controller.get(), o -> {
                o.bitrateKbps = 40000;
                o.bitrateChange = kbps -> 40000;
            });
            menu.reveal(BITRATE);
            StepSlider slider = menu.bitrateSlider();
            int at = slider.getPosition();
            long now = android.os.SystemClock.uptimeMillis();
            slider.onKeyDown(android.view.KeyEvent.KEYCODE_DPAD_RIGHT,
                    new android.view.KeyEvent(now, now, android.view.KeyEvent.ACTION_DOWN, android.view.KeyEvent.KEYCODE_DPAD_RIGHT, 0));
            assertEquals(at + 1, slider.getPosition());
            ShadowLooper.idleMainLooper(5, TimeUnit.SECONDS);
            assertEquals(at, slider.getPosition());
            assertEquals(BitrateSlider.progress(40000), slider.getPosition());
            menu.sheet().dismiss();
        }
    }

    @Test
    public void theSliderEndsAtTheMobileDataLimitAndSaysSo() {
        try (var controller = Robolectric.buildActivity(Activity.class).setup().visible()) {
            StreamMenu menu = open(controller.get(), o -> {
                o.bitrateKbps = 4000;
                o.bitrateLimitKbps = 5000;
                o.bitrateChange = kbps -> kbps;
            });
            menu.reveal(BITRATE);
            assertEquals(5000, BitrateSlider.kbps(menu.bitrateSlider().getMax()));
            String said = controller.get().getString(R.string.title_mobile_bitrate) + ": 5 Mbps";
            assertTrue(walk(menu.sheet().getWindow().getDecorView()).stream()
                    .anyMatch(v -> v instanceof android.widget.TextView text && said.contentEquals(text.getText())));
            menu.sheet().dismiss();
        }
    }

    @Test
    public void noBitrateCallbackNoSlider() {
        try (var controller = Robolectric.buildActivity(Activity.class).setup().visible()) {
            StreamMenu menu = open(controller.get(), o -> o.bitrateKbps = 40000);
            assertNotNull(menu.reveal(BITRATE));
            assertNull(menu.bitrateSlider());
            menu.sheet().dismiss();
        }
    }

    /** A button style's tint arrives as a transparent filter; the design's fill must survive it, the bug that made tiles empty. */
    @Test
    public void aButtonStylesTintCannotPaintAGlassControlOver() {
        try (var controller = Robolectric.buildActivity(Activity.class).setup()) {
            Activity activity = controller.get();
            activity.setTheme(R.style.StreamTheme);
            for (GlassControlDrawable.Kind kind : GlassControlDrawable.Kind.values()) {
                GlassControlDrawable drawable = new GlassControlDrawable(activity, kind, 20f);
                int fill = drawable.fillNow();
                ColorFilter tint = new PorterDuffColorFilter(Color.TRANSPARENT, PorterDuff.Mode.SRC_IN);
                drawable.setColorFilter(tint);
                assertEquals(kind.name(), fill, drawable.fillNow());
                assertNull(kind.name(), drawable.getColorFilter());
            }
        }
    }

    @Test
    public void aGlassControlShowsItsRingOnlyWhenFocused() {
        try (var controller = Robolectric.buildActivity(Activity.class).setup()) {
            Activity activity = controller.get();
            activity.setTheme(R.style.StreamTheme);
            GlassControlDrawable drawable = new GlassControlDrawable(activity, GlassControlDrawable.Kind.ROW, 20f);
            drawable.setState(new int[] {android.R.attr.state_enabled});
            assertFalse(drawable.ringShown());
            drawable.setState(new int[] {android.R.attr.state_enabled, android.R.attr.state_focused});
            assertTrue(drawable.ringShown());
            assertTrue("or the system lays a grey square over the round X", drawable.hasFocusStateSpecified());
        }
    }

    /** The menu's row says the link in a few words. */
    @Test
    public void theSummarySaysSizeLinkAndLatencyInAFewWords() {
        try (var controller = Robolectric.buildActivity(Activity.class).setup()) {
            ConnectionInfo info = new ConnectionInfo("PC", 0, 1920, 1080, 120, 40000, null, 4);
            String summary = info.summary(controller.get());
            assertTrue(summary, summary.startsWith("1920 × 1080"));
            assertTrue(summary, summary.endsWith("4 ms"));
        }
    }

    /** The footer's capsules stand side by side while their words fit; the red one takes its own line when they don't. */
    @Test @Config(qualifiers = "de-w640dp-h360dp-land-xhdpi")
    public void longWordsSendTheLastWayOutToItsOwnLine() {
        try (var controller = Robolectric.buildActivity(Activity.class).setup().visible()) {
            Activity activity = controller.get();
            int spacing = Math.round(8 * activity.getResources().getDisplayMetrics().density);
            ActionSheet.FooterBar footer = new ActionSheet.FooterBar(activity, spacing);
            ActionSheetRows.addFooterAction(activity, footer, R.drawable.ic_stream_leave, "Verbindung trennen nach langer Zeit", false, null, spacing, true, false);
            ActionSheetRows.addFooterAction(activity, footer, R.drawable.ic_stream_leave, "Sitzung beenden nach langer Zeit", false, null, spacing, true, false);
            MaterialButton red = ActionSheetRows.addFooterAction(activity, footer, R.drawable.ic_glass_power, "Spiel schliessen nach langer Zeit", true, null, spacing, true, false);
            int width = (int) (360 * activity.getResources().getDisplayMetrics().density);
            footer.measure(View.MeasureSpec.makeMeasureSpec(width, View.MeasureSpec.EXACTLY), View.MeasureSpec.makeMeasureSpec(0, View.MeasureSpec.UNSPECIFIED));
            footer.layout(0, 0, width, footer.getMeasuredHeight());
            assertTrue("red under the others", red.getTop() >= footer.getChildAt(0).getBottom());
            assertEquals("on its own line, across", footer.getMeasuredWidth() - footer.getPaddingLeft() - footer.getPaddingRight(), red.getWidth());
        }
    }
}
