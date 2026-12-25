/** The values of "Frame generation on this device" and which of them this device is offered. */
package com.limelight.preferences;

import android.content.Context;
import android.content.SharedPreferences;

import java.util.ArrayList;
import java.util.Arrays;
import java.util.List;
import java.util.Locale;

/** Off, or how the motion between two frames is found ({@code nightjar_core::frame_gen::Method}, by name). */
public enum FrameGenerationChoice {
    OFF("off"),
    AUTOMATIC("automatic"),
    /** Nightjar's own search, on any graphics chip. */
    OWN("own"),
    /** The search built into the graphics chip or its driver. */
    CHIP("chip");

    /** The stored value. */
    public final String value;

    FrameGenerationChoice(String value) {
        this.value = value;
    }

    /** A stored value; anything unknown is Off. */
    public static FrameGenerationChoice fromPreference(String stored) {
        for (FrameGenerationChoice choice : values()) {
            if (choice.value.equals(stored)) return choice;
        }
        return OFF;
    }

    public static void save(SharedPreferences.Editor editor, FrameGenerationChoice choice) {
        editor.putString(PreferenceConfiguration.FRAME_GENERATION_PREF_STRING, choice.value);
    }

    /** The pacing frame generation works with ({@link PreferenceConfiguration#paceForFrameGeneration}). */
    public static void savePacing(SharedPreferences.Editor editor) {
        FramePacingChoice.save(editor, FramePacingChoice.BALANCED);
    }

    static FrameGenerationChoice require(String stored) {
        FrameGenerationChoice choice = fromPreference(stored);
        if (!choice.value.equals(stored)) throw new IllegalArgumentException("Invalid frame generation");
        return choice;
    }

    public boolean on() {
        return this != OFF;
    }

    /** The number the native side knows the method by; Off has none, so ask {@link #on()} first. */
    public int method() {
        if (this == OFF) throw new IllegalStateException("Off has no method");
        return ordinal() - 1;
    }

    /**
     * The graphics chip's own is left out on a chip that has none, unless it is the selected one. Whether it works is
     * only known at a stream's start, which says so and uses Nightjar's own instead.
     */
    static List<FrameGenerationChoice> offered(String glRenderer, FrameGenerationChoice selected) {
        List<FrameGenerationChoice> offered = new ArrayList<>(Arrays.asList(values()));
        if (selected != CHIP && !chipMaySearch(glRenderer)) offered.remove(CHIP);
        return offered;
    }

    public static List<FrameGenerationChoice> offered(Context context, FrameGenerationChoice selected) {
        return offered(GlPreferences.readPreferences(context).glRenderer, selected);
    }

    /** Qualcomm's chips search motion ({@code GL_QCOM_motion_estimation}); a chip not looked at yet may. */
    static boolean chipMaySearch(String glRenderer) {
        return glRenderer == null || glRenderer.isEmpty() || glRenderer.toLowerCase(Locale.ROOT).contains("adreno");
    }
}
