/** The "HDR format" setting's values and which of them this screen is offered. */
package com.limelight.preferences;

import android.app.Activity;

import com.limelight.binding.video.HdrPolicy;
import com.limelight.binding.video.MediaCodecHelper;

import java.util.ArrayList;
import java.util.Arrays;
import java.util.List;

/**
 * The first three are nightjar_policy::video_codec::hdr::HdrFormatChoice's, in its order and passed by ordinal through
 * JNI. The last is Android's alone: HdrFormatPolicy.masked asks the PC as HDR10 does.
 */
public enum HdrFormatChoice {
    AUTO("auto"),
    NO_DOLBY_VISION("no_dolby_vision"),
    HDR10("hdr10"),
    HDR10_PLUS("hdr10_plus");

    public static final String PREF_KEY = "list_hdr_format";

    /** The stored value. */
    public final String value;

    HdrFormatChoice(String value) {
        this.value = value;
    }

    /** A stored value; anything unknown is Automatic. */
    public static HdrFormatChoice fromPreference(String stored) {
        for (HdrFormatChoice choice : values()) {
            if (choice.value.equals(stored)) return choice;
        }
        return AUTO;
    }

    static HdrFormatChoice require(String stored) {
        HdrFormatChoice choice = fromPreference(stored);
        if (!choice.value.equals(stored)) throw new IllegalArgumentException("Invalid HDR format");
        return choice;
    }

    /**
     * No Dolby Vision is left out on a screen that reports none (nothing asks for it there), unless
     * it is the selected one: a stored choice stays listed. HDR10+ is a choice of its own only where
     * Automatic leaves it out, which is where the decoder needs longer for it.
     */
    static List<HdrFormatChoice> offered(boolean dolbyVisionScreen, boolean hdr10PlusAddsDelay,
                                         HdrFormatChoice selected) {
        List<HdrFormatChoice> offered = new ArrayList<>(Arrays.asList(values()));
        if (!dolbyVisionScreen && selected != NO_DOLBY_VISION) offered.remove(NO_DOLBY_VISION);
        if (!hdr10PlusAddsDelay && selected != HDR10_PLUS) offered.remove(HDR10_PLUS);
        return offered;
    }

    @SuppressWarnings("deprecation")
    static List<HdrFormatChoice> offered(Activity activity, HdrFormatChoice selected) {
        int[] hdrTypes = HdrPolicy.offeredHdrTypes(activity, activity.getWindowManager().getDefaultDisplay());
        return offered(HdrPolicy.hasDolbyVision(hdrTypes),
                HdrPolicy.hasHdr10Plus(hdrTypes) && MediaCodecHelper.hdr10PlusAddsDelay(), selected);
    }
}
