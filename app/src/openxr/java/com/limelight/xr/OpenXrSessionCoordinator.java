/**
 * Pure-Java lifecycle and seamless presentation coordinator for Nightjar in a standalone headset.
 *
 * <p>Coordinates zero-black-gap transitions between real Nightjar pages ({@link OpenXrVirtualDisplayHost})
 * and the live stream ({@code MediaCodecDecoderRenderer}), plus headset sleep/wake, system menu
 * overlays ({@code VISIBLE} vs {@code FOCUSED}), recenter, leaving/returning, and clean exit back
 * to the 2D system panel.
 *
 * <p>Frame wait points (zero extra copy / zero extra queued frame by design):
 * <ol>
 *   <li>Network packet arrival and depacketization ({@code nightjar-core}).</li>
 *   <li>Hardware {@code MediaCodec} decode directly into the OpenXR swapchain surface
 *       ({@code XR_KHR_android_surface_swapchain} zero-copy) or into {@code SurfaceTexture} OES
 *       on runtimes without direct surface swapchains.</li>
 *   <li>Fallback-only single GPU OES-&gt;2D blit inside {@code xrWaitFrame}..{@code xrEndFrame}.</li>
 *   <li>OpenXR compositor {@code xrWaitFrame} fence and optical scanout at {@code predictedDisplayTime}.</li>
 * </ol>
 */
package com.limelight.xr;

/**
 * Deterministic state machine shared by {@link OpenXrBigScreenActivity} and JVM unit tests.
 */
public final class OpenXrSessionCoordinator {
    public enum Phase {
        UI_PAGE,
        SWITCHING_TO_STREAM,
        LIVE_STREAM,
        STREAM_WITH_UI_OVERLAY,
        SWITCHING_TO_UI
    }

    /** Side-effect hooks implemented by {@link OpenXrBigScreenActivity} (or mocked in unit tests). */
    public interface Callbacks {
        void onAttachStreamSurface();
        void onDetachStreamSurface();
        void onBeginSwitchToUi();
        void onBeginSwitchToStream();
        void onNotifyStreamFrameReady();
        void onNotifyUiFrameReady();
        void onSetUiOverlayVisible(boolean visible);
        void onRecenter();
        void onReleaseHeldInputs();
        void onExitTo2dPanel();
    }

    private final Callbacks callbacks;
    private Phase phase = Phase.UI_PAGE;
    private int lifecycleCode = OpenXrScreenBridge.LIFECYCLE_IDLE;
    private boolean streamAttached;
    private boolean hadStopping;
    private boolean exited;

    private float widthMeters = 2.6f;
    private float distanceMeters = 2.5f;
    private float curve = 0.35f;
    private boolean passthrough;

    public OpenXrSessionCoordinator(Callbacks callbacks) {
        this.callbacks = callbacks;
    }

    public Phase getPhase() {
        return phase;
    }

    public int getLifecycleCode() {
        return lifecycleCode;
    }

    public boolean isStreamAttached() {
        return streamAttached;
    }

    public boolean isExited() {
        return exited;
    }

    /** True while the runtime expects composition frames (including behind the system menu). */
    public boolean shouldSubmitFrames() {
        return !exited && (lifecycleCode == OpenXrScreenBridge.LIFECYCLE_SYNCHRONIZED
                || lifecycleCode == OpenXrScreenBridge.LIFECYCLE_VISIBLE
                || lifecycleCode == OpenXrScreenBridge.LIFECYCLE_FOCUSED);
    }

    /** True only when Nightjar has interactive focus (false while the system menu is on top). */
    public boolean acceptsInput() {
        return !exited && lifecycleCode == OpenXrScreenBridge.LIFECYCLE_FOCUSED;
    }

    /** True when the player is interacting with real Nightjar pages or Control Center overlay. */
    public boolean isUiInteractive() {
        return phase == Phase.UI_PAGE
                || phase == Phase.SWITCHING_TO_STREAM
                || phase == Phase.STREAM_WITH_UI_OVERLAY
                || phase == Phase.SWITCHING_TO_UI;
    }

    public float getWidthMeters() {
        return widthMeters;
    }

    public float getDistanceMeters() {
        return distanceMeters;
    }

    public float getCurve() {
        return curve;
    }

    public boolean isPassthrough() {
        return passthrough;
    }

    public void updateLayout(float widthMeters, float distanceMeters, float curve, boolean passthrough) {
        this.widthMeters = widthMeters;
        this.distanceMeters = distanceMeters;
        this.curve = curve;
        this.passthrough = passthrough;
    }

    /**
     * Starts switching from a Nightjar UI page to a live PC stream without a black gap: binds
     * {@code MediaCodec} onto the stream swapchain while keeping the UI page presented until
     * {@link #onFirstStreamFrameRendered()} fires.
     */
    public void startStreamFromUi() {
        if (exited) {
            return;
        }
        phase = Phase.SWITCHING_TO_STREAM;
        callbacks.onBeginSwitchToStream();
        if (!streamAttached) {
            streamAttached = true;
            callbacks.onAttachStreamSurface();
        }
    }

    /** Called by the decoder callback when the first live video frame lands on the stream surface. */
    public void onFirstStreamFrameRendered() {
        if (exited) {
            return;
        }
        callbacks.onNotifyStreamFrameReady();
        if (phase == Phase.SWITCHING_TO_STREAM) {
            phase = Phase.LIVE_STREAM;
        }
    }

    /**
     * Opens or closes real Nightjar Control Center over the live stream without detaching
     * {@code MediaCodec} or dropping video frames.
     */
    public void setControlCenterVisible(boolean visible) {
        if (exited) {
            return;
        }
        if (visible && (phase == Phase.LIVE_STREAM || phase == Phase.SWITCHING_TO_STREAM)) {
            phase = Phase.STREAM_WITH_UI_OVERLAY;
            callbacks.onSetUiOverlayVisible(true);
        } else if (!visible && phase == Phase.STREAM_WITH_UI_OVERLAY) {
            phase = Phase.LIVE_STREAM;
            callbacks.onSetUiOverlayVisible(false);
        }
    }

    /**
     * Switches from live stream back to full-screen Nightjar pages without a black gap: keeps the
     * last video frame visible until {@link #onUiFrameRendered()} confirms the UI page drew.
     */
    public void returnToUiPage() {
        if (exited) {
            return;
        }
        if (phase == Phase.LIVE_STREAM || phase == Phase.STREAM_WITH_UI_OVERLAY) {
            phase = Phase.SWITCHING_TO_UI;
            callbacks.onBeginSwitchToUi();
        } else {
            phase = Phase.UI_PAGE;
        }
    }

    /** Called once {@link OpenXrVirtualDisplayHost} has drawn a fresh Nightjar page frame. */
    public void onUiFrameRendered() {
        if (exited) {
            return;
        }
        callbacks.onNotifyUiFrameReady();
        if (phase == Phase.SWITCHING_TO_UI) {
            phase = Phase.UI_PAGE;
        }
    }

    /** Handles OpenXR session state changes (sleep/wake, system menu, leave/return, loss, exit). */
    public void onLifecycleChanged(int nextCode) {
        if (exited) {
            return;
        }
        int prev = lifecycleCode;
        lifecycleCode = nextCode;

        if (nextCode == OpenXrScreenBridge.LIFECYCLE_LOSS_PENDING
                || nextCode == OpenXrScreenBridge.LIFECYCLE_EXITING) {
            exitTo2dPanel();
            return;
        }

        if (prev == OpenXrScreenBridge.LIFECYCLE_FOCUSED
                && nextCode != OpenXrScreenBridge.LIFECYCLE_FOCUSED) {
            // System menu opened, sleep started, or leaving: release any held buttons/keys cleanly.
            callbacks.onReleaseHeldInputs();
        }

        if (nextCode == OpenXrScreenBridge.LIFECYCLE_STOPPING) {
            hadStopping = true;
            if (streamAttached) {
                streamAttached = false;
                callbacks.onDetachStreamSurface();
            }
            return;
        }

        if (hadStopping && (nextCode == OpenXrScreenBridge.LIFECYCLE_SYNCHRONIZED
                || nextCode == OpenXrScreenBridge.LIFECYCLE_VISIBLE
                || nextCode == OpenXrScreenBridge.LIFECYCLE_FOCUSED)) {
            hadStopping = false;
            boolean wantStream = phase == Phase.LIVE_STREAM
                    || phase == Phase.SWITCHING_TO_STREAM
                    || phase == Phase.STREAM_WITH_UI_OVERLAY;
            if (wantStream && !streamAttached) {
                streamAttached = true;
                callbacks.onAttachStreamSurface();
            }
        }
    }

    /** Recenters the virtual screen straight ahead (slim bar Recenter or system recenter event). */
    public void recenter() {
        if (!exited) {
            callbacks.onRecenter();
        }
    }

    /** Leaves immersive VR cleanly and returns to Nightjar's ordinary 2D system panel. */
    public void exitTo2dPanel() {
        if (exited) {
            return;
        }
        exited = true;
        lifecycleCode = OpenXrScreenBridge.LIFECYCLE_EXITING;
        callbacks.onReleaseHeldInputs();
        if (streamAttached) {
            streamAttached = false;
            callbacks.onDetachStreamSurface();
        }
        callbacks.onExitTo2dPanel();
    }
}
