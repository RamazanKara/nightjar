/**
 * Unit tests for {@link ControllerStudioCardView} WCAG contrast across Night/Day/High Contrast
 * themes, canonical controller preference keys, and localized TalkBack summaries.
 */
package com.limelight.ui;

import android.content.Context;
import android.content.SharedPreferences;
import android.content.res.Configuration;
import android.preference.PreferenceManager;

import androidx.core.graphics.ColorUtils;

import com.limelight.R;

import org.junit.Test;
import org.junit.runner.RunWith;
import org.robolectric.RobolectricTestRunner;
import org.robolectric.RuntimeEnvironment;
import org.robolectric.annotation.Config;

import java.util.Locale;

import static org.junit.Assert.assertEquals;
import static org.junit.Assert.assertTrue;

@RunWith(RobolectricTestRunner.class)
@Config(sdk = 34)
public class ControllerStudioCardViewTest {
    @Test
    public void primaryButtonInkMeetsWcagContrastAcrossNightDayAndHighContrast() {
        int nightMoon = 0xFFF0B866;
        int dayMoonInk = 0xFF7A5010;
        int highContrastYellow = 0xFFFFD60A;

        int nightInk = ControllerStudioCardView.resolvePrimaryButtonInk(0xFF111318, nightMoon);
        assertTrue(ColorUtils.calculateContrast(nightInk, nightMoon) >= 4.5);

        int dayInk = ControllerStudioCardView.resolvePrimaryButtonInk(0xFFFFFFFF, dayMoonInk);
        assertEquals(0xFFFFFFFF, dayInk);
        assertTrue(ColorUtils.calculateContrast(dayInk, dayMoonInk) >= 4.5);

        // Even if a theme supplied low-contrast dark ink over dark bronze, fallback lifts to white.
        int fallbackDayInk = ControllerStudioCardView.resolvePrimaryButtonInk(0xFF111318, dayMoonInk);
        assertEquals(0xFFFFFFFF, fallbackDayInk);
        assertTrue(ColorUtils.calculateContrast(fallbackDayInk, dayMoonInk) >= 4.5);

        int hcInk = ControllerStudioCardView.resolvePrimaryButtonInk(0xFF000000, highContrastYellow);
        assertTrue(ColorUtils.calculateContrast(hcInk, highContrastYellow) >= 4.5);
    }

    @Test
    public void syncFromPreferencesReadsCanonicalKeysAndFormatsLocalizedSummary() {
        Context base = RuntimeEnvironment.getApplication();
        Configuration cfg = new Configuration(base.getResources().getConfiguration());
        cfg.setLocale(Locale.GERMAN);
        Context deContext = base.createConfigurationContext(cfg);
        deContext.setTheme(R.style.AppTheme);

        SharedPreferences prefs = PreferenceManager.getDefaultSharedPreferences(base);
        prefs.edit().clear().commit();

        ControllerStudioCardView freshCard = new ControllerStudioCardView(deContext);
        freshCard.syncFromPreferences(prefs);
        assertTrue("motion sensors default to enabled on Android 13+", freshCard.motionEnabled());

        prefs.edit()
                .putInt(ControllerStudioCardView.PREF_STICK_DZ, -10)
                .putInt(ControllerStudioCardView.PREF_STICK_OUTER_DZ, 20)
                .putInt(ControllerStudioCardView.PREF_TRIGGER_DZ, 5)
                .putBoolean(ControllerStudioCardView.PREF_SWAP_FACE, true)
                .putBoolean(ControllerStudioCardView.PREF_MOTION, false)
                .putBoolean(ControllerStudioCardView.PREF_TOUCHPAD_MOUSE, true)
                .commit();

        ControllerStudioCardView card = new ControllerStudioCardView(deContext);
        card.syncFromPreferences(prefs);

        assertEquals(-10, card.stickDeadzonePercent());
        assertEquals(20, card.stickOuterDeadzonePercent());
        assertEquals(5, card.triggerDeadzonePercent());
        assertTrue(card.facesSwapped());
        assertEquals(0f, ControllerStudioCardView.stickOutput(0.005f, -10), 1e-4f);
        assertTrue(ControllerStudioCardView.stickOutput(0.10f, -10) > 0.18f);
        assertEquals(0f, ControllerStudioCardView.stickOutput(0.10f, 10), 1e-4f);
        assertEquals(0.25f, ControllerStudioCardView.stickOutput(0.25f, 10), 1e-4f);
        assertEquals(0.5f, ControllerStudioCardView.stickOutput(0.45f, 10, 20), 1e-4f);
        assertEquals(1.0f, ControllerStudioCardView.stickOutput(0.80f, 10, 20), 1e-4f);
        // German puts a space that doesn't break between the number and the sign.
        String desc = withoutPercentSpace(String.valueOf(card.getContentDescription()));
        assertTrue("expected German TalkBack summary with outer dead zone, got: " + desc,
                desc.contains("Controller-Studio") && desc.contains("B A Y X")
                        && desc.contains("-10%") && desc.contains("5%")
                        && desc.contains("20%")
                        && desc.contains(deContext.getString(R.string.title_seekbar_stick_outer_deadzone)));
        String readout = withoutPercentSpace(card.deadzoneReadout());
        assertTrue("expected header readout with outer dead zone, got: " + readout,
                readout.contains("-10%") && readout.contains("20%") && readout.contains("5%"));
        String freshReadout = withoutPercentSpace(freshCard.deadzoneReadout());
        assertTrue("default 0% outer dead zone keeps compact readout, got: " + freshReadout,
                freshReadout.contains("7%") && freshReadout.contains("2%") && !freshReadout.contains("Außen"));
        assertTrue("worst-case inner dead zone ring (20%) must stay strictly inside outer ring (50%)",
                ControllerStudioCardView.stickRingShare(0.20f) < ControllerStudioCardView.stickRingShare(0.50f));
    }

    private static String withoutPercentSpace(String text) {
        return text.replaceAll("[ \\u00a0\\u202f]%", "%");
    }

    @Test
    public void accentInkMeetsContrastFloorAcrossThemesAndHighContrast() {
        int nightSurface = 0xFF171B24;
        int daySurface = 0xFFF7F7FA;
        int oledSurface = 0xFF000000;
        int rubyInk = 0xFFFF7596;
        int hcYellow = 0xFFFFD60A;

        int nightAccent = ControllerStudioCardView.resolveAccentInk(rubyInk, nightSurface, 0xFFF5F7FA, false);
        assertTrue(ColorUtils.calculateContrast(nightAccent, nightSurface) >= 4.5);

        // Low-contrast bright ruby on light Day surface must fall back to accessible high-contrast ink.
        int dayAccent = ControllerStudioCardView.resolveAccentInk(rubyInk, daySurface, 0xFF111318, false);
        assertTrue(ColorUtils.calculateContrast(dayAccent, daySurface) >= 4.5);

        int hcAccent = ControllerStudioCardView.resolveAccentInk(hcYellow, oledSurface, 0xFFFFFFFF, true);
        assertTrue(ColorUtils.calculateContrast(hcAccent, oledSurface) >= 7.0);
    }

    /** The chosen part and strength stand out by their edge: the fills of a chosen and another tile are nearly the same. */
    @Test
    public void theChosenTilesEdgeStandsOutInEveryTheme() {
        SharedPreferences prefs = PreferenceManager.getDefaultSharedPreferences(RuntimeEnvironment.getApplication());
        try {
            for (boolean high : new boolean[] {false, true}) {
                prefs.edit().putBoolean(AppTheme.HIGH_CONTRAST, high).commit();
                for (int night : new int[] {Configuration.UI_MODE_NIGHT_NO, Configuration.UI_MODE_NIGHT_YES}) {
                    Configuration cfg = new Configuration();
                    cfg.uiMode = night;
                    Context context = new android.view.ContextThemeWrapper(RuntimeEnvironment.getApplication().createConfigurationContext(cfg), R.style.AppTheme);
                    if (high) context.getTheme().applyStyle(R.style.ThemeOverlay_Nightjar_HighContrast, true);
                    PartTile tile = new PartTile(context);
                    int card = new StudioInk(tile).card | 0xFF000000;
                    for (int fill : new int[] {R.attr.glassSelectedFill, R.attr.glassControlFill}) {
                        int behind = ColorUtils.compositeColors(com.google.android.material.color.MaterialColors.getColor(context, fill, 0), card);
                        double contrast = ColorUtils.calculateContrast(tile.edgeColor(), behind);
                        assertTrue("high contrast " + high + ", mode " + night + ": " + contrast, contrast >= 3);
                    }
                }
            }
        } finally {
            prefs.edit().clear().commit();
        }
    }

    @Test
    public void cardHeightScalesWithLargeFontWithoutClipping() {
        Context base = RuntimeEnvironment.getApplication();
        base.setTheme(R.style.AppTheme);
        ControllerStudioCardView normal = new ControllerStudioCardView(base);
        int widthSpec = android.view.View.MeasureSpec.makeMeasureSpec(1080, android.view.View.MeasureSpec.EXACTLY);
        int unspec = android.view.View.MeasureSpec.makeMeasureSpec(0, android.view.View.MeasureSpec.UNSPECIFIED);
        normal.measure(widthSpec, unspec);

        Configuration largeCfg = new Configuration(base.getResources().getConfiguration());
        largeCfg.fontScale = 2.0f;
        Context largeCtx = base.createConfigurationContext(largeCfg);
        largeCtx.setTheme(R.style.AppTheme);
        ControllerStudioCardView large = new ControllerStudioCardView(largeCtx);
        large.measure(widthSpec, unspec);

        assertTrue("2.0x font scale should grow Controller Studio height",
                large.getMeasuredHeight() > normal.getMeasuredHeight());
    }

    @Test
    public void curveScrubDrivesLiveStickPreviewAndRumblePillTriggersPulse() {
        try (var activityController = org.robolectric.Robolectric.buildActivity(android.app.Activity.class).setup().visible()) {
            android.app.Activity activity = activityController.get();
            activity.setTheme(R.style.AppTheme);
            ControllerStudioCardView card = new ControllerStudioCardView(activity);
            activity.setContentView(card);
            int width = Math.round(720 * activity.getResources().getDisplayMetrics().density);
            card.measure(android.view.View.MeasureSpec.makeMeasureSpec(width, android.view.View.MeasureSpec.EXACTLY),
                    android.view.View.MeasureSpec.makeMeasureSpec(0, android.view.View.MeasureSpec.UNSPECIFIED));
            card.layout(0, 0, width, card.getMeasuredHeight());
            android.graphics.Bitmap bmp = android.graphics.Bitmap.createBitmap(
                    width, card.getHeight(), android.graphics.Bitmap.Config.ARGB_8888);
            try {
                card.draw(new android.graphics.Canvas(bmp));
                android.graphics.RectF plotRect = org.robolectric.util.ReflectionHelpers.getField(card, "plotRect");
                assertTrue("response curve plot should have measurable bounds", plotRect.width() > 40 && plotRect.height() > 24);
                ControllerStudioInput input = org.robolectric.util.ReflectionHelpers.getField(card, "input");

                // Scrub halfway across the response curve plot -> drives live stick output.
                float sx = plotRect.left + plotRect.width() * 0.65f;
                float sy = plotRect.centerY();
                android.view.MotionEvent down = android.view.MotionEvent.obtain(1, 2, android.view.MotionEvent.ACTION_DOWN, sx, sy, 0);
                assertTrue(card.dispatchTouchEvent(down));
                down.recycle();
                assertTrue("scrubbing response curve must deflect live stick output", input.output.lx > 15000);
                assertTrue("stick travel matches curve scrub position", input.stickTravel > 0.60f);

                android.view.MotionEvent up = android.view.MotionEvent.obtain(1, 3, android.view.MotionEvent.ACTION_UP, sx, sy, 0);
                assertTrue(card.dispatchTouchEvent(up));
                up.recycle();
                assertEquals("releasing curve scrub resets live output immediately", 0, input.output.lx);

                // Tapping the accessible Rumble Test button triggers the live rumble pulse.
                android.graphics.RectF rumbleRect = org.robolectric.util.ReflectionHelpers.getField(card, "rumblePillRect");
                assertTrue("rumble test button should be laid out", !rumbleRect.isEmpty());
                assertTrue(!card.isRumblePreviewActive());
                android.view.MotionEvent rDown = android.view.MotionEvent.obtain(
                        10, 10, android.view.MotionEvent.ACTION_DOWN, rumbleRect.centerX(), rumbleRect.centerY(), 0);
                android.view.MotionEvent rUp = android.view.MotionEvent.obtain(
                        10, 20, android.view.MotionEvent.ACTION_UP, rumbleRect.centerX(), rumbleRect.centerY(), 0);
                assertTrue(card.dispatchTouchEvent(rDown));
                assertTrue(card.dispatchTouchEvent(rUp));
                rDown.recycle();
                rUp.recycle();
                org.robolectric.shadows.ShadowLooper.idleMainLooper();
                assertTrue("tapping Rumble Test button activates live visual rumble pulse", card.isRumblePreviewActive());
                card.draw(new android.graphics.Canvas(bmp));
                card.clearInput();
                assertTrue(!card.isRumblePreviewActive());
            } finally {
                bmp.recycle();
            }
        }
    }

    @Test
    public void heldDriftingStickDoesNotSpinIdleRepaintsAfterTrailExpires() {
        Context base = RuntimeEnvironment.getApplication();
        base.setTheme(R.style.AppTheme);
        ControllerStudioCardView card = new ControllerStudioCardView(base);
        // Simulate a slightly drifting / held-still left stick outside 0.05 radius.
        card.showUsb(0, 0.12f, 0f, 0f, 0f, 0f, 0f);

        // First tick pushes one sample and animates while settling & fading trail.
        boolean first = org.robolectric.util.ReflectionHelpers.callInstanceMethod(
                card, "stepAnimations",
                org.robolectric.util.ReflectionHelpers.ClassParameter.from(long.class, 1000L),
                org.robolectric.util.ReflectionHelpers.ClassParameter.from(boolean.class, false));
        assertTrue(first);

        // Settle visual puck by stepping a few frames, then advance past TRAIL_DURATION_MS (280 ms).
        for (long t = 1016L; t <= 1240L; t += 16L) {
            org.robolectric.util.ReflectionHelpers.callInstanceMethod(
                    card, "stepAnimations",
                    org.robolectric.util.ReflectionHelpers.ClassParameter.from(long.class, t),
                    org.robolectric.util.ReflectionHelpers.ClassParameter.from(boolean.class, false));
        }
        boolean afterExpiry = org.robolectric.util.ReflectionHelpers.callInstanceMethod(
                card, "stepAnimations",
                org.robolectric.util.ReflectionHelpers.ClassParameter.from(long.class, 1600L),
                org.robolectric.util.ReflectionHelpers.ClassParameter.from(boolean.class, false));
        boolean stillIdle = org.robolectric.util.ReflectionHelpers.callInstanceMethod(
                card, "stepAnimations",
                org.robolectric.util.ReflectionHelpers.ClassParameter.from(long.class, 1650L),
                org.robolectric.util.ReflectionHelpers.ClassParameter.from(boolean.class, false));
        assertTrue("Stationary drifting stick must stop animating after trail expires", !afterExpiry);
        assertTrue("Subsequent frames while stick stays still must stay idle", !stillIdle);
    }

    @Test
    public void rumbleTestIsAccessible48dpButtonTriggersHardwareRumbleStopsOnBlurAndLabelsUnsupported() {
        Context base = RuntimeEnvironment.getApplication();
        base.setTheme(R.style.AppTheme);
        ControllerStudioCardView card = new ControllerStudioCardView(base);
        int width = Math.round(720 * base.getResources().getDisplayMetrics().density);
        card.measure(android.view.View.MeasureSpec.makeMeasureSpec(width, android.view.View.MeasureSpec.EXACTLY),
                android.view.View.MeasureSpec.makeMeasureSpec(0, android.view.View.MeasureSpec.UNSPECIFIED));
        card.layout(0, 0, width, card.getMeasuredHeight());

        com.google.android.material.button.MaterialButton btn = card.rumbleButton();
        assertEquals(R.id.controller_studio_rumble_test, btn.getId());
        assertTrue("Rumble Test must be focusable for D-pad/keyboard", btn.isFocusable());
        assertTrue("Rumble Test must be clickable", btn.isClickable());
        int minTouch = base.getResources().getDimensionPixelSize(R.dimen.nj_size_touch_min);
        assertTrue("Rumble Test minHeight >= 48dp", btn.getMinimumHeight() >= minTouch);
        assertTrue("Rumble Test laid-out height >= 48dp", btn.getHeight() >= minTouch);

        // Register a mock physical controller InputDevice via Robolectric.
        android.view.InputDevice pad = org.robolectric.shadows.ShadowInputDevice.makeInputDeviceNamed("Test gamepad");
        org.robolectric.util.ReflectionHelpers.setField(pad, "mId", 42);
        org.robolectric.util.ReflectionHelpers.setField(pad, "mIsExternal", true);
        org.robolectric.util.ReflectionHelpers.setField(pad, "mSources",
                android.view.InputDevice.SOURCE_GAMEPAD | android.view.InputDevice.SOURCE_JOYSTICK);
        card.setRumbleDevice(pad);

        int[] vibrateCalls = {0};
        long[] lastDuration = {0L};
        int[] stopCalls = {0};
        boolean[] supported = {true};
        card.setRumbleBackendForTest(new ControllerStudioCardView.RumbleBackend() {
            @Override public boolean supportsRumble(android.view.InputDevice device) {
                return device != null && supported[0];
            }
            @Override public boolean vibrate(android.view.InputDevice device, long durationMs,
                                             com.limelight.binding.input.RumblePolicy.Feel feel) {
                if (device == null || !supported[0]) return false;
                vibrateCalls[0]++;
                lastDuration[0] = durationMs;
                return true;
            }
            @Override public void stop() {
                stopCalls[0]++;
            }
        });

        assertEquals(base.getString(R.string.controller_studio_rumble_test), btn.getText().toString());
        btn.performClick();
        assertEquals(1, vibrateCalls[0]);
        assertEquals(ControllerStudioCardView.HARDWARE_RUMBLE_MS, lastDuration[0]);
        assertTrue(card.isHardwareRumbleActive());
        assertTrue(card.isRumblePreviewActive());

        // Window blur stops hardware rumble immediately.
        card.onWindowFocusChanged(false);
        assertTrue(!card.isHardwareRumbleActive());
        assertEquals(1, stopCalls[0]);

        // Disconnect stops hardware rumble immediately too.
        btn.performClick();
        assertTrue(card.isHardwareRumbleActive());
        card.deviceRemoved(42);
        assertTrue(!card.isHardwareRumbleActive());
        assertEquals(2, stopCalls[0]);

        // Unsupported controller gets clear visual-only label and TalkBack copy while visual wave still runs.
        supported[0] = false;
        card.setRumbleDevice(pad);
        assertEquals(base.getString(R.string.controller_studio_rumble_visual_only), btn.getText().toString());
        assertEquals(base.getString(R.string.controller_studio_rumble_unsupported_a11y),
                String.valueOf(btn.getContentDescription()));
        btn.performClick();
        assertEquals("Unsupported controller must not fire hardware vibration", 2, vibrateCalls[0]);
        assertTrue("Visual rumble wave still runs for unsupported controller", card.isRumblePreviewActive());
    }

    /** The vibration test once played the controller's own level, whatever Vibration was set to. */
    @Test
    public void rumbleTestPlaysTheChosenVibrationStrength() {
        Context base = RuntimeEnvironment.getApplication();
        base.setTheme(R.style.AppTheme);
        android.content.SharedPreferences prefs = android.preference.PreferenceManager.getDefaultSharedPreferences(base);
        android.view.InputDevice pad = org.robolectric.shadows.ShadowInputDevice.makeInputDeviceNamed("Test gamepad");
        org.robolectric.util.ReflectionHelpers.setField(pad, "mId", 43);
        java.util.List<com.limelight.binding.input.RumblePolicy.Feel> played = new java.util.ArrayList<>();
        ControllerStudioCardView.RumbleBackend motors = new ControllerStudioCardView.RumbleBackend() {
            @Override public boolean supportsRumble(android.view.InputDevice device) { return true; }
            @Override public boolean vibrate(android.view.InputDevice device, long durationMs,
                                             com.limelight.binding.input.RumblePolicy.Feel feel) {
                return played.add(feel);
            }
            @Override public void stop() { }
        };
        String[] picked = {null};
        ControllerStudioCardView settings = new ControllerStudioCardView(base), testPage = new ControllerStudioCardView(base);
        settings.showParts(ControllerPart.VIBRATION, new ControllerStudioCardView.Parts() {
            @Override public void onPart(ControllerPart part) { }
            @Override public void onTune(String key, int value, boolean done) { }
            @Override public boolean onDown() { return false; }
            @Override public void onStrength(String value) {
                picked[0] = value;
                prefs.edit().putString("list_rumble_feel", value).commit();
                settings.syncFromPreferences(prefs);
            }
        });
        try {
            for (ControllerStudioCardView card : new ControllerStudioCardView[] {settings, testPage}) {
                card.setRumbleBackendForTest(motors);
                card.setRumbleDevice(pad);
                for (com.limelight.binding.input.RumblePolicy.Feel feel : com.limelight.binding.input.RumblePolicy.Feel.values()) {
                    prefs.edit().putString("list_rumble_feel", feel.key).commit();
                    card.syncFromPreferences(prefs);
                    assertTrue(card.rumbleButton().isEnabled());
                    card.rumbleButton().performClick();
                    assertEquals(feel, played.get(played.size() - 1));
                }
            }
            // Picking a strength on the card stores it and plays it.
            for (int i = 0; i < settings.getChildCount(); i++) {
                android.view.View child = settings.getChildAt(i);
                if ("subtle".equals(child.getTag())) child.performClick();
            }
            assertEquals("subtle", picked[0]);
            assertEquals(com.limelight.binding.input.RumblePolicy.Feel.SUBTLE, played.get(played.size() - 1));

            // Off: silent in the settings, as in a stream. The test page still tries the motors and says so.
            int before = played.size();
            prefs.edit().putString("list_rumble_feel", "off").commit();
            settings.syncFromPreferences(prefs);
            settings.triggerRumblePreview();
            assertTrue(!settings.rumbleButton().isEnabled());
            assertEquals(before, played.size());
            testPage.syncFromPreferences(prefs);
            testPage.triggerRumblePreview();
            assertEquals(before + 1, played.size());
        } finally {
            prefs.edit().clear().commit();
        }
    }

    @Test
    @org.robolectric.annotation.GraphicsMode(org.robolectric.annotation.GraphicsMode.Mode.NATIVE)
    public void germanLargeFontNarrowCardWrapsCaptionToTwoLinesWithoutEllipsis() {
        Context base = RuntimeEnvironment.getApplication();
        Configuration cfg = new Configuration(base.getResources().getConfiguration());
        cfg.setLocale(Locale.GERMAN);
        cfg.fontScale = 2.0f;
        Context deLarge = base.createConfigurationContext(cfg);
        deLarge.setTheme(R.style.AppTheme);

        ControllerStudioCardView card = new ControllerStudioCardView(deLarge);
        int width = Math.round(411 * deLarge.getResources().getDisplayMetrics().density);
        card.measure(android.view.View.MeasureSpec.makeMeasureSpec(width, android.view.View.MeasureSpec.EXACTLY),
                android.view.View.MeasureSpec.makeMeasureSpec(0, android.view.View.MeasureSpec.UNSPECIFIED));
        card.layout(0, 0, width, card.getMeasuredHeight());
        android.graphics.Bitmap bmp = android.graphics.Bitmap.createBitmap(
                width, card.getHeight(), android.graphics.Bitmap.Config.ARGB_8888);
        try {
            android.graphics.Canvas canvas = new android.graphics.Canvas(bmp);
            card.draw(canvas);
            android.text.StaticLayout first = org.robolectric.util.ReflectionHelpers.getField(card, "captionLayout");
            assertTrue("Expected cached 2-line StaticLayout for German 2.0x caption",
                    first != null && first.getLineCount() == 2);
            assertEquals("German heading must not be ellipsized on narrow 2.0x screen",
                    0, first.getEllipsisCount(first.getLineCount() - 1));
            card.draw(canvas);
            android.text.StaticLayout second = org.robolectric.util.ReflectionHelpers.getField(card, "captionLayout");
            assertTrue("Repeated onDraw must reuse cached caption StaticLayout", first == second);
        } finally {
            bmp.recycle();
        }
    }
}
