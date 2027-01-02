/**
 * Pure JVM JUnit tests covering the Android-side OpenXR fixes:
 * - H1/H6: zero {@code [data]} over-redaction in {@code ProblemReport} and full path/IP redaction
 * - C4: GLES fallback fragment shader includes exact sRGB-to-linear transfer gated by uniform
 * - C6: slim 6-button bar labels and live values match Rust {@code bar.rs} slots
 * - H4: built-in headset controller filter separates Quest/Valve Frame controllers from Xbox/DualSense
 */
package com.limelight.xr;

import com.limelight.utils.ProblemReport;
import com.limelight.utils.ServerHelper;

import org.junit.Test;

import static org.junit.Assert.assertEquals;
import static org.junit.Assert.assertFalse;
import static org.junit.Assert.assertNull;
import static org.junit.Assert.assertTrue;

/**
 * Focused unit tests for the opt-in OpenXR Android layer (authoritative session/input state lives
 * in {@code client/openxr} Rust tests and live Monado verification).
 */
public final class OpenXrHeadsetFlowTest {

    @Test
    public void glesFallbackShaderHasSrgbLinearizerUniform() {
        assertTrue(GlSurfaceTextureFallback.FRAGMENT_SHADER.contains("uniform int u_srgb_to_linear"));
        assertTrue(GlSurfaceTextureFallback.FRAGMENT_SHADER.contains("srgbToLinear"));
        assertTrue(GlSurfaceTextureFallback.FRAGMENT_SHADER.contains("0.04045"));
    }

    @Test
    public void slimBarRendererFormatsAllSixSlots() {
        assertEquals("Size", OpenXrBarRenderer.formatSlotTitle(OpenXrScreenBridge.BAR_SIZE, false));
        assertEquals("Distance", OpenXrBarRenderer.formatSlotTitle(OpenXrScreenBridge.BAR_DISTANCE, false));
        assertEquals("Curve", OpenXrBarRenderer.formatSlotTitle(OpenXrScreenBridge.BAR_CURVE, false));
        assertEquals("Dark", OpenXrBarRenderer.formatSlotTitle(OpenXrScreenBridge.BAR_ROOM_DARK, false));
        assertEquals("Room", OpenXrBarRenderer.formatSlotTitle(OpenXrScreenBridge.BAR_ROOM_DARK, true));
        assertEquals("Recenter", OpenXrBarRenderer.formatSlotTitle(OpenXrScreenBridge.BAR_RECENTER, false));
        assertEquals("Exit", OpenXrBarRenderer.formatSlotTitle(OpenXrScreenBridge.BAR_EXIT, false));

        assertEquals("2.6 m", OpenXrBarRenderer.formatSlotValue(OpenXrScreenBridge.BAR_SIZE, 260, 250, 35, false));
        assertEquals("2.5 m", OpenXrBarRenderer.formatSlotValue(OpenXrScreenBridge.BAR_DISTANCE, 260, 250, 35, false));
        assertEquals("35%", OpenXrBarRenderer.formatSlotValue(OpenXrScreenBridge.BAR_CURVE, 260, 250, 35, false));
        assertEquals("Flat", OpenXrBarRenderer.formatSlotValue(OpenXrScreenBridge.BAR_CURVE, 260, 250, 0, false));
        assertEquals("Passthrough", OpenXrBarRenderer.formatSlotValue(OpenXrScreenBridge.BAR_ROOM_DARK, 260, 250, 35, true));
        assertEquals("Theater", OpenXrBarRenderer.formatSlotValue(OpenXrScreenBridge.BAR_ROOM_DARK, 260, 250, 35, false));
    }

    @Test
    public void headsetControllerFilterDistinguishesBuiltInXrControllersFromExternalGamepads() {
        // Built-in Quest / Valve Frame controllers must NOT count as external gamepads (H4).
        assertTrue(OpenXrBigScreenActivity.isBuiltInHeadsetController(0x2833, "Meta Touch Plus"));
        assertTrue(OpenXrBigScreenActivity.isBuiltInHeadsetController(0x0000, "Quest 3 Controller"));
        assertTrue(OpenXrBigScreenActivity.isBuiltInHeadsetController(0x0000, "Oculus Touch"));
        assertTrue(OpenXrBigScreenActivity.isBuiltInHeadsetController(0x28DE, "Valve Frame Controller"));

        // Paired Xbox, DualSense, Switch Pro, and Valve Steam Controller MUST count as external!
        assertFalse(OpenXrBigScreenActivity.isBuiltInHeadsetController(0x045E, "Xbox Wireless Controller"));
        assertFalse(OpenXrBigScreenActivity.isBuiltInHeadsetController(0x054C, "DualSense Wireless Controller"));
        assertFalse(OpenXrBigScreenActivity.isBuiltInHeadsetController(0x057E, "Pro Controller"));
        assertFalse(OpenXrBigScreenActivity.isBuiltInHeadsetController(0x28DE, "Steam Controller"));
    }

    @Test
    public void serverHelperBigScreenCheckSafelyHandlesNullContext() {
        assertNull(ServerHelper.headsetBigScreenLabel(null));
        assertFalse(ServerHelper.isHeadsetBigScreenAvailable(null));
    }

    @Test
    public void headsetDiagnosticsRecordsFactsWithoutOverRedactingToData() {
        String fullProbeAndSession =
                "# Nightjar Headset Probe (no personal data)\n"
                        + "api_level: 34\n"
                        + "runtime: Meta Quest OpenXR\n"
                        + "path: direct_surface\n"
                        + "ready_reached: true\n"
                        + "gles_image_released: false\n"
                        + "adv android_instance: true\n"
                        + "adv opengl_es: true\n"
                        + "adv surface_swapchain: true\n"
                        + "adv fb_surface_create: true\n"
                        + "adv cylinder_layer: true\n"
                        + "adv fb_passthrough: true\n"
                        + "adv fb_refresh_rate: true\n"
                        + "quad_frames: 15\n"
                        + "cylinder_frames: 15\n"
                        + "virtual_display: true\n"
                        + "presentation_shown: true\n"
                        + "refresh_hz: 90.0 Hz\n"
                        + "extensions: surface_swapchain, fb_surface_create, cylinder, fb_passthrough, fb_refresh_rate\n"
                        + "frames_submitted: 120\n"
                        + "frames_late: 1\n"
                        + "failure: none";
        ProblemReport.setHeadsetDiagnostics(fullProbeAndSession);
        try {
            java.lang.reflect.Method m = ProblemReport.class.getDeclaredMethod("headsetDiagnosticsSection");
            m.setAccessible(true);
            String section = (String) m.invoke(null);
            assertTrue(section.contains("Headset (OpenXR) diagnostics:"));
            assertTrue(section.contains("runtime: Meta Quest OpenXR"));
            assertTrue(section.contains("path: direct_surface"));
            assertTrue(section.contains("adv surface_swapchain: true"));
            assertTrue(section.contains("adv fb_surface_create: true"));
            assertTrue(section.contains("adv cylinder_layer: true"));
            assertTrue(section.contains("virtual_display: true"));
            assertTrue(section.contains("presentation_shown: true"));
            assertTrue(section.contains("refresh_hz: 90.0 Hz"));
            assertTrue(section.contains("frames_late: 1"));
            assertFalse("H1 regression: RedactedLog turned a headset line into [data]:\n" + section,
                    section.contains("[data]"));

            // Verify sensitive details (IP addresses and file paths) are still redacted cleanly.
            String redactedErr = OpenXrProbeActivity.redactMultiline(
                    "failure: cannot open /data/user/0/foo from 192.168.1.42");
            assertFalse(redactedErr.contains("192.168.1.42"));
            assertFalse(redactedErr.contains("/data/user/0/foo"));
        } catch (Exception e) {
            throw new AssertionError(e);
        } finally {
            ProblemReport.setHeadsetDiagnostics("");
        }
    }
}
