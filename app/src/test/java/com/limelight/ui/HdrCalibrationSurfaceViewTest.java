/**
 * Unit and Robolectric tests for {@link HdrCalibrationSurfaceView}: ST 2084 PQ channel clamping
 * and 10-bit code conversion, OpenGL bottom-left scissor geometry matching
 * {@link HdrCalibrationPatternView}, SMPTE 2086 / CTA-861.3 static metadata attributes,
 * EGL extension matching, and fallback behavior when EGL BT.2020 PQ is unavailable.
 */
package com.limelight.ui;

import android.app.Application;
import android.content.Context;
import android.content.pm.ActivityInfo;
import android.graphics.Rect;
import android.opengl.EGL14;
import android.os.Looper;
import android.view.Display;
import android.view.View;
import android.view.WindowManager;

import com.limelight.HdrCalibrationActivity;
import com.limelight.LimeLog;
import com.limelight.PcViewLifecycleTest;
import com.limelight.R;
import com.limelight.nvstream.jni.Json;
import com.limelight.utils.HdrCalibrationStore;

import org.junit.After;
import org.junit.Test;
import org.junit.runner.RunWith;
import org.robolectric.Robolectric;
import org.robolectric.RobolectricTestRunner;
import org.robolectric.RuntimeEnvironment;
import org.robolectric.Shadows;
import org.robolectric.android.controller.ActivityController;
import org.robolectric.annotation.Config;
import org.robolectric.util.ReflectionHelpers;

import java.util.concurrent.atomic.AtomicInteger;
import java.util.concurrent.atomic.AtomicReference;

import static org.junit.Assert.*;

@RunWith(RobolectricTestRunner.class)
@Config(sdk = 29, application = Application.class,
        shadows = PcViewLifecycleTest.NoNativeMoonBridge.class,
        instrumentedPackages = "com.limelight.nvstream.jni")
public class HdrCalibrationSurfaceViewTest {
    private static Context app() {
        return RuntimeEnvironment.getApplication();
    }

    @After
    public void tearDown() {
        app().getSharedPreferences("hdr_calibration", Context.MODE_PRIVATE).edit().clear().commit();
    }

    @Test
    public void pqChannelAndPq10ConversionClampToUnitRange() {
        assertEquals(0.0f, HdrCalibrationSurfaceView.clampPq(0.0f), 1e-6f);
        assertEquals(0.5f, HdrCalibrationSurfaceView.clampPq(0.5f), 1e-6f);
        assertEquals(1.0f, HdrCalibrationSurfaceView.clampPq(1.0f), 1e-6f);
        assertEquals(0.0f, HdrCalibrationSurfaceView.clampPq(-0.25f), 1e-6f);
        assertEquals(1.0f, HdrCalibrationSurfaceView.clampPq(1.75f), 1e-6f);
        assertEquals(0.0f, HdrCalibrationSurfaceView.clampPq(Float.NaN), 1e-6f);
        assertEquals(0.0f, HdrCalibrationSurfaceView.clampPq(Float.POSITIVE_INFINITY), 1e-6f);
        assertEquals(0.0f, HdrCalibrationSurfaceView.clampPq(Float.NEGATIVE_INFINITY), 1e-6f);

        assertEquals(0.0f, HdrCalibrationSurfaceView.pq10ToChannel(0), 1e-6f);
        assertEquals(1.0f, HdrCalibrationSurfaceView.pq10ToChannel(1023), 1e-6f);
        assertEquals(769f / 1023f, HdrCalibrationSurfaceView.pq10ToChannel(769), 1e-6f);
        assertEquals(0.0f, HdrCalibrationSurfaceView.pq10ToChannel(-12), 1e-6f);
        assertEquals(1.0f, HdrCalibrationSurfaceView.pq10ToChannel(2048), 1e-6f);

        assertEquals(0.0f, HdrCalibrationSurfaceView.pqChannel(null), 1e-6f);

        HdrCalibrationStore.PatternState parsed = HdrCalibrationStore.patternFromReply(Json.parseObject(
                "{\"ok\":{\"step\":1,\"volume\":{\"min_millinits\":5,\"peak_nits\":1000,\"max_fall_nits\":400},"
                        + "\"current_raw\":1000,\"min_raw\":200,\"max_raw\":4000,\"full_frame\":false,"
                        + "\"surround\":{\"nits\":0.0,\"pq\":-0.1,\"pq10\":0,\"scrgb\":0.0,\"sdr_preview\":0},"
                        + "\"outer_patch\":{\"nits\":1000.0,\"pq\":0.7518,\"pq10\":769,\"scrgb\":12.5,\"sdr_preview\":192},"
                        + "\"inner_target\":{\"nits\":1200.0,\"pq\":1.25,\"pq10\":1023,\"scrgb\":15.0,\"sdr_preview\":255}}}"));
        assertNotNull(parsed);
        assertEquals(0.0f, HdrCalibrationSurfaceView.pqChannel(parsed.surround), 1e-6f);
        assertEquals(0.7518f, HdrCalibrationSurfaceView.pqChannel(parsed.outerPatch), 1e-6f);
        assertEquals(1.0f, HdrCalibrationSurfaceView.pqChannel(parsed.innerTarget), 1e-6f);
    }

    @Test
    public void scissorGeometryMatchesPatternViewWithBottomLeftOrigin() {
        int width = 1920;
        int height = 1080;
        int hudInset = 320;

        for (boolean fullFrame : new boolean[] {false, true}) {
            HdrCalibrationPatternView.PatternRects expected =
                    HdrCalibrationPatternView.computeRects(width, height, hudInset, fullFrame);
            HdrCalibrationSurfaceView.ScissorRect[] actual =
                    HdrCalibrationSurfaceView.computeScissorRects(width, height, hudInset, fullFrame);
            assertEquals(2, actual.length);

            HdrCalibrationSurfaceView.ScissorRect outer = actual[0];
            HdrCalibrationSurfaceView.ScissorRect inner = actual[1];

            assertEquals(expected.outer.left, outer.x);
            assertEquals(height - expected.outer.bottom, outer.y);
            assertEquals(expected.outer.width(), outer.width);
            assertEquals(expected.outer.height(), outer.height);

            assertEquals(expected.inner.left, inner.x);
            assertEquals(height - expected.inner.bottom, inner.y);
            assertEquals(expected.inner.width(), inner.width);
            assertEquals(expected.inner.height(), inner.height);

            assertFalse(outer.isEmpty());
            assertFalse(inner.isEmpty());
            assertTrue("inner square sits above bottom HUD in GL coordinates", inner.y >= hudInset);
            assertTrue("inner fits inside outer horizontally",
                    inner.x >= outer.x && inner.x + inner.width <= outer.x + outer.width);
            assertTrue("inner fits inside outer vertically",
                    inner.y >= outer.y && inner.y + inner.height <= outer.y + outer.height);
            if (!fullFrame) {
                assertTrue("windowed outer patch stays above bottom HUD", outer.y >= hudInset);
            } else {
                assertEquals(0, outer.x);
                assertEquals(0, outer.y);
                assertEquals(width, outer.width);
                assertEquals(height, outer.height);
            }
        }

        // Clamping and empty inputs.
        assertTrue(HdrCalibrationSurfaceView.toGlScissor(null, width, height).isEmpty());
        assertTrue(HdrCalibrationSurfaceView.toGlScissor(new Rect(0, 0, 100, 100), 0, height).isEmpty());
        HdrCalibrationSurfaceView.ScissorRect clamped =
                HdrCalibrationSurfaceView.toGlScissor(new Rect(-20, -10, 2000, 1200), width, height);
        assertEquals(0, clamped.x);
        assertEquals(0, clamped.y);
        assertEquals(width, clamped.width);
        assertEquals(height, clamped.height);
    }

    @Test
    public void smpte2086AndCta8613MetadataAndEglAttribsMatchCalibrationSpec() {
        int[][] smpte = HdrCalibrationSurfaceView.smpte2086MetadataAttribs();
        assertEquals(10, smpte.length);
        // Sequential SMPTE 2086 attribute IDs 0x3341..0x334A.
        for (int i = 0; i < smpte.length; i++) {
            assertEquals(0x3341 + i, smpte[i][0]);
        }
        // BT.2020 primaries + D65 white point scaled by 50000.
        assertEquals(35400, smpte[0][1]);
        assertEquals(14600, smpte[1][1]);
        assertEquals(8500, smpte[2][1]);
        assertEquals(39850, smpte[3][1]);
        assertEquals(6550, smpte[4][1]);
        assertEquals(2300, smpte[5][1]);
        assertEquals(15635, smpte[6][1]);
        assertEquals(16450, smpte[7][1]);
        // 4000 nits max / 0.0001 nits min mastering headroom scaled by 50000.
        assertEquals(4000 * 50000, smpte[8][1]);
        assertEquals(5, smpte[9][1]);

        int[][] cta = HdrCalibrationSurfaceView.cta8613MetadataAttribs();
        assertEquals(2, cta.length);
        assertEquals(0x3360, cta[0][0]);
        assertEquals(4000 * 50000, cta[0][1]);
        assertEquals(0x3361, cta[1][0]);
        assertEquals(2000 * 50000, cta[1][1]);

        int[] surfaceAttribs = HdrCalibrationSurfaceView.windowSurfaceAttribs();
        assertArrayEquals(new int[] {0x309D, 0x3340, EGL14.EGL_NONE}, surfaceAttribs);

        int[] floatConfig = HdrCalibrationSurfaceView.configAttribs(true, true, 16);
        assertEquals(EGL14.EGL_NONE, floatConfig[floatConfig.length - 1]);
        assertEquals(0x333B, floatConfig[floatConfig.length - 2]);
        assertEquals(0x3339, floatConfig[floatConfig.length - 3]);

        String exts = "EGL_KHR_gl_colorspace EGL_EXT_gl_colorspace_bt2020_pq EGL_EXT_pixel_format_float";
        assertTrue(HdrCalibrationSurfaceView.supportsBt2020Pq(exts));
        assertTrue(HdrCalibrationSurfaceView.supportsFloatConfigs(exts));
        assertFalse(HdrCalibrationSurfaceView.supportsBt2020Pq("EGL_EXT_gl_colorspace_bt2020_pq_other"));
        assertFalse(HdrCalibrationSurfaceView.supportsBt2020Pq(""));
        assertFalse(HdrCalibrationSurfaceView.supportsBt2020Pq(null));
        assertFalse(HdrCalibrationSurfaceView.supportsFloatConfigs("EGL_KHR_gl_colorspace"));
    }

    @Test
    public void surfaceViewNotifiesUnavailableWhenEglPqInitFails() {
        HdrCalibrationSurfaceView view = new HdrCalibrationSurfaceView(app());
        AtomicInteger readyCount = new AtomicInteger();
        AtomicReference<String> unavailableReason = new AtomicReference<>();
        view.setHdrSurfaceListener(new HdrCalibrationSurfaceView.HdrSurfaceListener() {
            @Override
            public void onHdrSurfaceReady() {
                readyCount.incrementAndGet();
            }

            @Override
            public void onHdrSurfaceUnavailable(String reason) {
                unavailableReason.set(reason);
            }
        });

        view.surfaceCreated(view.getHolder());
        assertEquals(0, readyCount.get());
        assertNotNull("EGL failure reports a reason", unavailableReason.get());
        assertFalse(unavailableReason.get().isEmpty());
        assertFalse(view.isHdrSurfaceActive());

        // Subsequent callbacks and state updates stay safe after fallback.
        view.setHudBottomInsetPx(280);
        view.setPattern(HdrCalibrationStore.pattern(
                HdrCalibrationStore.STEP_PEAK_LUMINANCE, HdrCalibrationStore.Volume.DEFAULT));
        view.surfaceChanged(view.getHolder(), 0, 1920, 1080);
        view.surfaceDestroyed(view.getHolder());
        assertFalse(view.isHdrSurfaceActive());
    }

    @Test
    @SuppressWarnings("deprecation")
    public void activityPreApi34KeepsDefaultColorModeForPqSurfaceAndEnablesHdrOnFallback() {
        Display display = app().getSystemService(WindowManager.class).getDefaultDisplay();
        Shadows.shadowOf(display).setDisplayHdrCapabilities(display.getDisplayId(), 1000, 400, 0.005f,
                Display.HdrCapabilities.HDR_TYPE_HDR10);

        try (ActivityController<HdrCalibrationActivity> controller =
                     Robolectric.buildActivity(HdrCalibrationActivity.class).setup()) {
            HdrCalibrationActivity activity = controller.get();
            assertEquals("API 26-33 keeps COLOR_MODE_DEFAULT while PQ surface is active/probing",
                    ActivityInfo.COLOR_MODE_DEFAULT, activity.getWindow().getColorMode());

            HdrCalibrationSurfaceView hdrSurface = activity.findViewById(R.id.hdr_cal_surface);
            HdrCalibrationPatternView patternView = activity.findViewById(R.id.hdr_cal_pattern);
            View sdrNotice = activity.findViewById(R.id.hdr_cal_sdr_notice);

            assertEquals(View.GONE, sdrNotice.getVisibility());
            assertEquals("HDR display activates PQ surface view before EGL probe",
                    View.VISIBLE, hdrSurface.getVisibility());
            assertEquals("fallback view remains visible until first HDR surface frame succeeds",
                    View.VISIBLE, patternView.getVisibility());

            // Simulate Android surface creation on a host without EGL BT.2020 PQ (like Robolectric).
            hdrSurface.surfaceCreated(hdrSurface.getHolder());
            Shadows.shadowOf(Looper.getMainLooper()).idle();

            assertFalse(hdrSurface.isHdrSurfaceActive());
            assertEquals("failed PQ surface hides itself cleanly", View.GONE, hdrSurface.getVisibility());
            assertEquals("fallback pattern view stays visible", View.VISIBLE, patternView.getVisibility());
            assertEquals("API 26-33 enables COLOR_MODE_HDR when falling back to HdrCalibrationPatternView",
                    ActivityInfo.COLOR_MODE_HDR, activity.getWindow().getColorMode());
        }
    }

    @Test
    @Config(sdk = 34)
    public void reportsSdrPreviewIfBothPqSurfaceAndHdrBitmapFail() {
        Display display = app().getSystemService(WindowManager.class).getDefaultDisplay();
        Shadows.shadowOf(display).setDisplayHdrCapabilities(display.getDisplayId(), 1000, 400, 0.005f,
                Display.HdrCapabilities.HDR_TYPE_HDR10);
        try (ActivityController<HdrCalibrationActivity> controller =
                     Robolectric.buildActivity(HdrCalibrationActivity.class).setup()) {
            HdrCalibrationActivity activity = controller.get();
            HdrCalibrationPatternView pattern = activity.findViewById(R.id.hdr_cal_pattern);
            HdrCalibrationSurfaceView surface = activity.findViewById(R.id.hdr_cal_surface);
            pattern.setHdrOutputEnabled(false);
            ReflectionHelpers.setField(pattern, "hdrSwatchesFailed", true);
            surface.surfaceCreated(surface.getHolder());
            assertFalse(pattern.hasHdrSwatches());
            assertEquals(View.VISIBLE, activity.findViewById(R.id.hdr_cal_sdr_notice).getVisibility());
            activity.findViewById(R.id.hdr_cal_next).performClick();
            activity.findViewById(R.id.hdr_cal_back).performClick();
            String log = LimeLog.getRedactedLog();
            assertTrue(log, log.contains("HDR calibration step 2 SDR preview"));
            assertTrue(log, log.contains("display hdr HDR10 nits 1000/400/0.005"));
        }
    }

    @Test
    public void hlgAloneCannotPresentThePqCalibrationPattern() {
        Display display = app().getSystemService(WindowManager.class).getDefaultDisplay();
        Shadows.shadowOf(display).setDisplayHdrCapabilities(display.getDisplayId(), 1000, 400, 0.005f,
                Display.HdrCapabilities.HDR_TYPE_HLG);
        try (ActivityController<HdrCalibrationActivity> controller =
                     Robolectric.buildActivity(HdrCalibrationActivity.class).setup()) {
            HdrCalibrationActivity activity = controller.get();
            assertEquals(View.GONE, activity.findViewById(R.id.hdr_cal_surface).getVisibility());
            assertEquals(View.VISIBLE, activity.findViewById(R.id.hdr_cal_sdr_notice).getVisibility());
        }
    }

    @Test
    public void activityKeepsPqSurfaceGoneOnSdrDisplay() {
        try (ActivityController<HdrCalibrationActivity> controller =
                     Robolectric.buildActivity(HdrCalibrationActivity.class).setup()) {
            HdrCalibrationActivity activity = controller.get();
            View hdrSurface = activity.findViewById(R.id.hdr_cal_surface);
            View patternView = activity.findViewById(R.id.hdr_cal_pattern);
            View sdrNotice = activity.findViewById(R.id.hdr_cal_sdr_notice);

            assertEquals(View.GONE, hdrSurface.getVisibility());
            assertEquals(View.VISIBLE, patternView.getVisibility());
            assertEquals(View.VISIBLE, sdrNotice.getVisibility());
        }
    }
}
