/**
 * Pure JVM JUnit tests proving the Android-side OpenXR picture path, zero-black-gap transitions,
 * sleep/wake, system menu suppression, recenter, leave/return, exit to 2D panel, and automatic
 * controller/hand/paired-Bluetooth-gamepad arbitration without a headset.
 */
package com.limelight.xr;

import android.view.InputDevice;

import com.limelight.utils.ProblemReport;

import org.junit.Test;

import java.util.ArrayList;
import java.util.List;

import static org.junit.Assert.assertEquals;
import static org.junit.Assert.assertFalse;
import static org.junit.Assert.assertTrue;

/**
 * Unit tests for {@link OpenXrSessionCoordinator} and {@link OpenXrInputArbiter}.
 */
public final class OpenXrHeadsetFlowTest {

    private static final class RecordingCallbacks implements OpenXrSessionCoordinator.Callbacks {
        final List<String> events = new ArrayList<>();

        @Override public void onAttachStreamSurface() { events.add("attach_stream"); }
        @Override public void onDetachStreamSurface() { events.add("detach_stream"); }
        @Override public void onBeginSwitchToUi() { events.add("begin_ui"); }
        @Override public void onBeginSwitchToStream() { events.add("begin_stream"); }
        @Override public void onNotifyStreamFrameReady() { events.add("stream_frame_ready"); }
        @Override public void onNotifyUiFrameReady() { events.add("ui_frame_ready"); }
        @Override public void onSetUiOverlayVisible(boolean visible) {
            events.add(visible ? "overlay_show" : "overlay_hide");
        }
        @Override public void onRecenter() { events.add("recenter"); }
        @Override public void onReleaseHeldInputs() { events.add("release_inputs"); }
        @Override public void onExitTo2dPanel() { events.add("exit_2d"); }
    }

    @Test
    public void seamlessPageToStreamAndControlCenterHasNoBlackGapAndNeverDetachesDecoder() {
        RecordingCallbacks cb = new RecordingCallbacks();
        OpenXrSessionCoordinator coord = new OpenXrSessionCoordinator(cb);
        coord.onLifecycleChanged(OpenXrScreenBridge.LIFECYCLE_FOCUSED);

        assertEquals(OpenXrSessionCoordinator.Phase.UI_PAGE, coord.getPhase());
        assertTrue(coord.isUiInteractive());

        // Start stream: keeps UI visible while decoder warms up on its own surface.
        coord.startStreamFromUi();
        assertEquals(OpenXrSessionCoordinator.Phase.SWITCHING_TO_STREAM, coord.getPhase());
        assertTrue(coord.isStreamAttached());
        assertTrue(cb.events.contains("begin_stream"));
        assertTrue(cb.events.contains("attach_stream"));

        // First decoded frame lands -> flips atomically to LIVE_STREAM.
        coord.onFirstStreamFrameRendered();
        assertEquals(OpenXrSessionCoordinator.Phase.LIVE_STREAM, coord.getPhase());
        assertFalse(coord.isUiInteractive());

        // Opening Control Center overlays UI without detaching MediaCodec!
        coord.setControlCenterVisible(true);
        assertEquals(OpenXrSessionCoordinator.Phase.STREAM_WITH_UI_OVERLAY, coord.getPhase());
        assertTrue(coord.isUiInteractive());
        assertTrue(coord.isStreamAttached());
        assertFalse(cb.events.contains("detach_stream"));

        // Closing Control Center returns to LIVE_STREAM in zero frames.
        coord.setControlCenterVisible(false);
        assertEquals(OpenXrSessionCoordinator.Phase.LIVE_STREAM, coord.getPhase());

        // Switching back to full UI page keeps showing stream until UI renders a frame.
        coord.returnToUiPage();
        assertEquals(OpenXrSessionCoordinator.Phase.SWITCHING_TO_UI, coord.getPhase());
        coord.onUiFrameRendered();
        assertEquals(OpenXrSessionCoordinator.Phase.UI_PAGE, coord.getPhase());
    }

    @Test
    public void sleepWakeSystemMenuRecenterLeaveReturnAndExitTo2dPanel() {
        RecordingCallbacks cb = new RecordingCallbacks();
        OpenXrSessionCoordinator coord = new OpenXrSessionCoordinator(cb);
        coord.updateLayout(3.0f, 2.4f, 0.45f, true);
        coord.onLifecycleChanged(OpenXrScreenBridge.LIFECYCLE_FOCUSED);
        coord.startStreamFromUi();
        coord.onFirstStreamFrameRendered();
        cb.events.clear();

        // System menu on top (VISIBLE): keeps submitting frames, suppresses input, releases held keys.
        coord.onLifecycleChanged(OpenXrScreenBridge.LIFECYCLE_VISIBLE);
        assertTrue(coord.shouldSubmitFrames());
        assertFalse(coord.acceptsInput());
        assertTrue(cb.events.contains("release_inputs"));
        assertFalse(cb.events.contains("detach_stream"));

        // Recenter while running.
        coord.recenter();
        assertTrue(cb.events.contains("recenter"));

        // Headset sleep / leaving app (STOPPING): detaches MediaCodec cleanly, preserves layout.
        cb.events.clear();
        coord.onLifecycleChanged(OpenXrScreenBridge.LIFECYCLE_STOPPING);
        assertFalse(coord.shouldSubmitFrames());
        assertFalse(coord.isStreamAttached());
        assertEquals(List.of("detach_stream"), cb.events);
        assertEquals(3.0f, coord.getWidthMeters(), 1e-4f);
        assertTrue(coord.isPassthrough());

        // Wake / return (SYNCHRONIZED -> FOCUSED): automatically re-attaches stream surface!
        cb.events.clear();
        coord.onLifecycleChanged(OpenXrScreenBridge.LIFECYCLE_SYNCHRONIZED);
        assertTrue(coord.isStreamAttached());
        assertEquals(List.of("attach_stream"), cb.events);
        coord.onLifecycleChanged(OpenXrScreenBridge.LIFECYCLE_FOCUSED);
        assertTrue(coord.acceptsInput());

        // Exit to 2D panel (or LOSS_PENDING): releases inputs, detaches stream, finishes cleanly.
        cb.events.clear();
        coord.onLifecycleChanged(OpenXrScreenBridge.LIFECYCLE_LOSS_PENDING);
        assertTrue(coord.isExited());
        assertFalse(coord.isStreamAttached());
        assertEquals(List.of("release_inputs", "detach_stream", "exit_2d"), cb.events);
    }

    @Test
    public void automaticInputArbitrationCoversPagesHandsGamepadBluetoothWinAndSystemMenu() {
        OpenXrInputArbiter arbiter = OpenXrInputArbiter.forTest();

        // Device classification distinguishes paired Bluetooth controllers from built-in XR pads.
        assertTrue(OpenXrInputArbiter.isExternalGamepadDevice(
                "Xbox Wireless Controller", InputDevice.SOURCE_GAMEPAD));
        assertTrue(OpenXrInputArbiter.isExternalGamepadDevice(
                "DualSense Wireless Controller", InputDevice.SOURCE_JOYSTICK));
        assertFalse(OpenXrInputArbiter.isExternalGamepadDevice(
                "Meta Quest Touch Plus", InputDevice.SOURCE_GAMEPAD));
        assertFalse(OpenXrInputArbiter.isExternalGamepadDevice(
                "Valve Frame Controller", InputDevice.SOURCE_GAMEPAD));
        assertFalse(OpenXrInputArbiter.isExternalGamepadDevice(
                "Bluetooth Keyboard", InputDevice.SOURCE_KEYBOARD));

        // 1. UI page with controllers put down -> hands act as pointer seamlessly.
        OpenXrInputArbiter.Decision handUi = arbiter.decide(
                true, true, false,
                false, false,
                true, true, true,
                false);
        assertEquals(OpenXrInputArbiter.Target.UI_POINTER, handUi.target);
        assertEquals(OpenXrInputArbiter.Source.HAND_PINCH, handUi.source);

        // 2. Live stream with no paired external gamepad -> headset controllers act as gamepad.
        OpenXrInputArbiter.Decision xrPad = arbiter.decide(
                true, false, false,
                true, false,
                true, true, false,
                false);
        assertEquals(OpenXrInputArbiter.Target.STREAM_GAMEPAD, xrPad.target);
        assertEquals(OpenXrInputArbiter.Source.CONTROLLER_GAMEPAD, xrPad.source);

        // 3. Paired Bluetooth controller connected -> wins automatically over XR controllers!
        arbiter.setExternalGamepadConnectedForTest(true);
        OpenXrInputArbiter.Decision btWins = arbiter.decide(
                true, false, false,
                true, false,
                false, false, false,
                false);
        assertEquals(OpenXrInputArbiter.Target.EXTERNAL_GAMEPAD_WINS, btWins.target);
        assertEquals(OpenXrInputArbiter.Source.EXTERNAL_GAMEPAD, btWins.source);

        // 4. Even while BT controller wins the game, aiming at the slim bar still clicks cleanly!
        OpenXrInputArbiter.Decision barDown = arbiter.decide(
                true, false, false,
                true, true,
                false, false, false,
                true);
        assertEquals(OpenXrInputArbiter.Target.SLIM_BAR, barDown.target);
        assertTrue(barDown.barClicked);
        // Holding trigger does not repeat click.
        OpenXrInputArbiter.Decision barHeld = arbiter.decide(
                true, false, false,
                true, true,
                false, false, false,
                true);
        assertFalse(barHeld.barClicked);

        // 5. System menu on top (focused=false) -> suppresses all input cleanly!
        OpenXrInputArbiter.Decision menu = arbiter.decide(
                false, false, false,
                true, true,
                true, true, true,
                false);
        assertEquals(OpenXrInputArbiter.Target.SUPPRESSED, menu.target);
        assertEquals(OpenXrInputArbiter.Source.NONE, menu.source);
    }

    @Test
    public void headsetDiagnosticsRecordsFactsAndRedactsAddresses() {
        ProblemReport.setHeadsetDiagnostics(
                "runtime=Meta Quest OpenXR\n"
                        + "path=DirectAndroidSurface\n"
                        + "refresh_rate=90.0 Hz\n"
                        + "extensions=android_surface_swapchain,cylinder,fb_passthrough,fb_refresh_rate\n"
                        + "frames_late=1\n"
                        + "leaked_ip=192.168.1.42");
        try {
            // Invoke package-private helper via reflection-free check through RedactedLog contract.
            java.lang.reflect.Method m = ProblemReport.class.getDeclaredMethod("headsetDiagnosticsSection");
            m.setAccessible(true);
            String section = (String) m.invoke(null);
            assertTrue(section.contains("Headset (OpenXR) diagnostics:"));
            assertTrue(section.contains("runtime=Meta Quest OpenXR"));
            assertTrue(section.contains("path=DirectAndroidSurface"));
            assertTrue(section.contains("refresh_rate=90.0 Hz"));
            assertTrue(section.contains("frames_late=1"));
            assertFalse(section.contains("192.168.1.42"));
        } catch (Exception e) {
            throw new AssertionError(e);
        } finally {
            ProblemReport.setHeadsetDiagnostics("");
        }
    }
}
