/** The looks' Home over the button hints: at rest no cover and no name stands under them, and a touch gives the page its foot back. */
package com.limelight.console;

import static com.limelight.nativeapi.NativeApiFixtures.game;
import static com.limelight.nativeapi.NativeApiFixtures.library;
import static com.limelight.nativeapi.NativeApiFixtures.nativeHost;
import static com.limelight.nativeapi.NativeApiFixtures.ok;
import static org.junit.Assert.assertEquals;
import static org.junit.Assert.assertFalse;
import static org.junit.Assert.assertTrue;

import android.app.Application;
import android.graphics.Rect;
import android.os.SystemClock;
import android.view.InputDevice;
import android.view.KeyEvent;
import android.view.MotionEvent;
import android.view.View;

import com.limelight.PcViewLifecycleTest;
import com.limelight.R;
import com.limelight.nativeapi.NativeApiFixtures;
import com.limelight.nvstream.http.ComputerDetails;
import com.limelight.ui.InputSource;

import org.junit.After;
import org.junit.Test;
import org.junit.runner.RunWith;
import org.robolectric.RobolectricTestRunner;
import org.robolectric.android.controller.ActivityController;
import org.robolectric.annotation.Config;
import org.robolectric.util.ReflectionHelpers;

import java.util.Collections;
import java.util.TreeMap;

@RunWith(RobolectricTestRunner.class)
@Config(sdk = 33, application = Application.class,
        shadows = {PcViewLifecycleTest.NoNativeMoonBridge.class, PluginHomeCase.NoTable.class},
        instrumentedPackages = {"com.limelight.nvstream.jni", "com.limelight.ui.PluginContext$Loader"})
public class HintRoomTest extends PluginHomeCase {
    /** An opened foldable sideways and upright, and a tablet. Upright the page is a phone's, which has no hints. */
    private static final String FOLD = "w884dp-h850dp", UPRIGHT = "w850dp-h884dp-port", TABLET = "w1280dp-h800dp";

    @After public void noKeys() {
        InputSource.remember(null);
    }

    @Test public void atRestNothingStandsUnderTheHints() throws Exception {
        StringBuilder wrong = new StringBuilder();
        for (InputSource hand : new InputSource[] {InputSource.PAD, InputSource.KEYBOARD}) for (String size : new String[] {FOLD, UPRIGHT, TABLET}) for (String look : LOOKS) {
            InputSource.remember(hand);
            try (ActivityController<HomeShellTest.Home> controller = filled(look, size)) {
                HomeShellTest.Home home = controller.get();
                stage(home).findViewById(R.id.hero_play).requestFocus();
                lay(home);
                assertEquals(size, !UPRIGHT.equals(size), home.findViewById(R.id.home_hints).isShown());
                wrong.append(underHints(home, hand + " " + size + " " + look));
            }
        }
        assertEquals("", wrong.toString());
    }

    @Test public void theHintsComeWithAKeyAndATouchGivesThePageBack() throws Exception {
        for (String size : new String[] {FOLD, TABLET}) for (String look : LOOKS) {
            try (ActivityController<HomeShellTest.Home> controller = filled(look, size)) {
                HomeShellTest.Home home = controller.get();
                String at = size + " " + look, touched = touch(home);
                assertFalse(at, home.findViewById(R.id.home_hints).isShown());
                stage(home).findViewById(R.id.hero_play).requestFocus();
                long now = SystemClock.uptimeMillis();
                // Another page had the pad first.
                InputSource.remember(InputSource.PAD);
                home.dispatchKeyEvent(new KeyEvent(now, now, KeyEvent.ACTION_DOWN, KeyEvent.KEYCODE_BUTTON_THUMBL, 0, 0, 1, 0, 0, InputDevice.SOURCE_GAMEPAD));
                lay(home);
                assertTrue(at, home.findViewById(R.id.home_hints).isShown());
                assertEquals("", underHints(home, at));
                assertEquals(at, touched, touch(home));
            }
        }
    }

    /** What the page shows once a finger was on it. */
    private static String touch(HomeShellTest.Home home) {
        long now = SystemClock.uptimeMillis();
        MotionEvent touch = MotionEvent.obtain(now, now, MotionEvent.ACTION_DOWN, 1, 1, 0);
        touch.setSource(InputDevice.SOURCE_TOUCHSCREEN);
        home.dispatchTouchEvent(touch);
        lay(home);
        return seen(home).toString();
    }

    /** A page with favourites over the library, as most have one: more than one row. */
    private ActivityController<HomeShellTest.Home> filled(String look, String size) throws Exception {
        ActivityController<HomeShellTest.Home> controller = open(look, size);
        ConsoleRig rig = new ConsoleRig(temporary.newFolder());
        try {
            String[] games = new String[14];
            for (int i = 0; i < games.length; i++) games[i] = game("tower-g" + i, i + 1, "Game " + i, null, false);
            rig.transport.reply("tower", "library", ok(library("r", games)));
            rig.transport.reply("tower", "session", ok(NativeApiFixtures.IDLE));
            for (int i = 0; i < 9; i++) rig.repository.setFavourite("tower", "Tower", "tower-g" + i, i + 1, "Game " + i, true);
            ComputerDetails pc = nativeHost("tower", "Tower", true);
            HomeModel model = HomeModel.of(rig.repository.refresh(Collections.singletonList(pc)), Collections.singleton("tower"));
            ConsoleHomeAdapter shelves = ReflectionHelpers.getField(controller.get(), "shelves");
            if (shelves != null) shelves.submit(model);
            else ReflectionHelpers.<ConsoleHomeListAdapter>getField(controller.get(), "adapter").submit(model);
        } finally {
            rig.close();
        }
        lay(controller.get());
        return controller;
    }

    /** What a player sees of the covers and names under the stage, and where, in pixels. */
    private static TreeMap<String, Integer> seen(HomeShellTest.Home home) {
        TreeMap<String, Integer> seen = new TreeMap<>();
        for (int id : new int[] {R.id.console_cover_frame, R.id.console_title}) for (View view : shown(home, all(home.findViewById(R.id.console_list), id))) {
            float alpha = 1;
            for (View at = view; at != null; at = at.getParent() instanceof View ? (View) at.getParent() : null) alpha *= at.getAlpha();
            Rect at = bounds(home, view);
            if (alpha > .1f && !isIn(stage(home), view)) seen.put((id == R.id.console_title ? "name " : "cover ") + at.toShortString(), at.bottom);
        }
        return seen;
    }

    private static String underHints(HomeShellTest.Home home, String at) {
        TreeMap<String, Integer> seen = seen(home);
        assertFalse(at + " shows its first row", seen.isEmpty());
        View hints = home.findViewById(R.id.home_hints);
        if (!hints.isShown()) return "";
        int top = bounds(home, hints).top;
        seen.values().removeIf(bottom -> bottom <= top);
        return seen.isEmpty() ? "" : at + ": " + seen.size() + " under " + top + ", " + seen.firstKey() + "\n";
    }
}
