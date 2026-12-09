package com.limelight.binding.input.pad;

import android.app.Application;
import android.content.Context;
import android.content.SharedPreferences;
import android.graphics.Bitmap;
import android.graphics.Canvas;
import android.view.MotionEvent;
import android.view.View;

import com.limelight.binding.input.HeldInputState;
import com.limelight.binding.input.LayoutGamepad;
import com.limelight.nvstream.http.NvApp;
import com.limelight.nvstream.input.ControllerPacket;
import com.limelight.nvstream.input.MouseButtonPacket;
import com.limelight.ui.Haptics;

import org.junit.Test;
import org.junit.runner.RunWith;
import org.robolectric.RobolectricTestRunner;
import org.robolectric.RuntimeEnvironment;
import org.robolectric.annotation.Config;
import org.robolectric.shadows.ShadowLooper;

import java.util.ArrayList;
import java.util.List;
import java.util.concurrent.TimeUnit;

import static org.junit.Assert.*;

/**
 * Tests for Nightjar #294 Touch Layout Polish:
 * dual-action button ref-counting, dual-trigger gamepad dispatch, deferred {@code SWITCH_LAYOUT}
 * on {@code ACTION_UP} with >=50ms press hold and zero stuck keys, independent touch-zone box vs
 * stick indicator opacity & Canvas drawing, per-control haptics safety, and Desktop auto-hide.
 */
@RunWith(RobolectricTestRunner.class)
@Config(sdk = 33, application = Application.class, qualifiers = "w800dp-h360dp-land-xhdpi")
public class PadDualActionAndSwitchTest extends ModernControllerHarness {

    private static final class FullSink implements HeldInputState.Sink {
        final List<String> events = new ArrayList<>();
        int buttons;
        byte lt, rt;

        @Override public void key(int vk, boolean down) {
            events.add((down ? "+K:" : "-K:") + (char) vk);
        }

        @Override public void mouse(int button, boolean down) {
            events.add((down ? "+M:" : "-M:") + button);
        }

        @Override public void gamepad(int buttons, short lx, short ly, short rx, short ry, byte lt, byte rt) {
            this.buttons = buttons;
            this.lt = lt;
            this.rt = rt;
        }
    }

    private PadCustomButtonView findCustomButton(String id) {
        for (int i = 0; i < frame.getChildCount(); i++) {
            View child = frame.getChildAt(i);
            if (child instanceof PadCustomButtonView) {
                PadCustomButtonView v = (PadCustomButtonView) child;
                if (id.equals(v.button.id)) return v;
            }
        }
        return null;
    }

    @Test public void dualActionButtonsShareKeysViaRefCountingWithoutSticking() {
        Application app = RuntimeEnvironment.getApplication();
        FullSink fullSink = new FullSink();
        PadSkin70 skin = new PadSkin70(app);
        PadHeldInputs held = new PadHeldInputs(fullSink);

        PadCustomButton b1 = PadCustomButton.key("b1", 'F', "F+E", 0.5f, 0.5f);
        b1.setSecondary(PadButtonAction.key('E'));

        PadCustomButton b2 = PadCustomButton.key("b2", 'E', "E+LMB", 0.6f, 0.5f);
        b2.setSecondary(PadButtonAction.mouse(MouseButtonPacket.BUTTON_LEFT));

        PadCustomButtonView v1 = new PadCustomButtonView(app, b1, skin, held, null, 1);
        PadCustomButtonView v2 = new PadCustomButtonView(app, b2, skin, held, null, 2);

        MotionEvent down = MotionEvent.obtain(0, 10, MotionEvent.ACTION_DOWN, 10f, 10f, 0);
        MotionEvent up = MotionEvent.obtain(0, 80, MotionEvent.ACTION_UP, 10f, 10f, 0);
        try {
            v1.onTouchEvent(down);
            assertEquals(List.of("+K:F", "+K:E"), fullSink.events);

            // Second button also holds 'E' -> ref-count becomes 2, no duplicate +K:E sent; LMB pressed.
            v2.onTouchEvent(down);
            assertEquals(List.of("+K:F", "+K:E", "+M:" + MouseButtonPacket.BUTTON_LEFT), fullSink.events);

            // Releasing first button releases 'F', but 'E' remains held because b2 still holds it.
            v1.onTouchEvent(up);
            assertEquals(List.of("+K:F", "+K:E", "+M:" + MouseButtonPacket.BUTTON_LEFT, "-K:F"), fullSink.events);
            assertTrue(held.isKeyHeld('E'));
            assertFalse(held.isKeyHeld('F'));

            // Releasing second button releases 'E' and LMB; zero held inputs remain.
            v2.onTouchEvent(up);
            assertEquals(List.of(
                    "+K:F", "+K:E", "+M:" + MouseButtonPacket.BUTTON_LEFT,
                    "-K:F", "-K:E", "-M:" + MouseButtonPacket.BUTTON_LEFT
            ), fullSink.events);
            assertFalse(held.isKeyHeld('E'));
            assertFalse(held.isMouseHeld(MouseButtonPacket.BUTTON_LEFT));
        } finally {
            down.recycle();
            up.recycle();
        }
    }

    @Test public void dualActionGamepadTriggersBothFireSimultaneouslyAndReleaseCleanly() {
        Application app = RuntimeEnvironment.getApplication();
        FullSink fullSink = new FullSink();
        int base = PadLayout.Control.values().length;
        LayoutGamepad gamepad = new LayoutGamepad(fullSink, base + PadCustomButton.MAX_CUSTOM_BUTTONS * 2);
        PadSkin70 skin = new PadSkin70(app);
        PadHeldInputs held = new PadHeldInputs(fullSink);

        PadCustomButton dualTrigger = PadCustomButton.gamepad("dt", PadCustomButton.GamepadInput.LT, "LT+RT", 0.5f, 0.5f);
        dualTrigger.setSecondary(PadButtonAction.gamepad(PadCustomButton.GamepadInput.RT));

        PadCustomButtonView view = new PadCustomButtonView(app, dualTrigger, skin, held, null, 1);
        view.setGamepad(gamepad, base, base + 1, null);

        MotionEvent down = MotionEvent.obtain(0, 10, MotionEvent.ACTION_DOWN, 10f, 10f, 0);
        MotionEvent up = MotionEvent.obtain(0, 80, MotionEvent.ACTION_UP, 10f, 10f, 0);
        try {
            view.onTouchEvent(down);
            assertEquals((byte) 0xFF, fullSink.lt);
            assertEquals((byte) 0xFF, fullSink.rt);

            view.onTouchEvent(up);
            assertEquals(0, fullSink.lt);
            assertEquals(0, fullSink.rt);
        } finally {
            down.recycle();
            up.recycle();
        }
    }

    @Test public void deferredSwitchLayoutShortTapHoldsKey50msAndReleasesBeforeSwap() {
        SharedPreferences prefsStore = RuntimeEnvironment.getApplication()
                .getSharedPreferences(ModernController.PREFS, Context.MODE_PRIVATE);

        // Create "Driving" preset that also has an Exit Car button toggling back.
        PadLayout drivingLayout = new PadLayout();
        drivingLayout.setScale(PadLayout.Control.FACE, 1.45f);
        PadCustomButton exitCar = PadCustomButton.key("car_toggle", 'F', "Exit", 0.72f, 0.45f);
        exitCar.setIcon(PadCustomButton.Icon.VEHICLE);
        exitCar.setSecondary(PadButtonAction.switchLayout("driving", true));
        drivingLayout.addCustomButton(exitCar);
        PadNamedPresets.Entry driving = PadNamedPresets.save(prefsStore, "driving", "Driving", true, drivingLayout);
        assertNotNull(driving);

        // Save base layout with Enter Car button: Primary=KEY('F'), Secondary=SWITCH_LAYOUT("driving", toggleBack=true).
        ModernController setup = controller(GAME);
        PadLayout base = new PadLayout();
        base.setScale(PadLayout.Control.FACE, 0.90f);
        PadCustomButton enterCar = PadCustomButton.key("car_toggle", 'F', "Car", 0.72f, 0.45f);
        enterCar.setIcon(PadCustomButton.Icon.VEHICLE);
        enterCar.setSecondary(PadButtonAction.switchLayout(driving.id, true));
        base.addCustomButton(enterCar);
        setup.save(base, false);
        setup.destroy();

        keys.clear();
        ModernController mc = controller(GAME);
        PadCustomButtonView btn = findCustomButton("car_toggle");
        assertNotNull("Expected car_toggle custom button view", btn);

        // Short 10ms tap: ACTION_DOWN sends +F and MUST NOT swap yet.
        MotionEvent down = MotionEvent.obtain(100, 100, MotionEvent.ACTION_DOWN, 20f, 20f, 0);
        MotionEvent shortUp = MotionEvent.obtain(100, 110, MotionEvent.ACTION_UP, 20f, 20f, 0);
        try {
            btn.onTouchEvent(down);
            assertEquals(List.of("+F"), keys);
            assertFalse("Must not switch layout on ACTION_DOWN", mc.hasTransientPreset());

            // On short ACTION_UP (10ms < 50ms), F stays held until 50ms minimum press elapses!
            btn.onTouchEvent(shortUp);
            assertEquals(List.of("+F"), keys);
            assertFalse("Short tap must wait for minimum hold before swapping", mc.hasTransientPreset());

            // Advance main looper 50ms -> F releases cleanly BEFORE swap to Driving.
            ShadowLooper.idleMainLooper(PadCustomButtonView.MIN_SWITCH_PRESS_MS, TimeUnit.MILLISECONDS);
            assertEquals(List.of("+F", "-F"), keys);
            assertTrue("Should switch to Driving preset after hold completes", mc.hasTransientPreset());
            assertEquals(driving.id, mc.activePresetId());
            assertEquals(1.45f, mc.layout().spec(PadLayout.Control.FACE).scale(), 1e-3);
        } finally {
            down.recycle();
            shortUp.recycle();
        }

        // Now press the button on Driving for 80ms (>= 50ms) -> releases & toggles back immediately on ACTION_UP!
        keys.clear();
        layout();
        PadCustomButtonView exitBtn = findCustomButton("car_toggle");
        assertNotNull(exitBtn);
        MotionEvent down2 = MotionEvent.obtain(500, 500, MotionEvent.ACTION_DOWN, 20f, 20f, 0);
        MotionEvent longUp = MotionEvent.obtain(500, 580, MotionEvent.ACTION_UP, 20f, 20f, 0);
        try {
            exitBtn.onTouchEvent(down2);
            assertEquals(List.of("+F"), keys);
            assertTrue(mc.hasTransientPreset());

            exitBtn.onTouchEvent(longUp);
            assertEquals("Paired key must release immediately on ACTION_UP", List.of("+F", "-F"), keys);
            assertTrue("Layout swap must be posted out of onTouchEvent to avoid ViewGroup touch-target mutation",
                    mc.hasTransientPreset());
            ShadowLooper.idleMainLooper();
            assertFalse("Second press with toggleBack=true must restore base layout", mc.hasTransientPreset());
            assertEquals(0.90f, mc.layout().spec(PadLayout.Control.FACE).scale(), 1e-3);
        } finally {
            down2.recycle();
            longUp.recycle();
        }
        mc.destroy();
    }

    @Test public void canceledSwitchLayoutTouchReleasesKeyWithoutSwitching() {
        SharedPreferences prefsStore = RuntimeEnvironment.getApplication()
                .getSharedPreferences(ModernController.PREFS, Context.MODE_PRIVATE);
        PadNamedPresets.Entry driving = PadNamedPresets.create(prefsStore, "Driving", true, new PadLayout());
        assertNotNull(driving);

        ModernController setup = controller(GAME);
        PadLayout base = new PadLayout();
        PadCustomButton enterCar = PadCustomButton.key("car_cancel", 'F', "Car", 0.72f, 0.45f);
        enterCar.setSecondary(PadButtonAction.switchLayout(driving.id, true));
        base.addCustomButton(enterCar);
        setup.save(base, false);
        setup.destroy();

        keys.clear();
        ModernController mc = controller(GAME);
        PadCustomButtonView btn = findCustomButton("car_cancel");
        assertNotNull(btn);

        MotionEvent down = MotionEvent.obtain(100, 100, MotionEvent.ACTION_DOWN, 20f, 20f, 0);
        MotionEvent cancel = MotionEvent.obtain(100, 120, MotionEvent.ACTION_CANCEL, 20f, 20f, 0);
        try {
            btn.onTouchEvent(down);
            assertEquals(List.of("+F"), keys);
            btn.onTouchEvent(cancel);
            ShadowLooper.idleMainLooper(100, TimeUnit.MILLISECONDS);
            assertEquals(List.of("+F", "-F"), keys);
            assertFalse("Canceled touch must never switch layout", mc.hasTransientPreset());
        } finally {
            down.recycle();
            cancel.recycle();
        }
        mc.destroy();
    }

    @Test public void touchZoneIndependentOpacityAndVectorIconsDrawCleanly() {
        Application app = RuntimeEnvironment.getApplication();
        PadSkin70 skin = new PadSkin70(app);
        FullSink fullSink = new FullSink();
        PadHeldInputs held = new PadHeldInputs(fullSink);

        // Zone with hidden box (0%) and visible floating WASD stick (75%).
        PadTouchZone zone = new PadTouchZone("z_wasd", PadTouchZone.Kind.MOVE_WASD, 0f, 0.2f, 0.45f, 0.95f);
        zone.setOpacity(0);
        zone.setIndicatorOpacity(75);
        zone.autoSprint = true;
        assertEquals(0, zone.opacity);
        assertEquals(75, zone.effectiveIndicatorOpacity());

        PadTouchZoneHandler handler = new PadTouchZoneHandler(zone, held, null, 1);
        PadTouchZoneView zoneView = new PadTouchZoneView(app, zone, handler, skin);
        zoneView.measure(View.MeasureSpec.makeMeasureSpec(400, View.MeasureSpec.EXACTLY),
                View.MeasureSpec.makeMeasureSpec(400, View.MeasureSpec.EXACTLY));
        zoneView.layout(0, 0, 400, 400);

        Bitmap bmp = Bitmap.createBitmap(400, 400, Bitmap.Config.ARGB_8888);
        Canvas canvas = new Canvas(bmp);
        // Idle draw + active drag draw with sprint engaged.
        zoneView.draw(canvas);
        MotionEvent down = MotionEvent.obtain(0, 10, MotionEvent.ACTION_DOWN, 200f, 200f, 0);
        MotionEvent move = MotionEvent.obtain(0, 30, MotionEvent.ACTION_MOVE, 200f, 60f, 0);
        MotionEvent up = MotionEvent.obtain(0, 50, MotionEvent.ACTION_UP, 200f, 60f, 0);
        try {
            zoneView.onTouchEvent(down);
            zoneView.onTouchEvent(move);
            zoneView.draw(canvas);
            zoneView.onTouchEvent(up);
        } finally {
            down.recycle();
            move.recycle();
        }

        // Draw every PadCustomButton.Icon variant cleanly on Canvas without throwing.
        for (PadCustomButton.Icon icon : PadCustomButton.Icon.values()) {
            PadCustomButton b = PadCustomButton.key("i_" + icon.name(), 'F', icon.name(), 0.5f, 0.5f);
            b.setIcon(icon);
            PadCustomButtonView bv = new PadCustomButtonView(app, b, skin, held, null, 1);
            bv.measure(View.MeasureSpec.makeMeasureSpec(120, View.MeasureSpec.EXACTLY),
                    View.MeasureSpec.makeMeasureSpec(120, View.MeasureSpec.EXACTLY));
            bv.layout(0, 0, 120, 120);
            bv.draw(canvas);
        }
        bmp.recycle();
    }

    @Test public void desktopAutoHideVisibilityAndAppDetection() {
        // Desktop sessions detected cleanly.
        assertTrue(PadVisibility.isDesktopAppName("Desktop"));
        assertTrue(PadVisibility.isDesktopAppName("Desktop 1"));
        assertTrue(PadVisibility.isDesktopAppName("Desktop (Virtual Display)"));
        assertTrue(PadVisibility.isDesktopAppName("Windows Desktop"));
        assertTrue(PadVisibility.isDesktopAppName("Remote Desktop"));
        assertTrue(PadVisibility.isDesktopAppName("Virtual Display"));
        assertTrue(PadVisibility.isDesktopAppName("Virtual Desktop"));
        assertTrue(PadVisibility.isDesktopAppName("mstsc.exe"));

        // Actual games (including ones containing "Desktop") must NOT be misclassified.
        assertFalse(PadVisibility.isDesktopAppName(null));
        assertFalse(PadVisibility.isDesktopAppName(""));
        assertFalse(PadVisibility.isDesktopAppName("Cyberpunk 2077"));
        assertFalse(PadVisibility.isDesktopAppName("Desktop Dungeons"));
        assertFalse(PadVisibility.isDesktopAppName("Desktop Goose"));
        assertFalse(PadVisibility.isDesktopAppName("Steam Big Picture"));

        NvApp desktopApp = new NvApp("Desktop", 1, false);
        assertTrue(PadVisibility.isDesktopSession(desktopApp));

        // Store-backed game is never treated as a Desktop session even if named Desktop.
        NvApp storeApp = new NvApp("Desktop", 2, false);
        storeApp.setStoreEntry("steam", "12345");
        assertFalse(PadVisibility.isDesktopSession(storeApp));

        // Visibility matrix with autoHideDesktop.
        assertTrue(PadVisibility.shouldShow(true, false, false, true, false, false, true));
        assertFalse(PadVisibility.shouldShow(true, false, false, true, false, true, true));
        assertTrue(PadVisibility.shouldShow(true, false, false, true, false, true, false));

        // Preference stored in osc_modern defaults to false and persists cleanly.
        Context app = RuntimeEnvironment.getApplication();
        assertFalse(ModernController.isAutoHideDesktop(app));
        ModernController.setAutoHideDesktop(app, true);
        assertTrue(ModernController.isAutoHideDesktop(app));
    }

    @Test public void hapticsPerformStyleHandlesAllModesSafely() {
        View view = new View(RuntimeEnvironment.getApplication());
        view.setHapticFeedbackEnabled(true);
        // OFF must never trigger feedback or throw.
        Haptics.performStyle(view, PadHapticStyle.OFF);
        // All other modes with both auto (0) and explicit strengths run cleanly.
        for (PadHapticStyle.Mode mode : PadHapticStyle.Mode.values()) {
            Haptics.performStyle(view, PadHapticStyle.of(mode, 0));
            Haptics.performStyle(view, PadHapticStyle.of(mode, 75));
        }
        assertEquals(PadHapticStyle.INHERIT, PadHapticStyle.parse(null));
        assertEquals(PadHapticStyle.of(PadHapticStyle.Mode.HEAVY, 90), PadHapticStyle.parse("heavy:90"));
        assertEquals("heavy:90", PadHapticStyle.of(PadHapticStyle.Mode.HEAVY, 90).format());
        assertEquals("off", PadHapticStyle.OFF.format());
    }
}
