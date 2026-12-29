/**
 * Stream-time display HDR diagnostics and static-metadata delivery tracking for {@link MediaCodecOverlayReport}.
 *
 * <p>Sampled on the UI thread while HDR is active because Android's live HDR/SDR ratio can already
 * have dropped back to 1.0 by teardown. Formats compact, redaction-safe lines with no long hex
 * runs so {@link com.limelight.utils.RedactedLog} preserves every field intact.
 */
package com.limelight.binding.video;

import android.content.pm.ActivityInfo;
import android.os.Build;
import android.view.Display;
import android.view.Window;
import android.view.WindowManager;

import java.util.Locale;

public final class HdrDisplayDiagnostics {
    /** How far the host's static HDR10 mastering metadata reached on MediaCodec. */
    public enum StaticMetadataState {
        ABSENT("absent"),
        CONFIGURED("configured"),
        CONFIGURED_SEEN("configured (seen in decoder output)"),
        PARAM_SENT("parameter sent"),
        PARAM_SEEN("parameter sent (seen in decoder output)"),
        RESTARTED("restarted (missing from decoder output)"),
        RESTARTED_SEEN("restarted (seen in decoder output)"),
        RESTARTED_DIRECT("restarted"),
        RENDERER_SENT("sent to Vulkan renderer");

        public final String label;

        StaticMetadataState(String label) {
            this.label = label;
        }
    }

    private boolean sampled;
    private String hdrTypes = "none";
    private float maxNits = Float.NaN;
    private float avgNits = Float.NaN;
    private float minNits = Float.NaN;
    private boolean ratioAvailable;
    private float currentRatio = Float.NaN;
    private float peakRatio = Float.NaN;
    private float highestRatio = Float.NaN;
    private String windowColorMode = "default";
    private boolean everHdrWindowColorMode;
    private boolean maxBrightnessOverride;
    private boolean everMaxBrightnessOverride;

    /** Resets per-stream state when a fresh stream starts. */
    public synchronized void reset() {
        sampled = false;
        hdrTypes = "none";
        maxNits = Float.NaN;
        avgNits = Float.NaN;
        minNits = Float.NaN;
        ratioAvailable = false;
        currentRatio = Float.NaN;
        peakRatio = Float.NaN;
        highestRatio = Float.NaN;
        windowColorMode = "default";
        everHdrWindowColorMode = false;
        maxBrightnessOverride = false;
        everMaxBrightnessOverride = false;
    }

    /** Samples the active display's HDR capabilities, live HDR/SDR ratio, and stream window state. */
    public synchronized void sample(Display display, Window window) {
        sampled = true;
        if (display != null) {
            Display.HdrCapabilities caps = display.getHdrCapabilities();
            if (caps != null) {
                hdrTypes = formatHdrTypes(caps.getSupportedHdrTypes());
                maxNits = caps.getDesiredMaxLuminance();
                avgNits = caps.getDesiredMaxAverageLuminance();
                minNits = caps.getDesiredMinLuminance();
            } else {
                hdrTypes = "none";
                maxNits = Float.NaN;
                avgNits = Float.NaN;
                minNits = Float.NaN;
            }
            if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.UPSIDE_DOWN_CAKE) {
                ratioAvailable = display.isHdrSdrRatioAvailable();
                if (ratioAvailable) {
                    float cur = display.getHdrSdrRatio();
                    currentRatio = validRatio(cur) ? cur : Float.NaN;
                    if (validRatio(cur) && (!validRatio(peakRatio) || cur > peakRatio)) {
                        peakRatio = cur;
                    }
                    if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.BAKLAVA) {
                        float high = display.getHighestHdrSdrRatio();
                        highestRatio = validRatio(high) ? high : Float.NaN;
                    } else {
                        highestRatio = Float.NaN;
                    }
                } else {
                    currentRatio = Float.NaN;
                    highestRatio = Float.NaN;
                }
            } else {
                ratioAvailable = false;
                currentRatio = Float.NaN;
                highestRatio = Float.NaN;
            }
        }
        if (window != null) {
            WindowManager.LayoutParams attrs = window.getAttributes();
            if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.O && attrs != null) {
                windowColorMode = colorModeName(attrs.getColorMode());
            } else {
                windowColorMode = "default";
            }
            if ("hdr".equals(windowColorMode)) {
                everHdrWindowColorMode = true;
            }
            maxBrightnessOverride = attrs != null && attrs.screenBrightness >= 0.999f;
            if (maxBrightnessOverride) {
                everMaxBrightnessOverride = true;
            }
        }
    }

    /**
     * Compact, redaction-safe summary for one problem-report segment (&lt; 220 chars).
     * Falls back to a one-shot display read if {@link #sample} was never called (e.g. headless tests).
     */
    public synchronized String summary(Display fallbackDisplay) {
        if (!sampled && fallbackDisplay != null) {
            sample(fallbackDisplay, null);
        }
        StringBuilder out = new StringBuilder(160);
        out.append("display hdr ").append(hdrTypes);
        out.append(" nits ").append(formatNits(maxNits, "%.0f"))
                .append('/').append(formatNits(avgNits, "%.0f"))
                .append('/').append(formatMinNits(minNits));
        out.append(", ratio ");
        if (ratioAvailable) {
            out.append("cur ").append(formatRatio(currentRatio))
                    .append(" peak ").append(formatRatio(peakRatio));
            if (validRatio(highestRatio)) {
                out.append(" high ").append(formatRatio(highestRatio));
            }
        } else if (validRatio(peakRatio)) {
            out.append("unavailable (peak ").append(formatRatio(peakRatio)).append(')');
        } else {
            out.append("unavailable");
        }
        out.append(", window ").append(windowColorMode);
        if (everHdrWindowColorMode && !"hdr".equals(windowColorMode)) {
            out.append(" (was hdr)");
        }
        out.append(" brightness ").append(maxBrightnessOverride
                ? "max" : (everMaxBrightnessOverride ? "system (was max)" : "system"));
        return out.toString();
    }

    static String formatHdrTypes(int[] types) {
        if (types == null || types.length == 0) return "none";
        StringBuilder sb = new StringBuilder();
        for (int type : types) {
            if (sb.length() > 0) sb.append('/');
            switch (type) {
                case Display.HdrCapabilities.HDR_TYPE_HDR10:
                    sb.append("HDR10");
                    break;
                case Display.HdrCapabilities.HDR_TYPE_HDR10_PLUS:
                    sb.append("HDR10+");
                    break;
                case Display.HdrCapabilities.HDR_TYPE_HLG:
                    sb.append("HLG");
                    break;
                case Display.HdrCapabilities.HDR_TYPE_DOLBY_VISION:
                    sb.append("DV");
                    break;
                default:
                    sb.append("type").append(type);
                    break;
            }
        }
        return sb.toString();
    }

    static String colorModeName(int colorMode) {
        switch (colorMode) {
            case ActivityInfo.COLOR_MODE_DEFAULT:
                return "default";
            case ActivityInfo.COLOR_MODE_WIDE_COLOR_GAMUT:
                return "wide";
            case ActivityInfo.COLOR_MODE_HDR:
                return "hdr";
            default:
                return "mode" + colorMode;
        }
    }

    private static boolean validRatio(float value) {
        return !Float.isNaN(value) && !Float.isInfinite(value) && value > 0f;
    }

    private static String formatRatio(float value) {
        return validRatio(value) ? String.format(Locale.US, "%.2fx", value) : "?";
    }

    private static String formatNits(float value, String pattern) {
        return !Float.isNaN(value) && !Float.isInfinite(value) && value > 0f
                ? String.format(Locale.US, pattern, value) : "?";
    }

    private static String formatMinNits(float value) {
        if (Float.isNaN(value) || Float.isInfinite(value) || value < 0f) return "?";
        if (value == 0f) return "0";
        return String.format(Locale.US, "%.4f", value).replaceAll("0+$", "").replaceAll("\\.$", "");
    }
}
