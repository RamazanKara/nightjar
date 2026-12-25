/**
 * Unit tests for {@link PerformanceHudConfig} (4 styles, per-metric filtering, HDR contrast
 * opacity math, SharedPreferences round-trip) and {@link OverlayDragMath} (safe-area clamping,
 * magnetic edge/center snap guides, and rotation/foldable normalized projection).
 */
package com.limelight.binding.video;

import android.app.Application;
import android.content.Context;
import android.content.SharedPreferences;
import android.graphics.Rect;
import android.preference.PreferenceManager;
import android.view.MotionEvent;
import android.view.View;
import android.widget.FrameLayout;

import com.limelight.nvstream.http.HardwareMetrics;
import com.limelight.ui.OverlayDragController;
import com.limelight.ui.OverlayDragMath;
import com.limelight.ui.OverlayPlacement;

import java.util.ArrayList;
import java.util.List;

import org.junit.After;
import org.junit.Test;
import org.junit.runner.RunWith;
import org.robolectric.RobolectricTestRunner;
import org.robolectric.RuntimeEnvironment;
import org.robolectric.annotation.Config;

import java.util.Collections;
import java.util.HashMap;
import java.util.Map;

import static org.junit.Assert.assertEquals;
import static org.junit.Assert.assertFalse;
import static org.junit.Assert.assertTrue;

/** Robolectric unit tests for 4-style Performance HUD and free-drag snapping math. */
@RunWith(RobolectricTestRunner.class)
@Config(sdk = 29, qualifiers = "en", application = Application.class,
        shadows = com.limelight.PcViewLifecycleTest.NoNativeMoonBridge.class,
        instrumentedPackages = "com.limelight.nvstream.jni")
public class PerformanceHudConfigTest {

    private Context context() {
        return RuntimeEnvironment.getApplication();
    }

    @After
    public void tearDown() {
        PreferenceManager.getDefaultSharedPreferences(context()).edit().clear().commit();
    }

    private PerformanceHudConfig.Snapshot sampleSnapshot() {
        return new PerformanceHudConfig.Snapshot(
                "2560×1440 · HEVC · HDR10",
                119.8f, PerformanceOverlay.Health.GOOD, 120.0f, 120.0f,
                42.5f, 45.1f, 0.2f,
                9.0f, 1.0f, 3.2f, 4.1f, 2.4f, 1.1f, false,
                0);
    }

    private static HardwareMetrics sampleHardware() {
        Map<String, Double> cpu = new HashMap<>();
        cpu.put("cpu_usage_percent", 37.0);
        Map<String, Double> gpuMetrics = new HashMap<>();
        gpuMetrics.put("gpu_usage_percent", 84.0);
        gpuMetrics.put("gpu_temperature_c", 66.0);
        gpuMetrics.put("gpu_power_w", 215.0);
        HardwareMetrics.Gpu gpu = new HardwareMetrics.Gpu(0, "RX 7900 XTX", gpuMetrics);
        return new HardwareMetrics(1_700_000_000_000L, 1000, cpu, Collections.singletonList(gpu));
    }

    @Test
    public void fourStylesCycleAndRenderDistinctLayouts() {
        assertEquals(PerformanceHudConfig.Style.STANDARD, PerformanceHudConfig.Style.MINI.next());
        assertEquals(PerformanceHudConfig.Style.DETAILED, PerformanceHudConfig.Style.STANDARD.next());
        assertEquals(PerformanceHudConfig.Style.CLASSIC, PerformanceHudConfig.Style.DETAILED.next());
        assertEquals(PerformanceHudConfig.Style.MINI, PerformanceHudConfig.Style.CLASSIC.next());

        PerformanceHudConfig.Snapshot snap = sampleSnapshot();
        HardwareMetrics hw = sampleHardware();

        PerformanceHudConfig all = PerformanceHudConfig.defaults();
        String mini = all.withStyle(PerformanceHudConfig.Style.MINI)
                .format(context(), snap, hw, null, null).toString();
        assertFalse("Mini stays single line", mini.contains("\n"));
        assertTrue(mini.contains("120 FPS"));
        assertTrue(mini.contains("2.4ms dec"));
        assertTrue(mini.contains("43M") || mini.contains("42M"));
        assertTrue(mini.contains("CPU 37%"));

        String detailed = all.withStyle(PerformanceHudConfig.Style.DETAILED)
                .format(context(), snap, hw, null, null).toString();
        assertTrue("Detailed is multi-line", detailed.contains("\n"));
        assertTrue(detailed, detailed.contains("\nVideo: 42.5 Mbps · 45.1 on the wire\nNetwork: 9 ms ±1 · 0.20% loss\n"));
        assertTrue(detailed.contains("CPU"));

        String classic = all.withStyle(PerformanceHudConfig.Style.CLASSIC)
                .format(context(), snap, hw, null, null).toString();
        assertTrue(classic.contains("FPS:"));
        assertTrue(classic.contains("BITRATE:"));
        assertTrue(classic.contains("DEC:"));
        assertTrue(classic.contains("PC: CPU 37%"));
    }

    /** Up to 8.1.3 the time from capture to the screen could be chosen here (bit 4). */
    @Test
    public void aSavedCaptureTimeIsDroppedSoOnlyDebugShowsIt() {
        SharedPreferences prefs = PreferenceManager.getDefaultSharedPreferences(context());
        int captureTime = 1 << 2;
        prefs.edit().putInt(PerformanceHudConfig.PREF_METRICS_MASK,
                PerformanceHudConfig.ALL_METRICS | captureTime).commit();
        PerformanceHudConfig loaded = PerformanceHudConfig.load(prefs);
        assertEquals(PerformanceHudConfig.ALL_METRICS, loaded.metricsMask);
        assertTrue("nothing else was changed, so it is the default overlay again", loaded.isDefaultContentPresentation());

        prefs.edit().putInt(PerformanceHudConfig.PREF_METRICS_MASK, captureTime).commit();
        assertEquals("the only metric chosen: the overlay is not left empty",
                PerformanceHudConfig.METRIC_FPS, PerformanceHudConfig.load(prefs).metricsMask);
    }

    @Test
    public void perMetricTogglesFilterIndividualMetricsAndPreventEmptyMask() {
        PerformanceHudConfig.Snapshot snap = sampleSnapshot();
        HardwareMetrics hw = sampleHardware();

        PerformanceHudConfig onlyFpsAndDecode = PerformanceHudConfig.defaults()
                .withStyle(PerformanceHudConfig.Style.MINI)
                .withMetric(PerformanceHudConfig.METRIC_BITRATE, false)
                .withMetric(PerformanceHudConfig.METRIC_RTT_LOSS, false)
                .withMetric(PerformanceHudConfig.METRIC_HOST_HW, false);

        String text = onlyFpsAndDecode.format(context(), snap, hw, null, null).toString();
        assertTrue(text.contains("FPS"));
        assertTrue(text.contains("dec"));
        assertFalse(text.contains("CPU"));
        assertFalse(text.contains("ms RTT"));

        // Turning off every metric safely retains FPS so the HUD is never blank
        assertEquals(PerformanceHudConfig.METRIC_FPS, PerformanceHudConfig.sanitizeMask(0));
    }

    @Test
    public void hdrContrastBoostEnforcesPanelFloorAndFullTextAlpha() {
        PerformanceHudConfig normal = PerformanceHudConfig.defaults();
        PerformanceHudConfig hdr = normal.withHdrContrast(true);

        assertEquals(0.30f, normal.panelOpacity(30, false), 0.001f);
        assertEquals(0.64f, hdr.panelOpacity(30, false), 0.001f);
        assertEquals(0.95f, hdr.panelOpacity(95, false), 0.001f);
        assertTrue(normal.textAlpha(30, false) < 0.8f);
        assertEquals(1.0f, hdr.textAlpha(30, false), 0.001f);
    }

    @Test
    public void persistenceRoundTripsStyleMetricsHdrAndNormalizedDragPosition() {
        SharedPreferences prefs = PreferenceManager.getDefaultSharedPreferences(context());
        PerformanceHudConfig original = new PerformanceHudConfig(
                PerformanceHudConfig.Style.CLASSIC,
                PerformanceHudConfig.METRIC_FPS | PerformanceHudConfig.METRIC_RTT_LOSS,
                true, true, 0.72f, 0.18f);
        SharedPreferences.Editor editor = prefs.edit();
        original.save(editor);
        editor.commit();

        PerformanceHudConfig loaded = PerformanceHudConfig.load(prefs);
        assertEquals(PerformanceHudConfig.Style.CLASSIC, loaded.style);
        assertEquals(PerformanceHudConfig.METRIC_FPS | PerformanceHudConfig.METRIC_RTT_LOSS, loaded.metricsMask);
        assertTrue(loaded.hdrContrast);
        assertTrue(loaded.customPositionEnabled);
        assertEquals(0.72f, loaded.customNormX, 0.0001f);
        assertEquals(0.18f, loaded.customNormY, 0.0001f);

        SharedPreferences.Editor clearEditor = prefs.edit();
        PerformanceHudConfig.clearCustomPosition(clearEditor);
        clearEditor.commit();
        assertFalse(PerformanceHudConfig.load(prefs).customPositionEnabled);
    }

    @Test
    public void dragMathClampsInsideSafeAreaAndSnapsToEdgesAndCenter() {
        Rect safe = new Rect(40, 20, 1960, 1060);
        int overlayW = 240;
        int overlayH = 60;
        float snapPx = 24f;

        // Out-of-bounds negative -> clamped and snapped to top-left safe corner
        OverlayDragMath.SnapResult topLeft = OverlayDragMath.snap(-100f, -50f, safe, overlayW, overlayH, snapPx);
        assertEquals(40, topLeft.x);
        assertEquals(20, topLeft.y);
        assertTrue(topLeft.snappedX);
        assertTrue(topLeft.snappedY);
        assertEquals(40f, topLeft.guideX, 0.01f);
        assertEquals(20f, topLeft.guideY, 0.01f);
        assertEquals(0f, topLeft.normX, 0.001f);
        assertEquals(0f, topLeft.normY, 0.001f);

        // Near horizontal and vertical center -> snaps cleanly to center guides
        float centerX = safe.left + (safe.width() - overlayW) * 0.5f;
        float centerY = safe.top + (safe.height() - overlayH) * 0.5f;
        OverlayDragMath.SnapResult centered = OverlayDragMath.snap(
                centerX + 10f, centerY - 12f, safe, overlayW, overlayH, snapPx);
        assertTrue(centered.snappedX);
        assertTrue(centered.snappedY);
        assertEquals(safe.centerX(), centered.guideX, 0.5f);
        assertEquals(safe.centerY(), centered.guideY, 0.5f);
        assertEquals(0.5f, centered.normX, 0.01f);
        assertEquals(0.5f, centered.normY, 0.01f);

        // Free intermediate spot -> no snap guides active
        OverlayDragMath.SnapResult free = OverlayDragMath.snap(350f, 250f, safe, overlayW, overlayH, snapPx);
        assertFalse(free.snappedX);
        assertFalse(free.snappedY);
        assertTrue(Float.isNaN(free.guideX));
        assertTrue(Float.isNaN(free.guideY));

        // Re-project normalized position after rotating to portrait -> stays inside new safe area
        Rect portraitSafe = new Rect(20, 80, 1060, 1920);
        int[] projected = OverlayDragMath.toPixels(free.normX, free.normY, portraitSafe, overlayW, overlayH);
        assertTrue(projected[0] >= portraitSafe.left && projected[0] + overlayW <= portraitSafe.right);
        assertTrue(projected[1] >= portraitSafe.top && projected[1] + overlayH <= portraitSafe.bottom);
    }

    @Test
    public void explicitStandardStyleOverridesLegacyPresetAndPersistsFlag() {
        PerformanceHudConfig def = PerformanceHudConfig.defaults();
        assertTrue(def.isDefaultContentPresentation());
        assertFalse(def.styleCustomized);

        PerformanceHudConfig explicitStd = def.withStyle(PerformanceHudConfig.Style.STANDARD);
        assertTrue(explicitStd.styleCustomized);
        assertFalse("Explicit Standard selection must not fall back to legacy preset",
                explicitStd.isDefaultContentPresentation());

        SharedPreferences prefs = PreferenceManager.getDefaultSharedPreferences(context());
        SharedPreferences.Editor editor = prefs.edit();
        explicitStd.save(editor);
        editor.commit();

        PerformanceHudConfig reloaded = PerformanceHudConfig.load(prefs);
        assertEquals(PerformanceHudConfig.Style.STANDARD, reloaded.style);
        assertTrue(reloaded.styleCustomized);
        assertFalse(reloaded.isDefaultContentPresentation());

        PerformanceHudConfig backToLegacy = reloaded.withoutStyleCustomization();
        assertFalse(backToLegacy.styleCustomized);
        assertTrue(backToLegacy.isDefaultContentPresentation());
    }

    @Test
    public void dragControllerPreservesCustomPositionHandlesRtlAndReplaysDownBeforeUpOnTap() {
        FrameLayout parent = new FrameLayout(context());
        View overlay = new View(context());
        parent.addView(overlay, new FrameLayout.LayoutParams(200, 60));
        parent.measure(View.MeasureSpec.makeMeasureSpec(1000, View.MeasureSpec.EXACTLY),
                View.MeasureSpec.makeMeasureSpec(600, View.MeasureSpec.EXACTLY));
        parent.layout(0, 0, 1000, 600);
        overlay.layout(10, 10, 210, 70);

        List<Integer> untrackedActions = new ArrayList<>();
        float[] committed = { -1f, -1f };
        boolean[] customActive = { false };

        OverlayDragController controller = new OverlayDragController(overlay, parent, null,
                new OverlayDragController.Callback() {
                    @Override public boolean allowVerticalScrollFirst() { return false; }
                    @Override public void onDragCommitted(float normX, float normY) {
                        committed[0] = normX;
                        committed[1] = normY;
                        customActive[0] = true;
                    }
                    @Override public boolean onUntrackedTouch(View view, MotionEvent event) {
                        untrackedActions.add(event.getActionMasked());
                        return true;
                    }
                });

        // 1. Non-drag tap replays matched ACTION_DOWN + ACTION_UP (never orphan ACTION_UP)
        MotionEvent tapDown = MotionEvent.obtain(0, 0, MotionEvent.ACTION_DOWN, 50f, 30f, 0);
        MotionEvent tapUp = MotionEvent.obtain(0, 20, MotionEvent.ACTION_UP, 51f, 31f, 0);
        assertTrue(controller.onTouch(overlay, tapDown));
        assertTrue(controller.onTouch(overlay, tapUp));
        tapDown.recycle();
        tapUp.recycle();
        assertEquals(java.util.Arrays.asList(MotionEvent.ACTION_DOWN, MotionEvent.ACTION_UP), untrackedActions);

        // 2. Real drag engages isDragging(), skips OverlayPlacement, commits normalized coords cleanly
        Runnable detach = OverlayPlacement.attach(overlay, parent, null, () -> OverlayPlacement.Corner.TOP_LEFT,
                null, () -> controller.isDragging() || customActive[0]);
        MotionEvent dragDown = MotionEvent.obtain(100, 100, MotionEvent.ACTION_DOWN, 50f, 30f, 0);
        MotionEvent dragMove = MotionEvent.obtain(100, 120, MotionEvent.ACTION_MOVE, 350f, 230f, 0);
        MotionEvent dragUp = MotionEvent.obtain(100, 140, MotionEvent.ACTION_UP, 350f, 230f, 0);
        assertTrue(controller.onTouch(overlay, dragDown));
        assertTrue(controller.onTouch(overlay, dragMove));
        assertTrue(controller.isDragging());
        int draggedLeft = ((FrameLayout.LayoutParams) overlay.getLayoutParams()).leftMargin;
        assertTrue("Overlay moved horizontally during drag", draggedLeft > 100);
        // Global layout during drag must not snap back to corner
        parent.getViewTreeObserver().dispatchOnGlobalLayout();
        assertEquals(draggedLeft, ((FrameLayout.LayoutParams) overlay.getLayoutParams()).leftMargin);
        assertTrue(controller.onTouch(overlay, dragUp));
        assertFalse(controller.isDragging());
        assertTrue(customActive[0]);
        assertTrue(committed[0] > 0.2f);
        // Global layout after commit must keep custom position without fighting corner placement
        parent.getViewTreeObserver().dispatchOnGlobalLayout();
        assertEquals(draggedLeft, ((FrameLayout.LayoutParams) overlay.getLayoutParams()).leftMargin);
        dragDown.recycle();
        dragMove.recycle();
        dragUp.recycle();
        detach.run();

        // 3. RTL layout maps physical left offset to marginEnd so physical X is preserved
        FrameLayout rtlParent = new FrameLayout(context()) {
            @Override public int getLayoutDirection() { return View.LAYOUT_DIRECTION_RTL; }
        };
        View rtlOverlay = new View(context()) {
            @Override public int getLayoutDirection() { return View.LAYOUT_DIRECTION_RTL; }
        };
        rtlParent.addView(rtlOverlay, new FrameLayout.LayoutParams(200, 60));
        rtlParent.measure(View.MeasureSpec.makeMeasureSpec(1000, View.MeasureSpec.EXACTLY),
                View.MeasureSpec.makeMeasureSpec(600, View.MeasureSpec.EXACTLY));
        rtlParent.layout(0, 0, 1000, 600);
        rtlOverlay.layout(10, 10, 210, 70);
        assertTrue(OverlayDragController.applyNormalizedPosition(rtlOverlay, rtlParent, 0.5f, 0.5f, 10));
        FrameLayout.LayoutParams rtlParams = (FrameLayout.LayoutParams) rtlOverlay.getLayoutParams();
        assertEquals(0, rtlParams.getMarginStart());
        assertEquals(rtlParams.leftMargin, rtlParams.getMarginEnd());
        assertTrue(rtlParams.leftMargin > 300);
    }
}
