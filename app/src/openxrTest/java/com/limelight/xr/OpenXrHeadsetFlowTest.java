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
    public void wakeCoordinatorHandlesSleepWakeDropInPlaceReconnectAndLeave() {
        OpenXrWakeCoordinator wc = new OpenXrWakeCoordinator();
        assertEquals(OpenXrWakeCoordinator.State.LIVE, wc.state());
        assertFalse(wc.isRecovering());

        // 1. Short sleep (5 s): duplicate sleep & duplicate wake are both deduplicated cleanly.
        assertEquals(OpenXrWakeCoordinator.Action.PARK_FOR_SLEEP, wc.onSleep());
        assertEquals(OpenXrWakeCoordinator.Action.NONE, wc.onSleep());
        assertEquals(OpenXrWakeCoordinator.Action.REQUEST_SURFACE_RECREATE, wc.onWake(1000L));
        int gen1 = wc.generation();
        assertEquals("Duplicate wake while recreating must be ignored",
                OpenXrWakeCoordinator.Action.NONE, wc.onWake(1050L));
        assertEquals(OpenXrWakeCoordinator.Action.REATTACH_DECODER, wc.onSurfaceRecreated(gen1, true, 100, 0, 1100L));
        assertEquals(OpenXrWakeCoordinator.State.REATTACHING, wc.state());
        assertEquals(OpenXrWakeCoordinator.Action.NONE, wc.onTick(gen1, 100, 0, 1500L, true));
        assertEquals(OpenXrWakeCoordinator.Action.RECOVERED_TO_LIVE, wc.onTick(gen1, 101, 0, 1600L, true));
        assertEquals(OpenXrWakeCoordinator.State.LIVE, wc.state());

        // 2. Rapid double sleep: stale surface callback & stale poll ticks are ignored.
        assertEquals(OpenXrWakeCoordinator.Action.PARK_FOR_SLEEP, wc.onSleep());
        assertEquals(OpenXrWakeCoordinator.Action.REQUEST_SURFACE_RECREATE, wc.onWake(5000L));
        int staleGen = wc.generation();
        assertEquals(OpenXrWakeCoordinator.Action.PARK_FOR_SLEEP, wc.onSleep());
        assertEquals(OpenXrWakeCoordinator.Action.NONE, wc.onSurfaceRecreated(staleGen, true, 200, 0, 5100L));
        assertEquals(OpenXrWakeCoordinator.Action.REQUEST_SURFACE_RECREATE, wc.onWake(5200L));
        int gen2 = wc.generation();
        assertEquals(OpenXrWakeCoordinator.Action.REATTACH_DECODER, wc.onSurfaceRecreated(gen2, true, 205, 0, 5250L));
        assertEquals(OpenXrWakeCoordinator.Action.NONE, wc.onTick(staleGen, 210, 0, 5300L, true));
        assertEquals(OpenXrWakeCoordinator.Action.RECOVERED_TO_LIVE, wc.onTick(gen2, 206, 0, 5350L, true));
        assertEquals(OpenXrWakeCoordinator.State.LIVE, wc.state());

        // 3. Stream drops while asleep -> wake -> fresh surface -> in-place reconnect + retry -> live!
        assertEquals(OpenXrWakeCoordinator.Action.PARK_FOR_SLEEP, wc.onSleep());
        assertEquals(OpenXrWakeCoordinator.Action.STOP_DEAD_STREAM, wc.onStreamEnded(10_000L));
        assertEquals(OpenXrWakeCoordinator.State.SLEEPING, wc.state());
        assertEquals(OpenXrWakeCoordinator.Action.REQUEST_SURFACE_RECREATE, wc.onWake(12_000L));
        int gen3 = wc.generation();
        assertEquals(OpenXrWakeCoordinator.Action.START_IN_PLACE_RECONNECT,
                wc.onSurfaceRecreated(gen3, true, 300, 0, 12_100L));
        assertEquals(OpenXrWakeCoordinator.State.RECONNECTING, wc.state());
        // Host still restarting: stageFailed schedules an in-place retry without leaving!
        assertEquals(OpenXrWakeCoordinator.Action.SCHEDULE_IN_PLACE_RETRY, wc.onStreamEnded(12_500L));
        int gen3b = wc.generation();
        assertEquals(OpenXrWakeCoordinator.State.RECONNECTING, wc.state());
        assertEquals(OpenXrWakeCoordinator.Action.RECOVERED_TO_LIVE, wc.onTick(gen3b, 1, 0, 14_000L, true));
        assertEquals(OpenXrWakeCoordinator.State.LIVE, wc.state());

        // 4. Live stream drop recreates swapchain Surface first, then reconnects in-place.
        assertEquals(OpenXrWakeCoordinator.Action.REQUEST_SURFACE_RECREATE, wc.onStreamEnded(20_000L));
        int genLiveDrop = wc.generation();
        assertEquals(OpenXrWakeCoordinator.Action.START_IN_PLACE_RECONNECT,
                wc.onSurfaceRecreated(genLiveDrop, true, 350, 0, 20_100L));
        assertEquals(OpenXrWakeCoordinator.Action.RECOVERED_TO_LIVE, wc.onTick(genLiveDrop, 1, 0, 20_600L, true));

        // 5. Reattach watchdog (2.5 s) escalates to in-place reconnect (no second Activity).
        assertEquals(OpenXrWakeCoordinator.Action.PARK_FOR_SLEEP, wc.onSleep());
        assertEquals(OpenXrWakeCoordinator.Action.REQUEST_SURFACE_RECREATE, wc.onWake(30_000L));
        int gen4 = wc.generation();
        assertEquals(OpenXrWakeCoordinator.Action.REATTACH_DECODER, wc.onSurfaceRecreated(gen4, true, 400, 0, 30_100L));
        assertEquals(OpenXrWakeCoordinator.Action.START_IN_PLACE_RECONNECT,
                wc.onTick(gen4, 400, 0, 30_100L + OpenXrWakeCoordinator.REATTACH_WATCHDOG_MS, true));
        assertEquals(OpenXrWakeCoordinator.State.RECONNECTING, wc.state());

        // 6. Leave during Reconnecting cancels cleanly and ignores all subsequent events.
        wc.onLeave();
        assertEquals(OpenXrWakeCoordinator.State.EXITED, wc.state());
        assertEquals(OpenXrWakeCoordinator.Action.NONE, wc.onSleep());
        assertEquals(OpenXrWakeCoordinator.Action.NONE, wc.onWake(40_000L));
        assertEquals(OpenXrWakeCoordinator.Action.NONE, wc.onStreamEnded(40_100L));
    }

    @Test
    public void glesFallbackReconnectWaitsForFrameBeyondPreDropBaseline() {
        OpenXrWakeCoordinator wc = new OpenXrWakeCoordinator();
        // On GLES fallback, glesFramesDrawn is a session-lifetime counter (already 500 before drop).
        assertEquals(OpenXrWakeCoordinator.Action.PARK_FOR_SLEEP, wc.onSleep());
        assertEquals(OpenXrWakeCoordinator.Action.STOP_DEAD_STREAM, wc.onStreamEnded(1000L));
        assertEquals(OpenXrWakeCoordinator.Action.REQUEST_SURFACE_RECREATE, wc.onWake(2000L));
        int gen = wc.generation();
        assertEquals(OpenXrWakeCoordinator.Action.START_IN_PLACE_RECONNECT,
                wc.onSurfaceRecreated(gen, true, 500, 500, 2100L));
        // Stream reports connected while GLES counter is still 500: must keep showing "Reconnecting".
        assertEquals(OpenXrWakeCoordinator.Action.NONE, wc.onTick(gen, 500, 500, 2200L, true));
        assertEquals(OpenXrWakeCoordinator.State.RECONNECTING, wc.state());
        // Only clears once a brand-new post-reconnect GLES frame (501) is drawn.
        assertEquals(OpenXrWakeCoordinator.Action.RECOVERED_TO_LIVE, wc.onTick(gen, 501, 500, 2300L, true));
        assertEquals(OpenXrWakeCoordinator.State.LIVE, wc.state());

        // Escalation from REATTACHING -> RECONNECTING on GLES fallback also snapshots baseline (501).
        assertEquals(OpenXrWakeCoordinator.Action.PARK_FOR_SLEEP, wc.onSleep());
        assertEquals(OpenXrWakeCoordinator.Action.REQUEST_SURFACE_RECREATE, wc.onWake(5000L));
        int gen2 = wc.generation();
        assertEquals(OpenXrWakeCoordinator.Action.REATTACH_DECODER,
                wc.onSurfaceRecreated(gen2, true, 501, 501, 5100L));
        assertEquals(OpenXrWakeCoordinator.Action.START_IN_PLACE_RECONNECT,
                wc.onTick(gen2, 501, 501, 5100L + OpenXrWakeCoordinator.REATTACH_WATCHDOG_MS, true));
        int gen2b = wc.generation();
        assertEquals(OpenXrWakeCoordinator.Action.NONE, wc.onTick(gen2b, 501, 501, 8000L, true));
        assertEquals(OpenXrWakeCoordinator.Action.RECOVERED_TO_LIVE, wc.onTick(gen2b, 502, 501, 8100L, true));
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
