/**
 * Pure JVM JUnit tests covering the Android-side OpenXR invariants and regression fixes:
 * - Shutdown ordering: OpenXR swapchain/surface/EGL cannot close before MediaCodec detaches
 * - Slim bar orientation: GLES bitmap upload flips rows so top/bottom match OpenGL v=0..1 upright
 * - GLES fallback pacing: duplicate SurfaceTexture timestamp never acquires/releases a swapchain image
 * - H1/H6: zero {@code [data]} over-redaction in {@code ProblemReport} and full path/IP redaction
 * - C4: GLES fallback fragment shader includes exact sRGB-to-linear transfer gated by uniform
 * - C6: slim 6-button bar labels and live values match Rust {@code bar.rs} slots
 * - H4: built-in headset controller filter separates Quest/Valve Frame controllers from Xbox/DualSense
 */
package com.limelight.xr;

import com.limelight.BuildConfig;
import com.limelight.preferences.PreferenceConfiguration;
import com.limelight.update.UpdateFlow;
import com.limelight.utils.ProblemReport;
import com.limelight.utils.ServerHelper;

import org.junit.Test;

import java.util.ArrayList;
import java.util.Arrays;
import java.util.Collections;
import java.util.List;
import java.util.concurrent.CountDownLatch;
import java.util.concurrent.TimeUnit;
import java.util.concurrent.atomic.AtomicInteger;

import static org.junit.Assert.assertEquals;
import static org.junit.Assert.assertFalse;
import static org.junit.Assert.assertNull;
import static org.junit.Assert.assertTrue;

/**
 * Focused unit tests for the opt-in OpenXR Android layer.
 */
public final class OpenXrHeadsetFlowTest {

    @Test
    public void xrExitWaitsForDecoderDetachBeforeClosingSwapchainAndEgl() throws Exception {
        List<String> events = Collections.synchronizedList(new ArrayList<>());
        CountDownLatch exitRequested = new CountDownLatch(1);
        CountDownLatch decoderDetached = new CountDownLatch(1);
        CountDownLatch renderDone = new CountDownLatch(1);

        Thread renderWorker = new Thread(() -> {
            OpenXrScreenHost.runShutdownSequence(
                    true,
                    decoderDetached,
                    2000L,
                    () -> {
                        events.add("xr_exit_requested");
                        exitRequested.countDown();
                    },
                    () -> events.add("bridge_closed"),
                    () -> events.add("surface_cleaned"),
                    () -> events.add("egl_released"));
            renderDone.countDown();
        }, "test-xr-render");
        renderWorker.start();

        assertTrue("XR render thread must request Activity exit first",
                exitRequested.await(1L, TimeUnit.SECONDS));
        // Give the worker thread time to prove it blocks instead of racing ahead to closeBridge().
        Thread.sleep(50L);
        assertEquals("Swapchain/EGL must NOT close while MediaCodec is still attached",
                Collections.singletonList("xr_exit_requested"), new ArrayList<>(events));

        events.add("decoder_detached");
        decoderDetached.countDown();
        assertTrue("Render thread must finish teardown once decoder detaches",
                renderDone.await(1L, TimeUnit.SECONDS));

        assertEquals(
                Arrays.asList(
                        "xr_exit_requested",
                        "decoder_detached",
                        "bridge_closed",
                        "surface_cleaned",
                        "egl_released"),
                new ArrayList<>(events));
    }

    @Test
    public void slimBarGlesFlipTurnsTopDownBitmapIntoBottomUpGlesRows() {
        // Asymmetric 2x4 RGBA image: top two rows are bright red (title), bottom two are blue (value).
        int w = 2;
        int h = 4;
        byte[] topPx = {(byte) 0xFF, 0x10, 0x20, (byte) 0xFF};
        byte[] botPx = {0x30, 0x40, (byte) 0xEE, (byte) 0xFF};
        byte[] rgba = new byte[w * h * 4];
        for (int y = 0; y < h; y++) {
            byte[] src = y < 2 ? topPx : botPx;
            for (int x = 0; x < w; x++) {
                System.arraycopy(src, 0, rgba, (y * w + x) * 4, 4);
            }
        }

        OpenXrBarRenderer.flipRgbaRowsVertically(rgba, w, h);

        // OpenGL row 0 (v=0, bottom of OpenXR quad) must now hold the bottom blue band,
        // and OpenGL row h-1 (v=1, top of OpenXR quad) must hold the top red band.
        int row0Off = 0;
        int rowTopOff = (h - 1) * w * 4;
        assertEquals("GL v=0 bottom row must hold bottom band R", botPx[0], rgba[row0Off]);
        assertEquals("GL v=0 bottom row must hold bottom band B", botPx[2], rgba[row0Off + 2]);
        assertEquals("GL v=1 top row must hold top band R", topPx[0], rgba[rowTopOff]);
        assertEquals("GL v=1 top row must hold top band B", topPx[2], rgba[rowTopOff + 2]);
    }

    @Test
    public void glesFallbackNeverAcquiresOrReleasesOnDuplicateTimestamp() {
        GlSurfaceTextureFallback.TimestampGate gate = new GlSurfaceTextureFallback.TimestampGate();
        AtomicInteger acquires = new AtomicInteger();
        AtomicInteger blits = new AtomicInteger();
        AtomicInteger clears = new AtomicInteger();
        AtomicInteger releases = new AtomicInteger();
        boolean seeded = false;

        // Frame 1: fresh decoded timestamp 1000 -> latch -> acquire -> blit -> release.
        seeded = OpenXrScreenHost.stepGlesVideoFrame(
                () -> gate.accept(1000L),
                seeded,
                () -> { acquires.incrementAndGet(); return 7; },
                tex -> blits.incrementAndGet(),
                tex -> clears.incrementAndGet(),
                releases::incrementAndGet);
        assertTrue(seeded);
        assertEquals(1, acquires.get());
        assertEquals(1, blits.get());
        assertEquals(1, releases.get());

        // Frame 2: duplicate timestamp 1000 -> rejected BEFORE acquire, zero unwritten releases.
        seeded = OpenXrScreenHost.stepGlesVideoFrame(
                () -> gate.accept(1000L),
                seeded,
                () -> { acquires.incrementAndGet(); return 8; },
                tex -> blits.incrementAndGet(),
                tex -> clears.incrementAndGet(),
                releases::incrementAndGet);
        assertEquals("Duplicate timestamp must NOT acquire a swapchain image", 1, acquires.get());
        assertEquals("Duplicate timestamp must NOT release an unwritten image", 1, releases.get());
        assertEquals(1, blits.get());
        assertEquals(0, clears.get());

        // Frame 3: fresh timestamp 2000 -> acquires, blits, releases cleanly.
        OpenXrScreenHost.stepGlesVideoFrame(
                () -> gate.accept(2000L),
                seeded,
                () -> { acquires.incrementAndGet(); return 9; },
                tex -> blits.incrementAndGet(),
                tex -> clears.incrementAndGet(),
                releases::incrementAndGet);
        assertEquals(2, acquires.get());
        assertEquals(2, blits.get());
        assertEquals(2, releases.get());
    }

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
        assertEquals("Reconnecting", OpenXrBarRenderer.formatReconnectingTitle());
    }

    @Test
    public void wakeCoordinatorHandlesShortSleepLongSleepDoubleSleepAndLeave() {
        OpenXrWakeCoordinator wc = new OpenXrWakeCoordinator();
        assertEquals(OpenXrWakeCoordinator.State.LIVE, wc.state());
        assertFalse(wc.isReconnecting());

        // 1. Short sleep (5 s): sleep -> wake shows Reconnecting -> first rendered frame clears it.
        wc.onSleep();
        assertEquals(OpenXrWakeCoordinator.State.SLEEPING, wc.state());
        int gen1 = wc.onWakeStart(100, 1000L);
        assertEquals(OpenXrWakeCoordinator.State.RECONNECTING, wc.state());
        assertTrue(wc.isReconnecting());
        assertEquals(OpenXrWakeCoordinator.Action.NONE, wc.onWakeTick(gen1, 100, 1500L, true));
        assertEquals(OpenXrWakeCoordinator.Action.RECOVERED_TO_LIVE, wc.onWakeTick(gen1, 101, 1600L, true));
        assertEquals(OpenXrWakeCoordinator.State.LIVE, wc.state());
        assertFalse(wc.isReconnecting());

        // 2. Rapid double sleep (sleep -> wake -> sleep -> wake): stale wake gen is ignored.
        wc.onSleep();
        int gen2a = wc.onWakeStart(200, 5000L);
        wc.onSleep();
        assertEquals(OpenXrWakeCoordinator.Action.NONE, wc.onWakeTick(gen2a, 205, 5100L, true));
        int gen2b = wc.onWakeStart(205, 5200L);
        assertTrue(gen2b > gen2a);
        assertEquals(OpenXrWakeCoordinator.Action.NONE, wc.onWakeTick(gen2a, 210, 5300L, true));
        assertEquals(OpenXrWakeCoordinator.State.RECONNECTING, wc.state());
        assertEquals(OpenXrWakeCoordinator.Action.RECOVERED_TO_LIVE, wc.onWakeTick(gen2b, 206, 5400L, true));
        assertEquals(OpenXrWakeCoordinator.State.LIVE, wc.state());

        // 3. Long sleep (60 s) where no post-wake frame arrives: escalates once after watchdog timeout.
        wc.onSleep();
        int gen3 = wc.onWakeStart(300, 65_000L);
        assertEquals(OpenXrWakeCoordinator.Action.NONE, wc.onWakeTick(gen3, 300, 67_000L, true));
        assertEquals(OpenXrWakeCoordinator.Action.ESCALATE_FULL_RECONNECT,
                wc.onWakeTick(gen3, 300, 65_000L + OpenXrWakeCoordinator.RECONNECT_WATCHDOG_MS, true));
        assertEquals("Escalation fires at most once per wake",
                OpenXrWakeCoordinator.Action.NONE,
                wc.onWakeTick(gen3, 300, 70_000L, true));

        // 4. Long sleep where stream already disconnected: escalates immediately on first tick.
        wc.onSleep();
        int gen4 = wc.onWakeStart(300, 80_000L);
        assertEquals(OpenXrWakeCoordinator.Action.ESCALATE_FULL_RECONNECT,
                wc.onWakeTick(gen4, 300, 80_100L, false));

        // 5. Leave after/during wake cancels pending state cleanly.
        wc.onLeave();
        assertEquals(OpenXrWakeCoordinator.State.EXITED, wc.state());
        assertEquals(OpenXrWakeCoordinator.Action.NONE, wc.onWakeTick(gen4, 305, 80_200L, true));
    }

    @Test
    public void headsetStreamSizeAvoidsSquarePerEyePanelsAndPreservesExplicitAspects() {
        // Near-square headset eye panels following screen resolution default to 16:9 (1920x1080).
        int[] androidXr = PreferenceConfiguration.resolveHeadsetStreamSize(2560, 2558, true);
        assertEquals(1920, androidXr[0]);
        assertEquals(1080, androidXr[1]);
        int[] quest3 = PreferenceConfiguration.resolveHeadsetStreamSize(2064, 2208, true);
        assertEquals(1920, quest3[0]);
        assertEquals(1080, quest3[1]);

        // Explicit 16:9, 16:10, 21:9, and 32:9 stream choices are honored verbatim.
        int[][] explicit = {{1920, 1080}, {2560, 1600}, {2560, 1080}, {3840, 1080}};
        for (int[] size : explicit) {
            int[] out = PreferenceConfiguration.resolveHeadsetStreamSize(size[0], size[1], false);
            assertEquals(size[0], out[0]);
            assertEquals(size[1], out[1]);
        }
    }

    @Test
    public void headsetControllerFilterDistinguishesBuiltInXrControllersFromExternalGamepads() {
        assertTrue(OpenXrBigScreenActivity.isBuiltInHeadsetController(0x2833, "Meta Touch Plus"));
        assertTrue(OpenXrBigScreenActivity.isBuiltInHeadsetController(0x0000, "Quest 3 Controller"));
        assertTrue(OpenXrBigScreenActivity.isBuiltInHeadsetController(0x0000, "Oculus Touch"));
        assertTrue(OpenXrBigScreenActivity.isBuiltInHeadsetController(0x28DE, "Valve Frame Controller"));

        assertFalse(OpenXrBigScreenActivity.isBuiltInHeadsetController(0x045E, "Xbox Wireless Controller"));
        assertFalse(OpenXrBigScreenActivity.isBuiltInHeadsetController(0x054C, "DualSense Wireless Controller"));
        assertFalse(OpenXrBigScreenActivity.isBuiltInHeadsetController(0x057E, "Pro Controller"));
        assertFalse(OpenXrBigScreenActivity.isBuiltInHeadsetController(0x28DE, "Steam Controller"));
    }

    @Test
    public void openxrBuildUsesDedicatedHeadsetApplicationIdAndUpdaterTrack() {
        assertTrue("Headset alpha must have its own applicationId (.headset)",
                BuildConfig.APPLICATION_ID.contains(".headset"));
        assertTrue("Headset alpha must use the headset-only updater track",
                UpdateFlow.isHeadsetAlphaBuild());
    }

    @Test
    public void serverHelperBigScreenCheckSafelyHandlesNullContext() {
        assertNull(ServerHelper.headsetBigScreenLabel(null));
        assertFalse(ServerHelper.isHeadsetBigScreenAvailable(null));
        List<CharSequence> labels = new ArrayList<>();
        List<Runnable> actions = new ArrayList<>();
        ServerHelper.addHeadsetBigScreenMenuItem(null, null, null, null, "test", labels, actions);
        assertTrue(labels.isEmpty() && actions.isEmpty());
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
            assertTrue(section.contains("virtual_display: true"));
            assertTrue(section.contains("presentation_shown: true"));
            assertTrue(section.contains("refresh_hz: 90.0 Hz"));
            assertTrue(section.contains("frames_late: 1"));
            assertFalse("H1 regression: RedactedLog turned a headset line into [data]:\n" + section,
                    section.contains("[data]"));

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
