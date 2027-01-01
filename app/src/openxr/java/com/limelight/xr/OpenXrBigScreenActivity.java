/**
 * Opt-in immersive "Big screen" VR activity launched from Nightjar's ordinary 2D system panel.
 *
 * <p>On Meta Horizon OS and Valve Steam Frame (Lepton), Nightjar's existing library, game page,
 * looks, and settings run natively in the headset's 2D panel with zero duplicate UI code. When a
 * player starts a game in Big Screen mode, this activity enters immersive OpenXR, binds
 * {@link OpenXrScreenHost} (and {@link OpenXrVirtualDisplayHost} when displaying real Nightjar
 * views on the same quad), and returns cleanly to the 2D panel on Exit or any failure.
 */
package com.limelight.xr;

import android.app.Activity;
import android.os.Bundle;
import android.view.Surface;

/**
 * Entry point for Version 1 ("2D panel + Big screen" route), compiled only with {@code -Popenxr=true}.
 */
public final class OpenXrBigScreenActivity extends Activity implements OpenXrScreenHost.LifecycleListener {
    public static final String EXTRA_VIDEO_WIDTH = "nightjar.xr.videoWidth";
    public static final String EXTRA_VIDEO_HEIGHT = "nightjar.xr.videoHeight";
    public static final String EXTRA_STREAM_FPS = "nightjar.xr.streamFps";
    public static final String EXTRA_PASSTHROUGH = "nightjar.xr.passthrough";

    private OpenXrScreenHost screenHost;
    private OpenXrVirtualDisplayHost virtualDisplayHost;

    @Override
    protected void onCreate(Bundle savedInstanceState) {
        super.onCreate(savedInstanceState);

        int width = getIntent().getIntExtra(EXTRA_VIDEO_WIDTH, 1920);
        int height = getIntent().getIntExtra(EXTRA_VIDEO_HEIGHT, 1080);
        float fps = getIntent().getFloatExtra(EXTRA_STREAM_FPS, 90.0f);
        boolean passthrough = getIntent().getBooleanExtra(EXTRA_PASSTHROUGH, false);

        screenHost = new OpenXrScreenHost(this, width, height, fps, this);
        boolean started = screenHost.start(null, 2.6f, 2.5f, 0.35f, passthrough);
        if (!started) {
            // Fail safely back to Nightjar's normal 2D system panel.
            finish();
            return;
        }

        // Prototype hook: when the stream surface is ready, callers can either hand it straight
        // to MediaCodecDecoderRenderer.setRenderTarget or attach a real Nightjar View via
        // OpenXrVirtualDisplayHost without duplicating any UI.
        virtualDisplayHost = new OpenXrVirtualDisplayHost(this, width, height, 240);
    }

    /** Returns the active OpenXR video {@link Surface} for stream binding or VirtualDisplay UI. */
    public Surface getOpenXrSurface() {
        return screenHost == null ? null : screenHost.getVideoSurface();
    }

    /** Returns the VirtualDisplay presenter for real Nightjar views on the same OpenXR surface. */
    public OpenXrVirtualDisplayHost getVirtualDisplayHost() {
        return virtualDisplayHost;
    }

    @Override
    public void onXrSessionStopping() {
        if (virtualDisplayHost != null) {
            virtualDisplayHost.releaseSurfaceForStream();
        }
    }

    @Override
    public void onXrSessionExited() {
        runOnUiThread(() -> {
            if (!isFinishing()) {
                finish();
            }
        });
    }

    @Override
    protected void onDestroy() {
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
