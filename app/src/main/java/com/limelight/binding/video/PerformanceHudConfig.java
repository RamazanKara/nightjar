/**
 * Configuration, persistence, and filtered formatting for Nightjar Android's 4-style,
 * free-drag, per-metric Performance HUD.
 *
 * <p>Inspired by Moonlight V+'s customizable performance overlay (qiin2333/moonlight-vplus, GPL-3.0).
 */
package com.limelight.binding.video;

import android.content.Context;
import android.content.SharedPreferences;
import android.graphics.Typeface;
import android.preference.PreferenceManager;
import android.text.SpannableString;
import android.text.SpannableStringBuilder;
import android.text.Spanned;
import android.text.TextUtils;
import android.text.style.ForegroundColorSpan;
import android.text.style.StyleSpan;

import com.limelight.R;
import com.limelight.nvstream.http.HardwareMetrics;

import java.util.ArrayList;
import java.util.List;
import java.util.Locale;
import java.util.Map;

/**
 * Holds HUD style (Mini / Standard / Detailed / Classic), per-metric visibility flags,
 * HDR contrast boost, and normalized free-drag position coordinates.
 */
public final class PerformanceHudConfig {
    public static final String PREF_STYLE = "performance_overlay_style";
    public static final String PREF_STYLE_CUSTOMIZED = "performance_overlay_style_customized";
    public static final String PREF_METRICS_MASK = "performance_overlay_metrics_mask";
    public static final String PREF_HDR_CONTRAST = "performance_overlay_hdr_contrast";
    public static final String PREF_CUSTOM_POS_ENABLED = "performance_overlay_custom_pos_enabled";
    public static final String PREF_CUSTOM_POS_X = "performance_overlay_custom_pos_x";
    public static final String PREF_CUSTOM_POS_Y = "performance_overlay_custom_pos_y";

    public static final int METRIC_FPS = 1;
    public static final int METRIC_DECODE = 1 << 1;
    // 1 << 2 was the time from capture to the screen, which only Debug shows now: loading a saved mask drops it.
    public static final int METRIC_BITRATE = 1 << 3;
    public static final int METRIC_RTT_LOSS = 1 << 4;
    public static final int METRIC_HOST_HW = 1 << 5;
    public static final int ALL_METRICS = METRIC_FPS | METRIC_DECODE
            | METRIC_BITRATE | METRIC_RTT_LOSS | METRIC_HOST_HW;

    /** Four selectable Performance HUD visual/layout styles. */
    public enum Style {
        MINI("mini"),
        STANDARD("standard"),
        DETAILED("detailed"),
        CLASSIC("classic");

        public final String key;

        Style(String key) {
            this.key = key;
        }

        public static Style parse(String raw) {
            if (raw != null) {
                for (Style style : values()) {
                    if (style.key.equals(raw)) {
                        return style;
                    }
                }
            }
            return STANDARD;
        }

        public Style next() {
            Style[] all = values();
            return all[(ordinal() + 1) % all.length];
        }
    }

    /** Immutable structured live telemetry snapshot used for per-metric and style rendering. */
    public static final class Snapshot {
        public final String streamSummary;
        public final float shownFps;
        /** The mark every style shows. */
        public final PerformanceOverlay.Health health;
        public final float receivedFps;
        public final float panelHz;
        public final float videoMbps;
        public final float wireMbps;
        public final float frameLossPercent;
        public final float networkMs;
        public final float varianceMs;
        public final float hostMs;
        public final float hostToNetworkMs;
        public final float decodeMs;
        public final float displayMs;
        public final boolean submissionOnly;
        public final int decoderDrops;

        public Snapshot(String streamSummary, float shownFps, PerformanceOverlay.Health health,
                        float receivedFps, float panelHz, float videoMbps, float wireMbps, float frameLossPercent,
                        float networkMs, float varianceMs, float hostMs, float hostToNetworkMs,
                        float decodeMs, float displayMs, boolean submissionOnly,
                        int decoderDrops) {
            this.streamSummary = streamSummary;
            this.shownFps = shownFps;
            this.health = health;
            this.receivedFps = receivedFps;
            this.panelHz = panelHz;
            this.videoMbps = videoMbps;
            this.wireMbps = wireMbps;
            this.frameLossPercent = frameLossPercent;
            this.networkMs = networkMs;
            this.varianceMs = varianceMs;
            this.hostMs = hostMs;
            this.hostToNetworkMs = hostToNetworkMs;
            this.decodeMs = decodeMs;
            this.displayMs = displayMs;
            this.submissionOnly = submissionOnly;
            this.decoderDrops = decoderDrops;
        }
    }

    public final Style style;
    public final boolean styleCustomized;
    public final int metricsMask;
    public final boolean hdrContrast;
    public final boolean customPositionEnabled;
    public final float customNormX;
    public final float customNormY;

    public PerformanceHudConfig(Style style, int metricsMask, boolean hdrContrast,
                                boolean customPositionEnabled, float customNormX, float customNormY) {
        this(style, style != null && style != Style.STANDARD, metricsMask, hdrContrast,
                customPositionEnabled, customNormX, customNormY);
    }

    public PerformanceHudConfig(Style style, boolean styleCustomized, int metricsMask, boolean hdrContrast,
                                boolean customPositionEnabled, float customNormX, float customNormY) {
        this.style = style != null ? style : Style.STANDARD;
        this.styleCustomized = styleCustomized || this.style != Style.STANDARD;
        this.metricsMask = sanitizeMask(metricsMask);
        this.hdrContrast = hdrContrast;
        this.customPositionEnabled = customPositionEnabled;
        this.customNormX = clamp01(customNormX);
        this.customNormY = clamp01(customNormY);
    }

    public static PerformanceHudConfig defaults() {
        return new PerformanceHudConfig(Style.STANDARD, false, ALL_METRICS, false, false, 0f, 0f);
    }

    public static PerformanceHudConfig load(Context context) {
        return load(PreferenceManager.getDefaultSharedPreferences(context));
    }

    public static PerformanceHudConfig load(SharedPreferences prefs) {
        Style style = Style.parse(prefs.getString(PREF_STYLE, Style.STANDARD.key));
        boolean styleCustomized = prefs.getBoolean(PREF_STYLE_CUSTOMIZED, style != Style.STANDARD);
        int mask = sanitizeMask(prefs.getInt(PREF_METRICS_MASK, ALL_METRICS));
        boolean hdr = prefs.getBoolean(PREF_HDR_CONTRAST, false);
        boolean customPos = prefs.getBoolean(PREF_CUSTOM_POS_ENABLED, false);
        float nx = clamp01(prefs.getFloat(PREF_CUSTOM_POS_X, 0f));
        float ny = clamp01(prefs.getFloat(PREF_CUSTOM_POS_Y, 0f));
        return new PerformanceHudConfig(style, styleCustomized, mask, hdr, customPos, nx, ny);
    }

    public void save(SharedPreferences.Editor editor) {
        editor.putString(PREF_STYLE, style.key);
        editor.putBoolean(PREF_STYLE_CUSTOMIZED, styleCustomized);
        editor.putInt(PREF_METRICS_MASK, metricsMask);
        editor.putBoolean(PREF_HDR_CONTRAST, hdrContrast);
        editor.putBoolean(PREF_CUSTOM_POS_ENABLED, customPositionEnabled);
        editor.putFloat(PREF_CUSTOM_POS_X, customNormX);
        editor.putFloat(PREF_CUSTOM_POS_Y, customNormY);
    }

    public static void saveCustomPosition(SharedPreferences.Editor editor, float normX, float normY) {
        editor.putBoolean(PREF_CUSTOM_POS_ENABLED, true);
        editor.putFloat(PREF_CUSTOM_POS_X, clamp01(normX));
        editor.putFloat(PREF_CUSTOM_POS_Y, clamp01(normY));
    }

    public static void clearCustomPosition(SharedPreferences.Editor editor) {
        editor.putBoolean(PREF_CUSTOM_POS_ENABLED, false);
    }

    public boolean hasMetric(int flag) {
        return (metricsMask & flag) != 0;
    }

    public boolean isDefaultContentPresentation() {
        return !styleCustomized && metricsMask == ALL_METRICS;
    }

    public PerformanceHudConfig withStyle(Style nextStyle) {
        return new PerformanceHudConfig(nextStyle, true, metricsMask, hdrContrast,
                customPositionEnabled, customNormX, customNormY);
    }

    public PerformanceHudConfig withoutStyleCustomization() {
        return new PerformanceHudConfig(Style.STANDARD, false, metricsMask, hdrContrast,
                customPositionEnabled, customNormX, customNormY);
    }

    public PerformanceHudConfig withMetric(int flag, boolean enabled) {
        int next = enabled ? (metricsMask | flag) : (metricsMask & ~flag);
        return new PerformanceHudConfig(style, styleCustomized, next, hdrContrast,
                customPositionEnabled, customNormX, customNormY);
    }

    public PerformanceHudConfig withHdrContrast(boolean enabled) {
        return new PerformanceHudConfig(style, styleCustomized, metricsMask, enabled,
                customPositionEnabled, customNormX, customNormY);
    }

    public PerformanceHudConfig withCustomPosition(float normX, float normY) {
        return new PerformanceHudConfig(style, styleCustomized, metricsMask, hdrContrast, true, normX, normY);
    }

    public PerformanceHudConfig withoutCustomPosition() {
        return new PerformanceHudConfig(style, styleCustomized, metricsMask, hdrContrast, false, 0f, 0f);
    }

    /**
     * How opaque the panel is, in {@code [0.2f, 1.0f]}. When HDR contrast boost is enabled,
     * maintains a stronger dark backing floor so bright HDR scenes never wash out HUD numbers.
     */
    public float panelOpacity(int opacityPercent, boolean highContrastTheme) {
        if (highContrastTheme) {
            return 1f;
        }
        float base = Math.max(PerformanceOverlay.OPACITY_MIN, Math.min(100, opacityPercent)) / 100f;
        return hdrContrast ? Math.max(0.64f, base) : base;
    }

    /** Effective text alpha; HDR contrast boost keeps full 1.0 text alpha for legibility. */
    public float textAlpha(int opacityPercent, boolean highContrastTheme) {
        return PerformanceOverlay.textAlpha(opacityPercent, highContrastTheme || hdrContrast);
    }

    /**
     * Renders telemetry according to the selected {@link Style} and active per-metric visibility
     * toggles. Returns empty string if no enabled metrics have measurements yet.
     */
    @SuppressWarnings("deprecation")
    public CharSequence format(Context context, Snapshot snap, HardwareMetrics hardware,
                               String batteryText, String clockText) {
        if (snap == null) {
            return "";
        }
        Locale locale = context.getResources().getConfiguration().locale;
        switch (style) {
            case MINI:
                return formatSingleLine(context, locale, snap, hardware, true, null, null);
            case STANDARD:
                return formatSingleLine(context, locale, snap, hardware, false, batteryText, clockText);
            case CLASSIC:
                return formatClassic(context, locale, snap, hardware);
            case DETAILED:
            default:
                return formatDetailed(context, locale, snap, hardware);
        }
    }

    private CharSequence formatSingleLine(Context context, Locale locale, Snapshot s,
                                          HardwareMetrics hw, boolean mini,
                                          String batteryText, String clockText) {
        List<String> parts = new ArrayList<>();
        if (hasMetric(METRIC_FPS) && available(s.shownFps)) {
            if (mini) {
                parts.add(PerformanceOverlay.measurement(locale, s.shownFps, "%.0f") + " FPS");
            } else {
                parts.add(context.getString(R.string.overlay_compact_fps,
                        PerformanceOverlay.measurement(locale, s.shownFps, "%.1f")));
                if (PerformanceOverlay.fasterThanScreen(s.receivedFps, s.panelHz)) {
                    parts.add(context.getString(R.string.overlay_compact_screen_hz,
                            PerformanceOverlay.measurement(locale, s.panelHz, "%.0f")));
                }
            }
        }
        if (hasMetric(METRIC_DECODE) && available(s.decodeMs)) {
            String fmt = mini ? "%.1fms dec" : "%.1f ms dec";
            parts.add(String.format(locale, fmt, s.decodeMs));
        }
        if (hasMetric(METRIC_BITRATE) && available(s.videoMbps)) {
            parts.add(String.format(locale, mini ? "%.0fM" : "%.1f Mbps", s.videoMbps));
        }
        if (hasMetric(METRIC_RTT_LOSS)) {
            if (available(s.networkMs)) {
                parts.add(mini
                        ? context.getString(R.string.overlay_micro_rtt, PerformanceOverlay.measurement(locale, s.networkMs, "%.0f"))
                        : context.getString(R.string.overlay_compact_rtt, PerformanceOverlay.measurement(locale, s.networkMs, "%.0f")));
            }
            if (available(s.frameLossPercent)) {
                if (mini) {
                    String lossFmt = s.frameLossPercent > 0 && s.frameLossPercent < 1 ? "%.1f" : "%.0f";
                    parts.add(context.getString(R.string.overlay_micro_loss,
                            PerformanceOverlay.measurement(locale, s.frameLossPercent, lossFmt)));
                } else {
                    parts.add(context.getString(R.string.overlay_compact_loss,
                            PerformanceOverlay.measurement(locale, s.frameLossPercent, "%.1f")));
                }
            }
        }
        if (hasMetric(METRIC_HOST_HW) && hw != null) {
            String hwSummary = compactHardwareToken(locale, hw);
            if (hwSummary != null) {
                parts.add(hwSummary);
            }
        }
        if (parts.isEmpty()) {
            return "";
        }
        SpannableString line = new SpannableString(
                PerformanceOverlay.healthGlyph(s.health) + " " + TextUtils.join(" · ", parts));
        line.setSpan(new PerformanceOverlay.HealthSpan(context, s.health), 0, 1, Spanned.SPAN_EXCLUSIVE_EXCLUSIVE);
        return PerformanceOverlay.withCompactDeviceInfo(line, batteryText, clockText);
    }

    private CharSequence formatDetailed(Context context, Locale locale, Snapshot s, HardwareMetrics hw) {
        List<String> lines = new ArrayList<>();
        String header = s.streamSummary != null ? s.streamSummary : "";
        if (!header.isEmpty()) {
            lines.add(header);
        }
        if (hasMetric(METRIC_FPS)) {
            lines.add(context.getString(R.string.stats_frame_rates,
                    PerformanceOverlay.measurement(locale, s.shownFps, "%.1f"),
                    PerformanceOverlay.measurement(locale, s.receivedFps, "%.1f")));
        }
        if (hasMetric(METRIC_BITRATE)) {
            lines.add(PerformanceOverlay.videoText(context, s.videoMbps, s.wireMbps));
        }
        if (hasMetric(METRIC_RTT_LOSS)) {
            lines.add(PerformanceOverlay.networkText(context, s.networkMs, s.varianceMs, s.frameLossPercent));
        }
        if (hasMetric(METRIC_DECODE)) {
            lines.add(PerformanceOverlay.hostText(context, s.hostMs, s.hostToNetworkMs));
            lines.add(context.getString(s.submissionOnly ? R.string.stats_decode_submission : R.string.stats_client,
                    PerformanceOverlay.measurement(locale, s.decodeMs, "%.2f"),
                    PerformanceOverlay.measurement(locale, s.displayMs, "%.2f")));
        }
        if (s.decoderDrops > 0 && hasMetric(METRIC_DECODE)) {
            lines.add(context.getString(R.string.perf_overlay_decoder_drops, s.decoderDrops));
        }
        if (lines.isEmpty()) {
            return "";
        }
        SpannableStringBuilder out = new SpannableStringBuilder(TextUtils.join("\n", lines));
        if (!header.isEmpty()) {
            out.setSpan(new StyleSpan(Typeface.BOLD), 0, header.length(), Spanned.SPAN_EXCLUSIVE_EXCLUSIVE);
        }
        if (hasMetric(METRIC_HOST_HW) && hw != null) {
            return PerformanceOverlay.withHardwareMetrics(context, out, hw, false);
        }
        return out;
    }

    private CharSequence formatClassic(Context context, Locale locale, Snapshot s, HardwareMetrics hw) {
        List<String> lines = new ArrayList<>();
        if (s.streamSummary != null && !s.streamSummary.isEmpty()) {
            lines.add(s.streamSummary);
        }
        if (hasMetric(METRIC_FPS)) {
            lines.add(String.format(locale, "FPS: %s (in %s)",
                    PerformanceOverlay.measurement(locale, s.shownFps, "%.1f"),
                    PerformanceOverlay.measurement(locale, s.receivedFps, "%.1f")));
        }
        if (hasMetric(METRIC_BITRATE)) {
            lines.add(String.format(locale, "BITRATE: %s Mbps",
                    PerformanceOverlay.measurement(locale, s.videoMbps, "%.1f")));
        }
        if (hasMetric(METRIC_RTT_LOSS)) {
            lines.add(String.format(locale, "NET: %s ms (±%s ms) | LOSS: %s%%",
                    PerformanceOverlay.measurement(locale, s.networkMs, "%.0f"),
                    PerformanceOverlay.measurement(locale, s.varianceMs, "%.0f"),
                    PerformanceOverlay.measurement(locale, s.frameLossPercent, "%.2f")));
        }
        if (hasMetric(METRIC_DECODE)) {
            lines.add(String.format(locale, "DEC: %s ms | HOST: %s ms",
                    PerformanceOverlay.measurement(locale, s.decodeMs, "%.2f"),
                    PerformanceOverlay.measurement(locale, s.hostMs, "%.1f")));
        }
        if (hasMetric(METRIC_HOST_HW) && hw != null) {
            String hwSummary = compactHardwareToken(locale, hw);
            if (hwSummary != null) {
                lines.add("PC: " + hwSummary);
            }
        }
        if (lines.isEmpty()) {
            return "";
        }
        SpannableStringBuilder out = new SpannableStringBuilder(TextUtils.join("\n", lines));
        if (s.health != PerformanceOverlay.Health.UNKNOWN) {
            int firstBreak = out.toString().indexOf('\n');
            int end = firstBreak > 0 ? firstBreak : out.length();
            out.setSpan(new ForegroundColorSpan(PerformanceOverlay.healthColor(context, s.health)),
                    0, end, Spanned.SPAN_EXCLUSIVE_EXCLUSIVE);
        }
        return out;
    }

    private static String compactHardwareToken(Locale locale, HardwareMetrics hw) {
        if (hw == null) {
            return null;
        }
        List<String> tokens = new ArrayList<>();
        Double cpu = hw.cpu != null ? hw.cpu.get("cpu_usage_percent") : null;
        if (cpu != null && available(cpu)) {
            tokens.add(String.format(locale, "CPU %.0f%%", cpu));
        }
        if (hw.gpus != null && !hw.gpus.isEmpty()) {
            Map<String, Double> gpuMap = hw.gpus.get(0).metrics;
            Double gpu = gpuMap != null ? gpuMap.get("gpu_usage_percent") : null;
            Double temp = gpuMap != null ? gpuMap.get("gpu_temperature_c") : null;
            if (gpu != null && available(gpu)) {
                if (temp != null && available(temp)) {
                    tokens.add(String.format(locale, "GPU %.0f%% %.0f°C", gpu, temp));
                } else {
                    tokens.add(String.format(locale, "GPU %.0f%%", gpu));
                }
            }
        }
        return tokens.isEmpty() ? null : TextUtils.join(" ", tokens);
    }

    private static boolean available(double value) {
        return value >= 0 && Double.isFinite(value);
    }

    /** Ensures at least one metric remains enabled (falls back to FPS if user clears all). */
    public static int sanitizeMask(int mask) {
        int masked = mask & ALL_METRICS;
        return masked == 0 ? METRIC_FPS : masked;
    }

    private static float clamp01(float value) {
        if (!Float.isFinite(value)) {
            return 0f;
        }
        return Math.max(0f, Math.min(1f, value));
    }
}
