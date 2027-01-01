/**
 * Tests for {@link DarkSecondScreen}, covering policy guards, a stand-in secondary display,
 * tap-to-restore, backgrounding, display removal, stream teardown, and the real blackout
 * {@link android.app.Presentation}.
 */
package com.limelight;

import static org.junit.Assert.assertEquals;
import static org.junit.Assert.assertFalse;
import static org.junit.Assert.assertNotNull;
import static org.junit.Assert.assertTrue;

import android.app.Application;
import android.content.Context;
import android.content.Intent;
import android.graphics.Color;
import android.hardware.display.DisplayManager;
import android.os.Looper;
import android.view.Display;
import android.view.View;
import android.view.Window;
import android.view.WindowManager;

import com.limelight.nvstream.http.NvApp;
import com.limelight.preferences.PreferenceConfiguration;

import org.junit.Test;
import org.junit.runner.RunWith;
import org.robolectric.Robolectric;
import org.robolectric.RobolectricTestRunner;
import org.robolectric.RuntimeEnvironment;
import org.robolectric.Shadows;
import org.robolectric.annotation.Config;
import org.robolectric.shadows.ShadowDisplayManager;

import java.util.ArrayList;
import java.util.List;

@RunWith(RobolectricTestRunner.class)
@Config(sdk = 34, application = Application.class,
        shadows = PcViewLifecycleTest.NoNativeMoonBridge.class,
        instrumentedPackages = {"com.limelight.nvstream.jni"})
public class DarkSecondScreenTest {

    private static final class FakeBlackout implements DarkSecondScreen.Blackout {
        final int id;
        boolean showing;
        int showCalls;
        int dismissCalls;
        boolean throwInvalidDisplay;
        Runnable onTap;
        Runnable onDismiss;

        FakeBlackout(int id, Runnable onTap) {
            this.id = id;
            this.onTap = onTap;
        }

        @Override
        public void show() {
            showCalls++;
            if (throwInvalidDisplay) {
                throw new WindowManager.InvalidDisplayException("stand-in display gone");
            }
            showing = true;
        }

        @Override
        public void dismiss() {
            dismissCalls++;
            boolean wasShowing = showing;
            showing = false;
            if (wasShowing && onDismiss != null) {
                onDismiss.run();
            }
        }

        @Override
        public void setOnDismissListener(Runnable listener) {
            this.onDismiss = listener;
        }

        @Override
        public int displayId() {
            return id;
        }

        void tap() {
            onTap.run();
        }
    }

    private static Game newGame(Intent intent, boolean darkenEnabled, boolean dualScreen) {
        Game game = Robolectric.buildActivity(Game.class, intent).get();
        PreferenceConfiguration prefs = new PreferenceConfiguration();
        prefs.darkenSecondScreen = darkenEnabled;
        prefs.dualScreen = dualScreen;
        game.prefConfig = prefs;
        game.app = new NvApp("Game", 73, false);
        game.connected = true;
        game.foreground = true;
        return game;
    }

    private static int attach(int type, int flags) {
        int id = ShadowDisplayManager.addDisplay("w1240dp-h1080dp", type);
        Display display = RuntimeEnvironment.getApplication()
                .getSystemService(DisplayManager.class).getDisplay(id);
        Shadows.shadowOf(display).setFlags(flags);
        return id;
    }

    private static DarkSecondScreen withStandIn(Game game, int secondId, List<FakeBlackout> created,
            boolean throwOnShow) {
        DisplayManager manager = game.getSystemService(DisplayManager.class);
        return new DarkSecondScreen(game,
                (ctx, mainId) -> secondId < 0 ? null : manager.getDisplay(secondId),
                (ctx, display, onTap) -> {
                    FakeBlackout blackout = new FakeBlackout(display.getDisplayId(), onTap);
                    blackout.throwInvalidDisplay = throwOnShow;
                    created.add(blackout);
                    return blackout;
                });
    }

    @Test
    public void offByDefaultDoesNotDarkenSecondDisplay() {
        int secondId = attach(1, 0);
        try {
            Game game = newGame(new Intent(), false, false);
            List<FakeBlackout> created = new ArrayList<>();
            DarkSecondScreen helper = withStandIn(game, secondId, created, false);

            helper.update();

            assertFalse(helper.isShowing());
            assertTrue(created.isEmpty());
        } finally {
            ShadowDisplayManager.removeDisplay(secondId);
        }
    }

    @Test
    public void singleScreenDoesNothing() {
        Game game = newGame(new Intent(), true, false);
        List<FakeBlackout> created = new ArrayList<>();
        DarkSecondScreen helper = withStandIn(game, -1, created, false);

        helper.update();

        assertFalse(helper.isShowing());
        assertTrue(created.isEmpty());
    }

    /** External displays (HDMI, Miracast, overlay, virtual) are never darkened; a built-in panel is (nightjar#539). */
    @Test
    public void neverDarkensExternalDisplaysButDarkensBuiltInPanelWithPresentationFlag() {
        int presentation = Display.FLAG_PRESENTATION;
        List<Integer> added = new ArrayList<>();
        try {
            for (int type = 2; type <= 5; type++) {
                added.add(attach(type, presentation));
            }
            added.add(attach(0, presentation));

            Game game = newGame(new Intent(), true, false);
            List<FakeBlackout> created = new ArrayList<>();
            DarkSecondScreen helper = new DarkSecondScreen(game, DualScreen::secondDisplay, (ctx, d, onTap) -> {
                FakeBlackout b = new FakeBlackout(d.getDisplayId(), onTap);
                created.add(b);
                return b;
            });

            helper.update();
            assertFalse("external displays must never be darkened", helper.isShowing());
            assertTrue(created.isEmpty());

            int lower = attach(1, presentation);
            added.add(lower);
            helper.update();
            assertTrue("built-in second panel should be darkened", helper.isShowing());
            assertEquals(lower, helper.activeDisplayId());
            assertEquals(1, created.size());
            assertTrue(created.get(0).showing);
            helper.release();
        } finally {
            for (int id : added) {
                ShadowDisplayManager.removeDisplay(id);
            }
        }
    }

    @Test
    public void neverRunsDuringDualScreenModeOrSecondaryOrSplitStream() {
        int secondId = attach(1, 0);
        try {
            List<FakeBlackout> created = new ArrayList<>();

            // Dual screen setting enabled.
            Game dualPref = newGame(new Intent(), true, true);
            DarkSecondScreen h1 = withStandIn(dualPref, secondId, created, false);
            h1.update();
            assertFalse(h1.isShowing());

            // Dual screen already started dynamically.
            Game dualStarted = newGame(new Intent(), true, false);
            DarkSecondScreen h2 = withStandIn(dualStarted, secondId, created, false);
            h2.update();
            assertTrue(h2.isShowing());
            dualStarted.dualScreenStarted = true;
            h2.update();
            assertFalse(h2.isShowing());

            // Secondary stream intent.
            Game secondStream = newGame(new Intent().putExtra(DualScreen.EXTRA_SECOND_SCREEN, true), true, false);
            DarkSecondScreen h3 = withStandIn(secondStream, secondId, created, false);
            h3.update();
            assertFalse(h3.isShowing());

            // Split screen side intent.
            Game splitSide = newGame(new Intent().putExtra(SplitScreen.EXTRA_SIDE, 0), true, false);
            DarkSecondScreen h4 = withStandIn(splitSide, secondId, created, false);
            h4.update();
            assertFalse(h4.isShowing());

            // Input-only stream.
            Game inputOnly = newGame(new Intent(), true, false);
            inputOnly.app = new NvApp("Input Only", 1, false);
            inputOnly.app.setSmallStreamInputOnly(true);
            DarkSecondScreen h5 = withStandIn(inputOnly, secondId, created, false);
            h5.update();
            assertFalse(h5.isShowing());
        } finally {
            ShadowDisplayManager.removeDisplay(secondId);
        }
    }

    @Test
    public void tapRestoresAndStaysRestoredUntilNextStream() {
        int secondId = attach(1, 0);
        try {
            Game game = newGame(new Intent(), true, false);
            List<FakeBlackout> created = new ArrayList<>();
            DarkSecondScreen helper = withStandIn(game, secondId, created, false);

            helper.update();
            assertTrue(helper.isShowing());
            FakeBlackout overlay = created.get(0);

            overlay.tap();

            assertFalse(helper.isShowing());
            assertTrue(helper.isDismissedByTap());
            assertFalse(overlay.showing);
            assertEquals(1, overlay.dismissCalls);

            // Returning from background or calling update again must not re-darken after tap.
            helper.update();
            assertFalse(helper.isShowing());
            assertEquals(1, created.size());
        } finally {
            ShadowDisplayManager.removeDisplay(secondId);
        }
    }

    @Test
    public void backgroundAndReturnDismissAndRestoreWhenNotTapped() {
        int secondId = attach(1, 0);
        try {
            Game game = newGame(new Intent(), true, false);
            List<FakeBlackout> created = new ArrayList<>();
            DarkSecondScreen helper = withStandIn(game, secondId, created, false);

            helper.update();
            assertTrue(helper.isShowing());

            // App moves to background.
            game.foreground = false;
            helper.dismiss();
            assertFalse(helper.isShowing());
            assertFalse(helper.isDismissedByTap());
            assertFalse(created.get(0).showing);

            // Calling update while backgrounded keeps it gone.
            helper.update();
            assertFalse(helper.isShowing());

            // Returning to foreground while stream is connected darkens again.
            game.foreground = true;
            helper.update();
            assertTrue(helper.isShowing());
            assertEquals(2, created.size());

            // Stream ends.
            game.connected = false;
            helper.release();
            assertFalse(helper.isShowing());
            assertFalse(created.get(1).showing);
        } finally {
            ShadowDisplayManager.removeDisplay(secondId);
        }
    }

    @Test
    public void displayRemovalDismissesImmediately() {
        int secondId = attach(1, 0);
        Game game = newGame(new Intent(), true, false);
        List<FakeBlackout> created = new ArrayList<>();
        DarkSecondScreen helper = withStandIn(game, secondId, created, false);

        helper.update();
        assertTrue(helper.isShowing());
        assertEquals(secondId, helper.activeDisplayId());

        ShadowDisplayManager.removeDisplay(secondId);
        Shadows.shadowOf(Looper.getMainLooper()).idle();

        assertFalse("blackout must disappear at once when the display is removed", helper.isShowing());
        assertFalse(created.get(0).showing);
        assertEquals(Display.INVALID_DISPLAY, helper.activeDisplayId());
    }

    @Test
    public void invalidDisplayOnShowIsHandledCleanly() {
        int secondId = attach(1, 0);
        try {
            Game game = newGame(new Intent(), true, false);
            List<FakeBlackout> created = new ArrayList<>();
            DarkSecondScreen helper = withStandIn(game, secondId, created, true);

            helper.update();

            assertFalse(helper.isShowing());
            assertEquals(Display.INVALID_DISPLAY, helper.activeDisplayId());
            assertEquals(1, created.get(0).showCalls);
        } finally {
            ShadowDisplayManager.removeDisplay(secondId);
        }
    }

    @Test
    public void realBlackoutPresentationIsBlackNonFocusableAndTapRestores() {
        int secondId = attach(1, Display.FLAG_PRESENTATION);
        try {
            Context app = RuntimeEnvironment.getApplication();
            Display second = app.getSystemService(DisplayManager.class).getDisplay(secondId);
            boolean[] tapped = {false};
            DarkSecondScreen.BlackoutPresentation presentation =
                    new DarkSecondScreen.BlackoutPresentation(app, second, () -> tapped[0] = true);
            presentation.show();

            Window window = presentation.getWindow();
            assertNotNull(window);
            int flags = window.getAttributes().flags;
            assertTrue("must not steal focus from the stream",
                    (flags & WindowManager.LayoutParams.FLAG_NOT_FOCUSABLE) != 0);
            assertTrue("must cover full screen",
                    (flags & WindowManager.LayoutParams.FLAG_FULLSCREEN) != 0);
            assertEquals("must not force screen awake on unused panel",
                    0, flags & WindowManager.LayoutParams.FLAG_KEEP_SCREEN_ON);
            assertEquals(0, flags & WindowManager.LayoutParams.FLAG_NOT_TOUCHABLE);

            View root = presentation.rootView();
            assertEquals(Color.BLACK,
                    ((android.graphics.drawable.ColorDrawable) root.getBackground()).getColor());
            assertEquals(app.getString(R.string.dark_second_screen_restore), root.getContentDescription());
            assertTrue(root.isClickable());

            root.performClick();
            assertTrue("tap on black screen restores it", tapped[0]);
            presentation.dismiss();
        } finally {
            ShadowDisplayManager.removeDisplay(secondId);
        }
    }
}
