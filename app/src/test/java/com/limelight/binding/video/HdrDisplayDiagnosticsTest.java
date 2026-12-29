/**
 * Unit tests for {@link HdrDisplayDiagnostics} and redaction-safe HDR metadata mismatch logging.
 */
package com.limelight.binding.video;

import android.app.Activity;
import android.app.Application;
import android.content.pm.ActivityInfo;
import android.view.Display;
import android.view.Window;
import android.view.WindowManager;

import com.limelight.utils.RedactedLog;

import org.junit.After;
import org.junit.Test;
import org.junit.runner.RunWith;
import org.robolectric.Robolectric;
import org.robolectric.RobolectricTestRunner;
import org.robolectric.Shadows;
import org.robolectric.android.controller.ActivityController;
import org.robolectric.annotation.Config;
import org.robolectric.annotation.Implementation;
import org.robolectric.annotation.Implements;
import org.robolectric.shadows.ShadowDisplay;

import java.nio.ByteBuffer;

import static org.junit.Assert.assertEquals;
import static org.junit.Assert.assertFalse;
import static org.junit.Assert.assertTrue;

@RunWith(RobolectricTestRunner.class)
@Config(sdk = 34, application = Application.class, shadows = HdrDisplayDiagnosticsTest.RatioDisplay.class)
public class HdrDisplayDiagnosticsTest {
    @Implements(Display.class)
    public static class RatioDisplay extends ShadowDisplay {
        static boolean ratioAvailable;
        static float currentRatio = 1.0f;
        static float highestRatio = 1.0f;

        static void resetState() {
            ratioAvailable = false;
            currentRatio = 1.0f;
            highestRatio = 1.0f;
        }

        @Implementation
        protected boolean isHdrSdrRatioAvailable() {
            return ratioAvailable;
        }

        @Implementation
        protected float getHdrSdrRatio() {
            return currentRatio;
        }

        @Implementation
        protected float getHighestHdrSdrRatio() {
            return highestRatio;
        }
    }

    @After
    public void tearDown() {
        RatioDisplay.resetState();
    }

    @Test
    @SuppressWarnings("deprecation")
    public void snapshotCapturesDisplayHdrWindowModeBrightnessAndSurvivesRedaction() {
        try (ActivityController<Activity> controller = Robolectric.buildActivity(Activity.class).create()) {
            Activity activity = controller.get();
            Display display = activity.getWindowManager().getDefaultDisplay();
            Shadows.shadowOf(display).setDisplayHdrCapabilities(display.getDisplayId(), 1600f, 800f, 0.005f,
                    Display.HdrCapabilities.HDR_TYPE_HDR10, Display.HdrCapabilities.HDR_TYPE_HDR10_PLUS);
            Window window = activity.getWindow();
            window.setColorMode(ActivityInfo.COLOR_MODE_HDR);
            WindowManager.LayoutParams attrs = window.getAttributes();
            attrs.screenBrightness = 1.0f;
            window.setAttributes(attrs);

            HdrDisplayDiagnostics diag = new HdrDisplayDiagnostics();
            diag.sample(display, window);

            String summary = diag.summary(display);
            assertTrue(summary, summary.contains("display hdr HDR10/HDR10+"));
            assertTrue(summary, summary.contains("nits 1600/800/0.005"));
            assertTrue(summary, summary.contains("window hdr"));
            assertTrue(summary, summary.contains("brightness max"));
            assertTrue("segment must stay under log wrap budget: " + summary.length(), summary.length() < 250);

            RedactedLog log = new RedactedLog();
            log.add("INFO", "Stream summary: " + summary);
            String snap = log.snapshot();
            assertTrue(snap, snap.contains(summary));
            assertFalse(snap, snap.contains("[hex]"));
            assertFalse(snap, snap.contains("[omitted]"));
            assertFalse(snap, snap.contains("…"));
        }
    }

    @Test
    public void tracksPeakRatioWindowHistoryInvalidRatiosAndReset() {
        try (ActivityController<Activity> controller = Robolectric.buildActivity(Activity.class).create()) {
            Activity activity = controller.get();
            Display display = activity.getWindowManager().getDefaultDisplay();
            Window window = activity.getWindow();
            HdrDisplayDiagnostics diag = new HdrDisplayDiagnostics();

            // Active HDR sample with peak ratio, HDR window mode, and max brightness.
            RatioDisplay.ratioAvailable = true;
            RatioDisplay.currentRatio = 3.25f;
            window.setColorMode(ActivityInfo.COLOR_MODE_HDR);
            WindowManager.LayoutParams attrs = window.getAttributes();
            attrs.screenBrightness = 1.0f;
            window.setAttributes(attrs);
            diag.sample(display, window);

            String active = diag.summary(display);
            assertTrue(active, active.contains("ratio cur 3.25x peak 3.25x"));
            assertFalse("API 34 has no highest ratio", active.contains(" high "));
            assertTrue(active, active.contains("window hdr brightness max"));

            // Invalid ratios (NaN, 0, negative, Infinity) must not corrupt the peak.
            for (float bad : new float[] {Float.NaN, 0f, -2f, Float.POSITIVE_INFINITY}) {
                RatioDisplay.currentRatio = bad;
                diag.sample(display, window);
                String s = diag.summary(display);
                assertTrue(s, s.contains("ratio cur ? peak 3.25x"));
            }

            // Teardown drops current ratio to 1.0 and clears window overrides, but keeps peak and "was" history.
            RatioDisplay.currentRatio = 1.0f;
            window.setColorMode(ActivityInfo.COLOR_MODE_DEFAULT);
            attrs = window.getAttributes();
            attrs.screenBrightness = WindowManager.LayoutParams.BRIGHTNESS_OVERRIDE_NONE;
            window.setAttributes(attrs);
            diag.sample(display, window);

            String tornDown = diag.summary(display);
            assertTrue(tornDown, tornDown.contains("ratio cur 1.00x peak 3.25x"));
            assertTrue(tornDown, tornDown.contains("window default (was hdr) brightness system (was max)"));
            assertTrue("segment must stay under log wrap budget: " + tornDown.length(), tornDown.length() < 250);

            // Reset clears all peak/history state for the next stream.
            diag.reset();
            RatioDisplay.ratioAvailable = false;
            diag.sample(display, window);
            String afterReset = diag.summary(display);
            assertTrue(afterReset, afterReset.contains("ratio unavailable"));
            assertTrue(afterReset, afterReset.contains("window default brightness system"));
            assertFalse(afterReset, afterReset.contains("was hdr"));
            assertFalse(afterReset, afterReset.contains("was max"));
        }
    }

    @Test
    @Config(sdk = 36)
    public void api36IncludesHighestHdrSdrRatio() {
        try (ActivityController<Activity> controller = Robolectric.buildActivity(Activity.class).create()) {
            Activity activity = controller.get();
            Display display = activity.getWindowManager().getDefaultDisplay();
            RatioDisplay.ratioAvailable = true;
            RatioDisplay.currentRatio = 2.50f;
            RatioDisplay.highestRatio = 4.00f;

            HdrDisplayDiagnostics diag = new HdrDisplayDiagnostics();
            diag.sample(display, activity.getWindow());

            String summary = diag.summary(display);
            assertTrue(summary, summary.contains("ratio cur 2.50x peak 2.50x high 4.00x"));
            assertTrue(summary.length() < 250);
        }
    }

    @Test
    public void nullCapabilitiesAndUnavailableRatioAreSafe() {
        try (ActivityController<Activity> controller = Robolectric.buildActivity(Activity.class).create()) {
            Activity activity = controller.get();
            Display display = activity.getWindowManager().getDefaultDisplay();
            HdrDisplayDiagnostics diag = new HdrDisplayDiagnostics();
            diag.sample(display, activity.getWindow());

            String summary = diag.summary(display);
            assertTrue(summary, summary.contains("display hdr none"));
            assertTrue(summary, summary.contains("nits ?/?/?"));
            assertTrue(summary, summary.contains("ratio unavailable"));
            assertTrue(summary, summary.contains("window default brightness system"));
            assertTrue(summary.length() < 250);
        }
    }

    @Test
    public void formatHdrStaticInfoUsesDecodedNumbersAndSurvivesRedactedLog() {
        byte[] wire = new byte[24];
        wire[0] = 0x48;
        wire[1] = (byte) 0x8a;
        wire[16] = (byte) 0xe8;
        wire[17] = 0x03; // 1000 nits
        wire[18] = 0x32; // 0.005 nits (50)
        wire[20] = (byte) 0xe8;
        wire[21] = 0x03; // cll 1000
        wire[22] = (byte) 0x90;
        wire[23] = 0x01; // fall 400
        ByteBuffer info = MediaCodecHdrControl.createHdrStaticInfo(wire);
        String formatted = MediaCodecHdrControl.formatHdrStaticInfo(info);

        assertTrue(formatted, formatted.contains("lum=[50..1000]"));
        assertTrue(formatted, formatted.contains("cll=1000 fall=400"));
        assertFalse("raw hex run would be scrubbed by RedactedLog", formatted.contains("hex="));
        assertTrue(formatted.length() < 160);

        RedactedLog log = new RedactedLog();
        log.add("WARNING", "HDR metadata mismatch: carried=" + formatted);
        log.add("WARNING", "HDR metadata expected: " + formatted);
        String snap = log.snapshot();
        assertTrue(snap, snap.contains("carried=" + formatted));
        assertTrue(snap, snap.contains("expected: " + formatted));
        assertFalse(snap, snap.contains("[hex]"));
        assertFalse(snap, snap.contains("…"));
    }

    @Test
    public void metadataStateLabelsDoNotClaimPanelDelivery() {
        for (HdrDisplayDiagnostics.StaticMetadataState state : HdrDisplayDiagnostics.StaticMetadataState.values()) {
            assertFalse(state.label, state.label.contains("panel"));
            assertFalse(state.label, state.label.contains("display"));
        }
        assertEquals("parameter sent (seen in decoder output)",
                HdrDisplayDiagnostics.StaticMetadataState.PARAM_SEEN.label);
        assertEquals("sent to Vulkan renderer",
                HdrDisplayDiagnostics.StaticMetadataState.RENDERER_SENT.label);
    }
}
