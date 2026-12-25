/**
 * Regression & polish tests for Nightjar 8.0 Android UX surfaces: Day-mode glass contrast,
 * Control Center blur pre-draw alignment & dynamic hotkey caps, MenuRow German/2.0x value
 * preservation, in-stream sheet D-pad focus choreography, PerformanceHudDialog accessibility &
 * 48dp targets, RadialQuickWheelView High Contrast/wrapping/cutout/cancel, and Picture Position
 * live readouts.
 */
package com.limelight.ui;

import static org.junit.Assert.assertEquals;
import static org.junit.Assert.assertFalse;
import static org.junit.Assert.assertNotEquals;
import static org.junit.Assert.assertNotNull;
import static org.junit.Assert.assertTrue;

import android.app.Activity;
import android.app.Application;
import android.content.Context;
import android.graphics.Bitmap;
import android.graphics.Canvas;
import android.graphics.Color;
import android.os.SystemClock;
import android.preference.PreferenceManager;
import android.view.KeyEvent;
import android.view.MotionEvent;
import android.view.View;
import android.view.ViewGroup;
import android.widget.FrameLayout;
import android.widget.LinearLayout;
import android.widget.SeekBar;
import android.widget.TextView;

import androidx.appcompat.app.AlertDialog;
import androidx.core.content.ContextCompat;
import androidx.core.graphics.ColorUtils;
import androidx.core.view.ViewCompat;

import com.google.android.material.button.MaterialButton;
import com.google.android.material.chip.Chip;
import com.google.android.material.materialswitch.MaterialSwitch;
import com.limelight.R;
import com.limelight.binding.audio.AudioHapticsEngine;
import com.limelight.binding.audio.MicRoute;
import com.limelight.binding.input.StartRadialWheelState;
import com.limelight.binding.input.haptics.WaveformBackendRegistry;
import com.limelight.binding.video.PerformanceHudConfig;
import com.limelight.nvstream.http.NvApp;

import org.junit.After;
import org.junit.Before;
import org.junit.Test;
import org.junit.runner.RunWith;
import org.robolectric.Robolectric;
import org.robolectric.RobolectricTestRunner;
import org.robolectric.RuntimeEnvironment;
import org.robolectric.annotation.Config;
import org.robolectric.annotation.GraphicsMode;
import org.robolectric.shadows.ShadowLooper;
import org.robolectric.util.ReflectionHelpers;

import java.util.ArrayList;
import java.util.Collections;
import java.util.List;
import java.util.concurrent.TimeUnit;
import java.util.concurrent.atomic.AtomicInteger;

@RunWith(RobolectricTestRunner.class)
@Config(sdk = 34, application = Application.class, qualifiers = "w640dp-h360dp-land-xxhdpi")
@GraphicsMode(GraphicsMode.Mode.NATIVE)
public class ConsoleAndControlCenterUxPolishTest {

    @Before
    public void reset() {
        PreferenceManager.getDefaultSharedPreferences(RuntimeEnvironment.getApplication()).edit().clear().commit();
        InputSource.remember(null);
        ControlCenterSurface.signalsForTest = null;
        MenuBlurWindow.enabledForTest = null;
        GlassTier.force(RuntimeEnvironment.getApplication(), null);
    }

    @After
    public void tearDown() {
        reset();
    }

    @Test
    @Config(qualifiers = "w412dp-h915dp-port-notnight-xxhdpi")
    public void dayModeGlassControlGroupAndDangerMaintainWcagContrast() {
        try (var controller = Robolectric.buildActivity(ToolbarIconTintTest.Screen.class).setup().visible()) {
            Activity activity = controller.get();
            assertTrue("Activity is in Day mode", GlassPanelDrawable.isDay(activity));

            GlassControlDrawable group = new GlassControlDrawable(activity, GlassControlDrawable.Kind.GROUP, 16f);
            assertEquals("Day GROUP uses white fill token, never dark #111319",
                    ContextCompat.getColor(activity, R.color.nj_day_tint_group_fill), group.restFill());
            int dayText = ContextCompat.getColor(activity, R.color.nj_day_color_label);
            double groupRatio = ColorUtils.calculateContrast(dayText, group.restFill() | 0xFF000000);
            assertTrue("Day GROUP label contrast >= 4.5:1 (was " + groupRatio + ")", groupRatio >= 4.5);

            GlassControlDrawable danger = new GlassControlDrawable(activity, GlassControlDrawable.Kind.DANGER, 16f);
            assertEquals("Day DANGER uses soft rose fill token",
                    ContextCompat.getColor(activity, R.color.nj_day_color_danger_soft_fill), danger.restFill());

            MaterialButton quit = ActionSheetRows.addFooterAction(activity, new ActionSheet.FooterBar(activity, 6),
                    R.drawable.ic_stop, "Quit game", true, null, 8, true, false);
            int dangerText = quit.getCurrentTextColor();
            assertEquals("Day footer destructive action uses dark crimson ink",
                    ContextCompat.getColor(activity, R.color.nj_day_color_danger_text), dangerText);
            double dangerRatio = ColorUtils.calculateContrast(dangerText, danger.restFill() | 0xFF000000);
            assertTrue("Day DANGER contrast >= 4.5:1 (was " + dangerRatio + ")", dangerRatio >= 4.5);
        }
    }

    @Test
    public void menuRowPreservesValueWidthUnderLongGermanLabel() {
        try (var controller = Robolectric.buildActivity(Activity.class).setup().visible()) {
            Activity activity = controller.get();
            activity.setTheme(R.style.StreamTheme);
            MenuRow row = new MenuRow(activity, "Bildwiederholfrequenz und Bitrate-Steuerung", "144 FPS");
            int width = Math.round(320 * activity.getResources().getDisplayMetrics().density);
            row.measure(View.MeasureSpec.makeMeasureSpec(width, View.MeasureSpec.EXACTLY),
                    View.MeasureSpec.makeMeasureSpec(0, View.MeasureSpec.UNSPECIFIED));
            row.layout(0, 0, width, row.getMeasuredHeight());

            int touchMin = Math.round(48 * activity.getResources().getDisplayMetrics().density);
            assertTrue("MenuRow meets 48dp hit target floor", row.getMinimumHeight() >= touchMin);
            // End padding must exceed chevron + gap alone because it reserves space for "144 FPS".
            int chevronOnlyEnd = Math.round((16 + 18) * activity.getResources().getDisplayMetrics().density);
            assertTrue("MenuRow reserves end padding for value (" + row.getPaddingEnd() + " > " + chevronOnlyEnd + ")",
                    row.getPaddingEnd() > chevronOnlyEnd);

            // Drawing on a real canvas must succeed cleanly with positive label + value separation.
            Bitmap bmp = Bitmap.createBitmap(width, Math.max(1, row.getHeight()), Bitmap.Config.ARGB_8888);
            row.draw(new Canvas(bmp));
            bmp.recycle();
        }
    }

    @Test
    public void controlCenterSurfaceTracksPreDrawOnlyWhileBlurredAndCleansUpOnClose() {
        try (var controller = Robolectric.buildActivity(StreamGlassTest.Stream.class).setup().visible()) {
            Activity activity = controller.get();
            activity.setTheme(R.style.StreamTheme);
            GlassTier.force(activity, GlassTier.LIVE);
            MenuBlurWindow.enabledForTest = true;
            GlassSpec.menuWindowBlurForTest = 40f;
            ControlCenterSurfaceTest.Registry reg = new ControlCenterSurfaceTest.Registry();
            reg.blur = true;
            ControlCenterSurface.signalsForTest = owner -> reg;

            FrameLayout host = new FrameLayout(activity);
            View panel = new View(activity);
            host.addView(panel, new FrameLayout.LayoutParams(400, 300));
            activity.setContentView(host);
            panel.measure(View.MeasureSpec.makeMeasureSpec(400, View.MeasureSpec.EXACTLY),
                    View.MeasureSpec.makeMeasureSpec(300, View.MeasureSpec.EXACTLY));
            panel.layout(0, 0, 400, 300);

            ControlCenterSurface surface = new ControlCenterSurface(activity, panel, new ControlCenterSurface.Glass(activity));
            surface.open();
            assertEquals(ControlCenterModel.BLURRED, surface.kind());
            assertNotNull(surface.blurWindow());
            assertTrue("PreDraw listener attached while blur window is live",
                    Boolean.TRUE.equals(ReflectionHelpers.getField(surface, "trackingPreDraw")));

            // Dropping to baked removes both the blur window and the PreDraw listener immediately.
            surface.bake();
            assertEquals(ControlCenterModel.BAKED, surface.kind());
            assertFalse("PreDraw listener detached when baked",
                    Boolean.TRUE.equals(ReflectionHelpers.getField(surface, "trackingPreDraw")));
            surface.close();
        }
    }

    @Test
    public void controlCenterDynamicGamepadEventPropagatesCapsToRenderedTiles() throws Exception {
        ControlCenterTest.quietDevice();
        StreamMenu.gamepadForTest = false;
        try (var controller = Robolectric.buildActivity(Activity.class).setup().visible()) {
            Activity activity = controller.get();
            StreamMenu.Options state = ControlCenterTest.everything(NvApp.Role.STREAM);
            StreamMenu menu = ControlCenterTest.open(activity, state, new ArrayList<>(), null);
            ControlCenterDock dock = menu.sheet();
            assertFalse("starts without controller caps when gamepadForTest=false",
                    Boolean.TRUE.equals(ReflectionHelpers.getField(dock, "capsShown")));

            long now = SystemClock.uptimeMillis();
            KeyEvent padEvent = new KeyEvent(now, now, KeyEvent.ACTION_DOWN, KeyEvent.KEYCODE_DPAD_DOWN,
                    0, 0, -1, 0, 0, android.view.InputDevice.SOURCE_GAMEPAD);
            dock.dispatchKeyEvent(padEvent);
            ShadowLooper.idleMainLooper(100, TimeUnit.MILLISECONDS);

            assertTrue("padSeen enables capsShown on dock",
                    Boolean.TRUE.equals(ReflectionHelpers.getField(dock, "capsShown")));
            ControlCenterPage page = ReflectionHelpers.getField(dock, "page");
            assertTrue("padSeen propagates capsShown to page",
                    Boolean.TRUE.equals(ReflectionHelpers.getField(page, "capsShown")));
            for (int i = 0; i < dock.exits().getChildCount(); i++) {
                View child = dock.exits().getChildAt(i);
                if (child instanceof TileGrid.Tile) {
                    assertTrue("footer exit tile dynamically shows cap", ((TileGrid.Tile) child).capShown());
                }
            }
            dock.dismiss();
        } finally {
            ControlCenterTest.forgetDevice();
        }
    }

    @Test
    public void inStreamHapticsAndMicSheetsSetFirstActionAndPreserveFocusOnRebuild() {
        try (var controller = Robolectric.buildActivity(Activity.class).setup().visible()) {
            Activity activity = controller.get();
            activity.setTheme(R.style.StreamTheme);

            AudioHapticsSheet audioSheet = new AudioHapticsSheet(
                    activity, AudioHapticsEngine.Config.disabled(), AudioHapticsEngine.SCENE_GAME, true, null);
            View audioFirst = ReflectionHelpers.getField(audioSheet.dialog(), "firstAction");
            assertNotNull("AudioHapticsSheet sets firstAction to master toggle", audioFirst);
            assertEquals(activity.getString(R.string.audio_haptics_sheet_toggle),
                    ((MaterialButton) audioFirst).getText().toString());

            WaveformBackendRegistry.RouteSnapshot route = new WaveformBackendRegistry.RouteSnapshot(
                    1L, "/dev/usb/1", WaveformBackendRegistry.PROFILE_RAZER_KISHI_USB,
                    "Razer Kishi Ultra", WaveformBackendRegistry.TRANSPORT_KISHI_HID_PCM,
                    WaveformBackendRegistry.Ownership.OUTPUT_COMPANION,
                    WaveformBackendRegistry.Availability.READY,
                    (short) 0, false, false, false, true);
            WaveformHapticsSheet waveSheet = new WaveformHapticsSheet(
                    activity, Collections.singletonList(route), false, null);
            View waveFirst = ReflectionHelpers.getField(waveSheet.dialog(), "firstAction");
            assertNotNull("WaveformHapticsSheet sets firstAction", waveFirst);
            assertEquals(activity.getString(R.string.waveform_haptics_test_pulse),
                    ((MaterialButton) waveFirst).getText().toString());

            MicRoute micRoute = new MicRoute(activity, MicRoute.InputMode.AUTO, false);
            MicInputSheet micSheet = new MicInputSheet(activity, micRoute, null);
            View micFirst = ReflectionHelpers.getField(micSheet.dialog(), "firstAction");
            assertNotNull("MicInputSheet sets firstAction to first mode row", micFirst);
            micSheet.dialog().show();
            ShadowLooper.idleMainLooper();
            LinearLayout root = ReflectionHelpers.getField(micSheet, "root");
            MaterialButton builtinBtn = null;
            for (int i = 0; i < root.getChildCount(); i++) {
                View child = root.getChildAt(i);
                if (child instanceof MaterialButton
                        && ((MaterialButton) child).getText().toString().startsWith(activity.getString(R.string.mic_input_builtin))) {
                    builtinBtn = (MaterialButton) child;
                    break;
                }
            }
            assertNotNull(builtinBtn);
            ControlCenterTest.byKeys(root);
            assertTrue(builtinBtn.requestFocus());
            builtinBtn.performClick();
            assertEquals(MicRoute.InputMode.BUILTIN, micSheet.currentMode());
            View focusedAfter = root.findFocus();
            assertNotNull("MicInputSheet restores focus after rebuild", focusedAfter);
            assertTrue("Focus stays on rebuilt Built-in row",
                    ((MaterialButton) focusedAfter).getText().toString().startsWith(activity.getString(R.string.mic_input_builtin)));
            micSheet.dialog().dismiss();
        }
    }

    @Test
    public void performanceHudDialogEnforcesA11yHeadingsFocusRingsAndTouchTargets() {
        try (var controller = Robolectric.buildActivity(ToolbarIconTintTest.Screen.class).setup().visible()) {
            Activity activity = controller.get();
            PerformanceHudConfig[] latest = new PerformanceHudConfig[1];
            AlertDialog dialog = PerformanceHudDialog.create(activity, PerformanceHudConfig.defaults(), cfg -> latest[0] = cfg);
            dialog.show();
            ShadowLooper.idleMainLooper();

            int touchMin = activity.getResources().getDimensionPixelSize(R.dimen.nj_size_touch_min);
            View decor = dialog.getWindow().getDecorView();
            List<TextView> headings = new ArrayList<>();
            List<MaterialSwitch> switches = new ArrayList<>();
            List<Chip> chips = new ArrayList<>();
            collectViews(decor, headings, switches, chips);

            assertTrue("Style & Metrics headings marked as accessibility headings", headings.size() >= 2);
            assertEquals("All 4 HUD styles rendered as chips", 4, chips.size());
            for (Chip chip : chips) {
                assertTrue("Chip enforces min touch target", chip.shouldEnsureMinTouchTargetSize());
                assertTrue("Chip minHeight >= touchMin", chip.getMinHeight() >= touchMin);
            }
            assertEquals("5 metric switches + 1 HDR contrast switch", 6, switches.size());
            for (MaterialSwitch sw : switches) {
                assertTrue("Switch minHeight >= touchMin", sw.getMinimumHeight() >= touchMin);
                assertTrue("Switch carries GlassControlDrawable focus ring background",
                        sw.getBackground() instanceof GlassControlDrawable);
            }
            // Clicking a style chip notifies listener cleanly.
            chips.get(0).performClick();
            assertNotNull(latest[0]);
            assertEquals(PerformanceHudConfig.Style.MINI, latest[0].style);
            dialog.dismiss();
        }
    }

    @Test
    public void radialQuickWheelHandlesHighContrastGermanWrappingCutoutPaddingAndCancel() {
        PreferenceManager.getDefaultSharedPreferences(RuntimeEnvironment.getApplication()).edit()
                .putBoolean(AppTheme.HIGH_CONTRAST, true).commit();
        try (var controller = Robolectric.buildActivity(Activity.class).setup().visible()) {
            Activity activity = controller.get();
            activity.setTheme(R.style.StreamTheme);
            RadialQuickWheelView wheel = new RadialQuickWheelView(activity);
            wheel.setPadding(80, 0, 0, 0);
            wheel.measure(View.MeasureSpec.makeMeasureSpec(1000, View.MeasureSpec.EXACTLY),
                    View.MeasureSpec.makeMeasureSpec(600, View.MeasureSpec.EXACTLY));
            wheel.layout(0, 0, 1000, 600);

            float centerX = ReflectionHelpers.getField(wheel, "centerX");
            assertEquals("Center accounts for left cutout padding", 80f + (1000f - 80f) * 0.5f, centerX, 1f);

            // High Contrast palette uses solid black sectors with >= 7:1 white text and >= 7:1 selected ink.
            android.graphics.Paint sectorFill = ReflectionHelpers.getField(wheel, "sectorFillPaint");
            android.graphics.Paint labelPaint = ReflectionHelpers.getField(wheel, "labelPaint");
            android.graphics.Paint selFill = ReflectionHelpers.getField(wheel, "sectorSelectedFillPaint");
            android.graphics.Paint selLabel = ReflectionHelpers.getField(wheel, "selectedLabelPaint");
            android.graphics.Paint dangerFill = ReflectionHelpers.getField(wheel, "sectorDangerSelectedFillPaint");
            android.graphics.Paint dangerLabel = ReflectionHelpers.getField(wheel, "dangerSelectedLabelPaint");
            assertEquals(Color.BLACK, sectorFill.getColor());
            assertTrue("HC sector contrast >= 7:1",
                    ColorUtils.calculateContrast(labelPaint.getColor(), sectorFill.getColor()) >= 7.0);
            assertTrue("HC selected sector contrast >= 7:1",
                    ColorUtils.calculateContrast(selLabel.getColor(), selFill.getColor()) >= 7.0);
            assertTrue("HC danger sector contrast >= 7:1",
                    ColorUtils.calculateContrast(dangerLabel.getColor(), dangerFill.getColor()) >= 7.0);

            // Long German labels render cleanly without crashing.
            String[] labels = ReflectionHelpers.getField(wheel, "labels");
            labels[0] = "Steuerungszentrum";
            labels[2] = "Bildschirmtastatur";
            wheel.setSelectedSector(0);
            assertEquals("Accessibility contentDescription tracks selected sector",
                    "Steuerungszentrum", wheel.getContentDescription().toString());
            Bitmap bmp = Bitmap.createBitmap(1000, 600, Bitmap.Config.ARGB_8888);
            wheel.draw(new Canvas(bmp));
            wheel.setDisconnectCountdown(true, 1500L, 0.25f);
            wheel.draw(new Canvas(bmp));
            bmp.recycle();

            // ACTION_CANCEL resets active touch sector selection cleanly.
            wheel.setSelectedSector(2);
            long t = SystemClock.uptimeMillis();
            MotionEvent cancel = MotionEvent.obtain(t, t, MotionEvent.ACTION_CANCEL, 0f, 0f, 0);
            assertTrue(wheel.onTouchEvent(cancel));
            cancel.recycle();
            assertEquals(StartRadialWheelState.SECTOR_NONE,
                    (int) ReflectionHelpers.getField(wheel, "selectedSector"));

            // Desktop-parity 8 sectors: Save Clip (5) and Mic Mute (6) are independent and disable cleanly when unavailable.
            wheel.refreshDefaultLabels(false, false, false);
            assertFalse("Save Clip sector disabled when DVR unavailable",
                    wheel.isSectorEnabled(StartRadialWheelState.Sector.SAVE_CLIP.index));
            assertFalse("Mic Mute sector disabled when mic unavailable",
                    wheel.isSectorEnabled(StartRadialWheelState.Sector.MIC_MUTE.index));
            assertTrue("Screenshot sector enabled independently",
                    wheel.isSectorEnabled(StartRadialWheelState.Sector.SCREENSHOT.index));
            wheel.setSelectedSector(StartRadialWheelState.Sector.SAVE_CLIP.index);
            assertTrue("TalkBack announces unavailable sector",
                    wheel.getContentDescription().toString().contains(
                            activity.getString(R.string.radial_wheel_unavailable)));
            wheel.refreshDefaultLabels(true, true, true);
            assertTrue(wheel.isSectorEnabled(StartRadialWheelState.Sector.SAVE_CLIP.index));
            assertTrue(wheel.isSectorEnabled(StartRadialWheelState.Sector.MIC_MUTE.index));

            // INPUT_ONLY sessions explicitly disable Screenshot via the 4-arg overload.
            wheel.refreshDefaultLabels(false, false, true, false);
            assertFalse("Screenshot sector must be disabled on INPUT_ONLY streams",
                    wheel.isSectorEnabled(StartRadialWheelState.Sector.SCREENSHOT.index));
            assertTrue(wheel.isSectorEnabled(StartRadialWheelState.Sector.MIC_MUTE.index));
        }
    }

    @Test
    public void picturePositionDialogDisplaysLivePercentageReadoutsAnd48dpSliders() {
        try (var controller = Robolectric.buildActivity(ToolbarIconTintTest.Screen.class).setup().visible()) {
            Activity activity = controller.get();
            AtomicInteger changes = new AtomicInteger();
            AlertDialog dialog = StreamSafeAreaController.createPositionDialog(activity, () -> 0, changes::incrementAndGet);
            dialog.show();
            ShadowLooper.idleMainLooper();

            int touchMin = activity.getResources().getDimensionPixelSize(R.dimen.nj_size_touch_min);
            List<SeekBar> bars = new ArrayList<>();
            List<TextView> texts = new ArrayList<>();
            collectSeekBarsAndTexts(dialog.getWindow().getDecorView(), bars, texts);
            assertEquals("Horizontal and vertical SeekBars present", 2, bars.size());
            for (SeekBar bar : bars) {
                assertTrue("SeekBar meets touch target floor", bar.getMinimumHeight() >= touchMin);
            }
            boolean hasZeroPercent = false;
            for (TextView tv : texts) {
                if ("0%".equals(tv.getText().toString())) {
                    hasZeroPercent = true;
                    break;
                }
            }
            assertTrue("Live 0% offset readout shown initially", hasZeroPercent);
            dialog.dismiss();
        }
    }

    private static void collectViews(View v, List<TextView> headings, List<MaterialSwitch> switches, List<Chip> chips) {
        if (v instanceof MaterialSwitch) {
            switches.add((MaterialSwitch) v);
        } else if (v instanceof Chip) {
            chips.add((Chip) v);
        } else if (v instanceof TextView && ViewCompat.isAccessibilityHeading(v)) {
            headings.add((TextView) v);
        }
        if (v instanceof ViewGroup) {
            ViewGroup vg = (ViewGroup) v;
            for (int i = 0; i < vg.getChildCount(); i++) collectViews(vg.getChildAt(i), headings, switches, chips);
        }
    }

    private static void collectSeekBarsAndTexts(View v, List<SeekBar> bars, List<TextView> texts) {
        if (v instanceof SeekBar) bars.add((SeekBar) v);
        else if (v instanceof TextView) texts.add((TextView) v);
        if (v instanceof ViewGroup) {
            ViewGroup vg = (ViewGroup) v;
            for (int i = 0; i < vg.getChildCount(); i++) collectSeekBarsAndTexts(vg.getChildAt(i), bars, texts);
        }
    }
}
