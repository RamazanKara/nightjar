package com.limelight.ui;

import android.app.Activity;
import android.app.Application;
import android.graphics.RectF;
import android.view.Gravity;
import android.view.View;
import android.view.ViewGroup;
import android.widget.FrameLayout;

import com.limelight.R;
import com.limelight.nvstream.http.NvApp;

import org.junit.After;
import org.junit.Before;
import org.junit.Test;
import org.junit.runner.RunWith;
import org.robolectric.Robolectric;
import org.robolectric.RobolectricTestRunner;
import org.robolectric.RuntimeEnvironment;
import org.robolectric.annotation.Config;

import static com.limelight.ui.ControlCenterTest.everything;
import static com.limelight.ui.ControlCenterTest.forgetDevice;
import static com.limelight.ui.ControlCenterTest.quietDevice;
import static com.limelight.ui.StreamMenu.Item.*;
import static org.junit.Assert.*;

/**
 * The Control Center opened with the round button over the stream: every page of it stands right at the button, inside the window and
 * never over the button, which closes it again.
 */
@RunWith(RobolectricTestRunner.class)
@Config(sdk = 34, application = Application.class, qualifiers = ControlCenterLineTest.TABLET)
public class ControlCenterDropdownTest {
    private static final String[] SCREENS = {ControlCenterLineTest.TABLET, ControlCenterTest.HANDHELD, ControlCenterLineTest.PHONE,
            ControlCenterLineTest.PHONE_SMALL, ControlCenterLineTest.PHONE_SIDE, ControlCenterLineTest.PHONE_SIDE_LOW};
    /** How far across and down the window the button is: its own place at the top, the sides, the corners and the bottom. */
    private static final float[][] PLACES = {{.56f, .02f}, {0f, .2f}, {1f, .2f}, {0f, .5f}, {1f, .5f}, {0f, 1f}, {1f, 1f}, {.5f, 1f}};

    /** A stream with the button in its window, and the menu that button opened. */
    private static final class Dropped implements AutoCloseable {
        final org.robolectric.android.controller.ActivityController<Activity> controller =
                Robolectric.buildActivity(Activity.class).setup().visible();
        final Activity activity = controller.get();
        final View button = new View(activity);
        final StreamMenu menu;

        Dropped(float across, float down) throws Exception {
            activity.setTheme(R.style.StreamTheme);
            int size = Math.round(dp(FloatingStreamButton.SIZE_DP));
            ((ViewGroup) activity.getWindow().getDecorView()).addView(button, new FrameLayout.LayoutParams(size, size, Gravity.TOP | Gravity.LEFT));
            moveTo(across, down);
            StreamMenu.Options state = everything(NvApp.Role.STREAM);
            menu = new StreamMenu(activity, () -> state, item -> { });
            menu.sheet().dropFrom(button);
            menu.show();
            layOut();
        }

        float dp(float dp) {
            return dp * activity.getResources().getDisplayMetrics().density;
        }

        void moveTo(float across, float down) {
            android.util.DisplayMetrics screen = activity.getResources().getDisplayMetrics();
            int size = Math.round(dp(FloatingStreamButton.SIZE_DP));
            View decor = activity.getWindow().getDecorView();
            decor.measure(View.MeasureSpec.makeMeasureSpec(screen.widthPixels, View.MeasureSpec.EXACTLY),
                    View.MeasureSpec.makeMeasureSpec(screen.heightPixels, View.MeasureSpec.EXACTLY));
            decor.layout(0, 0, screen.widthPixels, screen.heightPixels);
            button.setTranslationX(across * (screen.widthPixels - size));
            button.setTranslationY(down * (screen.heightPixels - size));
        }

        void layOut() {
            menu.sheet().frame().requestLayout();
            ControlCenterTest.layOut(activity, menu);
        }

        RectF panel() {
            View panel = menu.sheet().panel();
            return new RectF(panel.getLeft(), panel.getTop(), panel.getRight(), panel.getBottom());
        }

        void assertAtTheButton(String where) {
            RectF panel = panel();
            View frame = menu.sheet().frame();
            assertTrue(where + "in the window: " + panel, panel.left >= 0 && panel.top >= 0
                    && panel.right <= frame.getWidth() && panel.bottom <= frame.getHeight());
            assertTrue(where + "something to see: " + panel, panel.width() > dp(200) && panel.height() > dp(100));
            float left = button.getTranslationX(), top = button.getTranslationY();
            float beside = Math.max(left - panel.right, panel.left - left - button.getWidth());
            float under = Math.max(top - panel.bottom, panel.top - top - button.getHeight());
            assertEquals(where + "right at the button and not over it: " + panel, dp(8), Math.max(beside, under), 2f);
        }

        @Override public void close() {
            if (menu.sheet().isShowing()) menu.sheet().dismiss();
            controller.close();
        }
    }

    @Before
    public void quiet() {
        quietDevice();
    }

    @After
    public void forget() {
        forgetDevice();
    }

    @Test
    public void everyPageStandsAtTheButtonWhereverThatIs() throws Exception {
        for (String screen : SCREENS) {
            RuntimeEnvironment.setQualifiers(screen);
            for (float[] place : PLACES) {
                String where = screen + " at " + place[0] + ", " + place[1] + ": ";
                try (Dropped stream = new Dropped(place[0], place[1])) {
                    assertTrue(where, stream.menu.sheet().dropsFromButton());
                    assertEquals(where, ControlCenterModel.DOCK, stream.menu.sheet().placement());
                    assertEquals(where, ControlCenterFrame.Place.CARD, stream.menu.sheet().frame().place());
                    stream.assertAtTheButton(where + "first page, ");
                    for (StreamMenu.Item item : new StreamMenu.Item[] {CLOSE, MORE, DISCONNECT, QUIT_GAME}) {
                        assertNotNull(where + item, stream.menu.row(item));
                        assertEquals(where + item, View.VISIBLE, stream.menu.row(item).getVisibility());
                    }
                    assertTrue(stream.menu.row(MORE).performClick());
                    stream.layOut();
                    assertEquals(where, ControlCenterFrame.Place.GRID, stream.menu.sheet().frame().place());
                    stream.assertAtTheButton(where + "modules, ");
                    stream.menu.openQuality(BITRATE);
                    stream.layOut();
                    assertEquals(where, ControlCenterFrame.Place.PAGE, stream.menu.sheet().frame().place());
                    stream.assertAtTheButton(where + "Picture, ");
                }
            }
        }
    }

    @Test
    public void itFollowsTheButtonAndStaysWhereItWasOnceThatIsSwitchedOff() throws Exception {
        try (Dropped stream = new Dropped(1f, .2f)) {
            stream.moveTo(0f, .3f);
            stream.layOut();
            stream.assertAtTheButton("moved, ");
            RectF before = stream.panel();
            stream.button.setVisibility(View.GONE);
            stream.layOut();
            assertEquals(before, stream.panel());
        }
    }

    @Test @Config(qualifiers = ControlCenterLineTest.PHONE)
    public void withoutTheButtonOrWithOneOutOfSightItOpensInItsUsualPlace() throws Exception {
        try (Dropped stream = new Dropped(1f, .2f)) {
            stream.menu.sheet().dismiss();
            StreamMenu usual = new StreamMenu(stream.activity, () -> everythingNow(), item -> { });
            assertFalse(usual.sheet().dropsFromButton());
            assertEquals(ControlCenterModel.SHEET, usual.sheet().placement());
            usual.sheet().dropFrom(null);
            stream.button.setVisibility(View.GONE);
            usual.sheet().dropFrom(stream.button);
            assertFalse(usual.sheet().dropsFromButton());
            assertEquals(ControlCenterFrame.Place.STACK, usual.sheet().frame().place());
        }
    }

    private static StreamMenu.Options everythingNow() {
        try {
            return everything(NvApp.Role.STREAM);
        } catch (Exception e) {
            throw new AssertionError(e);
        }
    }

    /** The same numbers as the Rust test of the bridge, at two pixels to the point. */
    @Test
    public void theSharedRuleAnswersInPixels() {
        ControlCenterModel.Dropdown menu = ControlCenterModel.dropdown(new RectF(24, 24, 2536, 1576),
                new RectF(2448, 280, 2528, 360), 816, 2f);
        assertNotNull(menu);
        assertEquals(new RectF(24, 376, 2536, 1576), menu.area);
        assertTrue(menu.leftward);
        assertFalse(menu.upward);
        assertEquals(2528 - 816, menu.left(816), .01f);
        assertEquals(376, menu.top(600), .01f);
        assertEquals("never past the window's edge", 24, menu.left(4000), .01f);
    }
}
