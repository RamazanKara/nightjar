package com.limelight.ui;

import android.content.Context;

import com.limelight.binding.video.PerformanceOverlay;

import java.util.Locale;

/** The Control Center's performance overlay opacity slider: 20% to 100% in steps of 5. */
final class OverlayOpacitySlider {
    static final int STEP = 5;

    private OverlayOpacitySlider() { }

    static StepSlider inline(Context context, int percent) {
        StepSlider bar = new StepSlider(context);
        bar.setMax((100 - PerformanceOverlay.OPACITY_MIN) / STEP);
        bar.setPosition(position(percent));
        bar.setKeyStep(1);
        bar.setPositionText(position -> text(percent(position)));
        return bar;
    }

    static int percent(int position) {
        return Math.max(PerformanceOverlay.OPACITY_MIN, Math.min(100, PerformanceOverlay.OPACITY_MIN + position * STEP));
    }

    static int position(int percent) {
        return Math.round((Math.max(PerformanceOverlay.OPACITY_MIN, Math.min(100, percent)) - PerformanceOverlay.OPACITY_MIN)
                / (float) STEP);
    }

    static String text(int percent) {
        return String.format(Locale.getDefault(), "%d%%", percent);
    }
}
