package com.limelight.preferences;

import android.os.Build;
import android.view.Display;

import com.limelight.binding.video.DisplayFrameRatePolicy;

/**
 * The frame rate a stream asks for on a screen: the chosen one, or with VRR the screen's own. A starting stream and the
 * Screen row in Quick settings ({@link ScreenRow}) both take it from here.
 */
public final class StreamRate {
    /** The screen's top rate at the stream's size. */
    public final float panelMaxHz;
    /** Android picks the refresh rate itself (ARR). */
    public final boolean adaptive;
    /** The rate a VRR stream runs at; without VRR the screen's top rate. */
    public final float vrrHz;

    private StreamRate(float panelMaxHz, boolean adaptive, float vrrHz) {
        this.panelMaxHz = panelMaxHz;
        this.adaptive = adaptive;
        this.vrrHz = vrrHz;
    }

    /** Settles VRR and the frame rate of {@code config} for {@code display}; {@code requestedFrameRate} is the chosen rate. */
    public static StreamRate apply(PreferenceConfiguration config, Display display, int requestedFrameRate) {
        config.resolveVrrForDisplay(display, requestedFrameRate);
        float panelMaxHz = DisplayFrameRatePolicy.maxRefreshRate(display, config.width, config.height);
        boolean adaptive = DisplayFrameRatePolicy.useAdaptiveRefreshRate(
                Build.VERSION.SDK_INT, config.vrr, DisplayFrameRatePolicy.arrDisplay(display));
        float vrrHz = DisplayFrameRatePolicy.vrrRefreshRate(config.vrr, adaptive, requestedFrameRate, panelMaxHz,
                DisplayFrameRatePolicy.maxRefreshRate(display), config.unlockFps);
        if (config.vrr) {
            config.fps = DisplayFrameRatePolicy.streamFrameRate(vrrHz);
            config.launchRefreshRateX100 = Math.max(100, Math.min(100000, Math.round(vrrHz * 100)));
        }
        return new StreamRate(panelMaxHz, adaptive, vrrHz);
    }
}
