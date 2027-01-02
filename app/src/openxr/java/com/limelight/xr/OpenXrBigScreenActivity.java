/**
 * Opt-in immersive "Big screen" VR activity launched from Nightjar's ordinary 2D system panel.
 *
 * <p>On Meta Horizon OS and Valve Steam Frame (Lepton), Nightjar's existing library, game page,
 * looks, and settings run natively in the headset's 2D panel with zero duplicate UI code. When a
 * player enters Big Screen mode, this activity binds {@link OpenXrScreenHost}, hosts real Nightjar
 * pages / Control Center on the dedicated UI swapchain via {@link OpenXrVirtualDisplayHost},
 * arbitrates headset controllers / hands / paired Bluetooth gamepads via {@link OpenXrInputArbiter},
 * coordinates seamless zero-black-gap transitions and sleep/wake/recenter via
 * {@link OpenXrSessionCoordinator}, and always returns cleanly to the 2D panel on Exit or error.
 */
package com.limelight.xr;

import android.app.Activity;
import android.os.Bundle;
import android.view.Surface;
import android.view.View;

import com.limelight.binding.video.MediaCodecDecoderRenderer;
import com.limelight.nvstream.NvConnection;

/**
 * Entry point for Version 1 ("2D panel + Big screen" route), compiled only with {@code -Popenxr=true}.
 */
public final class OpenXrBigScreenActivity extends Activity
        implements OpenXrScreenHost.LifecycleListener, OpenXrSessionCoordinator.Callbacks {
    public static final String EXTRA_VIDEO_WIDTH = "nightjar.xr.videoWidth";
    public static final String EXTRA_VIDEO_HEIGHT = "nightjar.xr.videoHeight";
    public static final String EXTRA_STREAM_FPS = "nightjar.xr.streamFps";
    public static final String EXTRA_PASSTHROUGH = "nightjar.xr.passthrough";

    private OpenXrScreenHost screenHost;
    private OpenXrVirtualDisplayHost virtualDisplayHost;
    private OpenXrInputArbiter inputArbiter;
    private OpenXrSessionCoordinator coordinator;
    private MediaCodecDecoderRenderer decoderRenderer;
    private NvConnection activeConnection;
    private int videoWidth = 1920;
    private int videoHeight = 1080;

    @Override
    protected void onCreate(Bundle savedInstanceState) {
        super.onCreate(savedInstanceState);

        videoWidth = getIntent().getIntExtra(EXTRA_VIDEO_WIDTH, 1920);
        videoHeight = getIntent().getIntExtra(EXTRA_VIDEO_HEIGHT, 1080);
        float fps = getIntent().getFloatExtra(EXTRA_STREAM_FPS, 90.0f);
        boolean passthrough = getIntent().getBooleanExtra(EXTRA_PASSTHROUGH, false);

        coordinator = new OpenXrSessionCoordinator(this);
        coordinator.updateLayout(2.6f, 2.5f, 0.35f, passthrough);
        inputArbiter = new OpenXrInputArbiter(this);

        screenHost = new OpenXrScreenHost(this, videoWidth, videoHeight, fps, this);
        boolean started = screenHost.start(null, 2.6f, 2.5f, 0.35f, passthrough);
        if (!started) {
            // Fail safely back to Nightjar's normal 2D system panel.
            finish();
            return;
        }

        virtualDisplayHost = new OpenXrVirtualDisplayHost(this, videoWidth, videoHeight, 240);
    }

    /** Binds the active Nightjar decoder and connection so sleep/wake rebind works automatically. */
    public void bindStreamPipeline(MediaCodecDecoderRenderer renderer, NvConnection connection) {
        this.decoderRenderer = renderer;
        this.activeConnection = connection;
        if (coordinator != null) {
            coordinator.startStreamFromUi();
        }
    }

    /** Attaches a real Nightjar {@link View} (pages or Control Center) to the dedicated UI surface. */
    public boolean attachRealNightjarView(View contentView) {
        Surface uiSurface = getOpenXrUiSurface();
        if (virtualDisplayHost == null || uiSurface == null || contentView == null) {
            return false;
        }
        boolean attached = virtualDisplayHost.attach(uiSurface, contentView);
        if (attached && coordinator != null) {
            coordinator.onUiFrameRendered();
        }
        return attached;
    }

    /** Returns the active OpenXR video {@link Surface} for zero-copy stream binding. */
    public Surface getOpenXrSurface() {
        return screenHost == null ? null : screenHost.getVideoSurface();
    }

    /** Returns the dedicated OpenXR UI {@link Surface} for {@link OpenXrVirtualDisplayHost}. */
    public Surface getOpenXrUiSurface() {
        return screenHost == null ? null : screenHost.getUiSurface();
    }

    public OpenXrVirtualDisplayHost getVirtualDisplayHost() {
        return virtualDisplayHost;
    }

    public OpenXrInputArbiter getInputArbiter() {
        return inputArbiter;
    }

    public OpenXrSessionCoordinator getCoordinator() {
        return coordinator;
    }

    @Override
    public void onXrLifecycleChanged(int lifecycleCode) {
        if (coordinator != null) {
            coordinator.onLifecycleChanged(lifecycleCode);
        }
    }

    @Override
    public void onXrStreamRebindNeeded(Surface streamSurface) {
        if (decoderRenderer != null && streamSurface != null) {
            decoderRenderer.setRenderTarget(streamSurface, videoWidth, videoHeight);
        }
    }

    @Override
    public void onXrSessionStopping() {
        if (coordinator != null) {
            coordinator.onLifecycleChanged(OpenXrScreenBridge.LIFECYCLE_STOPPING);
        }
    }

    @Override
    public void onXrSessionExited() {
        if (coordinator != null) {
            coordinator.onLifecycleChanged(OpenXrScreenBridge.LIFECYCLE_EXITING);
        } else {
            onExitTo2dPanel();
        }
    }

    @Override
    public void onAttachStreamSurface() {
        Surface videoSurface = getOpenXrSurface();
        if (decoderRenderer != null && videoSurface != null) {
            decoderRenderer.setRenderTarget(videoSurface, videoWidth, videoHeight);
        }
    }

    @Override
    public void onDetachStreamSurface() {
        if (decoderRenderer != null) {
            decoderRenderer.setRenderTarget(null, videoWidth, videoHeight);
        }
    }

    @Override
    public void onBeginSwitchToUi() {
        if (screenHost != null) {
            screenHost.beginSwitchToUi();
        }
    }

    @Override
    public void onBeginSwitchToStream() {
        if (screenHost != null) {
            screenHost.beginSwitchToStream();
        }
    }

    @Override
    public void onNotifyStreamFrameReady() {
        if (screenHost != null) {
            screenHost.notifyStreamFrameReady();
        }
    }

    @Override
    public void onNotifyUiFrameReady() {
        if (screenHost != null) {
            screenHost.notifyUiFrameReady();
        }
    }

    @Override
    public void onSetUiOverlayVisible(boolean visible) {
        if (screenHost != null) {
            screenHost.setUiOverlayVisible(visible);
        }
    }

    @Override
    public void onRecenter() {
        if (screenHost != null) {
            screenHost.recenter();
        }
    }

    @Override
    public void onReleaseHeldInputs() {
        if (screenHost != null && activeConnection != null) {
            screenHost.releaseHeldInputs(activeConnection);
        }
    }

    @Override
    public void onExitTo2dPanel() {
        runOnUiThread(() -> {
            if (!isFinishing()) {
                finish();
            }
        });
    }

    @Override
    protected void onDestroy() {
        if (inputArbiter != null) {
            inputArbiter.close();
            inputArbiter = null;
        }
        if (virtualDisplayHost != null) {
            virtualDisplayHost.close();
            virtualDisplayHost = null;
        }
        if (screenHost != null) {
            screenHost.close();
            screenHost = null;
        }
        super.onDestroy();
    }
}
