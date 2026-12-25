package com.limelight.binding.video;

import android.content.Context;
import android.graphics.Typeface;
import android.text.SpannableString;
import android.text.SpannableStringBuilder;
import android.text.Spanned;
import android.text.TextUtils;
import android.text.style.ForegroundColorSpan;
import android.text.style.StyleSpan;

import androidx.core.content.ContextCompat;

import com.limelight.R;
import com.limelight.nvstream.http.HardwareMetrics;
import com.limelight.nvstream.jni.MoonBridge;
import com.limelight.nvstream.jni.NightjarPolicyJni;

import java.util.ArrayList;
import java.util.Locale;
import java.util.Map;

/**
 * Formats compact, micro, statistics, and debug performance-overlay text, stream health badges,
 * and host hardware metrics for display over a stream.
 */
public final class PerformanceOverlay {
    /** One line: rendered FPS, network round trip and frame loss behind a health dot. The default. */
    public static final String MODE_COMPACT = "compact";
    /** Compact's three numbers without their labels, in smaller text: for an overlay that stays on. */
    public static final String MODE_MICRO = "micro";
    /** Micro's text size: the smallest the fitted overlay ever goes ({@code OverlayFit.SMALLEST_SP}). */
    public static final float MICRO_TEXT_SP = 9;
    /** The overlay opacity's range and default, in percent: at 100 nothing shines through its panel. */
    public static final int OPACITY_MIN = 20, OPACITY_DEFAULT = 80;

    /**
     * How opaque the overlay's text is at an overlay opacity (in percent): whole from the default on, and below it fades
     * less than the panel, to 70% at the lowest setting, so the numbers stay readable while the panel lets the game
     * through. nightjar_policy::overlay::text_alpha.
     */
    public static float textAlpha(int opacityPercent) {
        return 0.6f + 0.4f * Math.min(1f, Math.max(OPACITY_MIN, opacityPercent) / (float) OPACITY_DEFAULT);
    }

    /** The overlay opacity stored up to 8.1.1 was a share of a panel 80% opaque by itself: 100 looked as 80 does now. */
    public static int opacityFromShare(int percent) {
        int shown = Math.max(0, Math.min(100, percent)) * OPACITY_DEFAULT / 100;
        return Math.max(OPACITY_MIN, (shown + 2) / 5 * 5);
    }

    /** High Contrast keeps full text opacity so the overlay stays above its 7:1 contrast floor. */
    public static float textAlpha(int opacityPercent, boolean highContrast) {
        return highContrast ? 1f : textAlpha(opacityPercent);
    }
    /** Six lines of stream measurements. */
    public static final String MODE_STATISTICS = "statistics";
    /** Every measurement and decoder diagnostic, scrollable. */
    public static final String MODE_DEBUG = "debug";

    /** The stream's health as the compact overlay's dot shows it, in the order of nightjar_policy::overlay::Health. */
    public enum Health { UNKNOWN, GOOD, FAIR, POOR }

    public static String normalizeMode(String value) {
        if ("debug".equals(value) || "advanced".equals(value)) return MODE_DEBUG;
        // "expanded" was the full view before Statistics and Debug existed.
        if ("statistics".equals(value) || "expanded".equals(value)) return MODE_STATISTICS;
        if (MODE_MICRO.equals(value)) return MODE_MICRO;
        return MODE_COMPACT;
    }

    private static boolean available(double value) {
        return value >= 0 && Double.isFinite(value);
    }

    static String measurement(Locale locale, double value, String format) {
        return available(value) ? String.format(locale, format, value) : "—";
    }

    static float average(double[][] summary, int stage) {
        return summary[stage][0] > 0 && available(summary[stage][1]) ? (float) summary[stage][1] : -1;
    }

    static float videoMbps(long bytes, long elapsedNs) {
        return elapsedNs > 0 ? (float) (bytes * 8000.0 / elapsedNs) : -1;
    }

    /**
     * "Video: 20.4 Mbps · 23.0 on the wire": the video itself, and once measured everything the stream takes from the
     * network, FEC and audio included.
     */
    @SuppressWarnings("deprecation")
    static String videoText(Context context, float videoMbps, float wireMbps) {
        Locale locale = context.getResources().getConfiguration().locale;
        String video = measurement(locale, videoMbps, "%.1f");
        return available(wireMbps) ? context.getString(R.string.stats_video_wire, video, measurement(locale, wireMbps, "%.1f"))
                : context.getString(R.string.stats_video, video);
    }

    /** "Network: 8 ms ±1 · 0.14% loss": the round trip, how much it varies, and the video frames lost on the way. */
    @SuppressWarnings("deprecation")
    static String networkText(Context context, float networkMs, float varianceMs, float frameLossPercent) {
        Locale locale = context.getResources().getConfiguration().locale;
        return context.getString(R.string.stats_network, measurement(locale, networkMs, "%.0f"),
                measurement(locale, varianceMs, "%.0f"), measurement(locale, frameLossPercent, "%.2f"));
    }

    /** "Host: 2.1 ms · 2.9 incl. send", the second only with the PC's own reports. */
    @SuppressWarnings("deprecation")
    static String hostText(Context context, float hostMs, float hostToNetworkMs) {
        Locale locale = context.getResources().getConfiguration().locale;
        String host = measurement(locale, hostMs, "%.1f");
        return available(hostToNetworkMs)
                ? context.getString(R.string.stats_host_send, host, measurement(locale, hostToNetworkMs, "%.1f"))
                : context.getString(R.string.stats_host, host);
    }

    /**
     * "Estimated display drops: 1.5% (2 s window ending 5 s ago)": the share of a settled window's
     * frames the screen never reported, from FrameLatencyStats.getDisplayDropPercent, a plain "—" when
     * not measured. Estimated, as most drops are inferred from a render callback that never came. The
     * session's total stays in the CSV.
     */
    @SuppressWarnings("deprecation")
    static String displayDropsText(Context context, float dropPercent) {
        Locale locale = context.getResources().getConfiguration().locale;
        return context.getString(R.string.perf_overlay_presentdrops,
                available(dropPercent) ? measurement(locale, dropPercent, "%.1f") + "%" : "—");
    }

    /**
     * The panel refresh rate for a vsync interval, -1 when it is not known: only an interval of 1 to
     * 100 ms counts (a reported rate of 0 Hz makes the interval Long.MAX_VALUE).
     */
    public static float refreshHz(long vsyncNs) {
        return vsyncNs >= 1_000_000L && vsyncNs <= 100_000_000L ? 1e9f / vsyncNs : -1;
    }

    /**
     * The panel refresh rate the overlay judges against: the display clock's vsync when it runs,
     * else the display mode's rate (displayHz), which the Vulkan and PyroWave paths without the
     * display clock only have. -1 when neither is a plausible rate (10 to 1000 Hz).
     */
    public static float panelHz(long vsyncNs, float displayHz) {
        float clock = refreshHz(vsyncNs);
        if (clock > 0) return clock;
        return Float.isFinite(displayHz) && displayHz >= 10 && displayHz <= 1000 ? displayHz : -1;
    }

    /**
     * Whether the stream brings clearly more frames than the panel refreshes (over 5 % more, so a
     * 60 fps stream on a 59.94 Hz panel is not). The frames beyond the refresh rate cannot all be
     * shown, which is not a fault, so the overlay says the screen's rate instead of flagging it.
     */
    public static boolean fasterThanScreen(float receivedFps, float refreshHz) {
        return available(receivedFps) && available(refreshHz) && refreshHz > 0 && receivedFps > refreshHz * 1.05f;
    }

    static String presentJitterText(Context context, PresentJitter.Snapshot window) {
        return presentJitterText(context, window, -1);
    }

    /**
     * The debug overlay's frame pacing lines, as Moonlight V+'s jitter monitor shows them
     * (qiin2333/moonlight-vplus, GPL-3.0): average present interval, jitter and judder, the share
     * of frames per vsync count, and the window as a timeline. Null without a window. Labelled as
     * release-time pacing when the path has no render callbacks. A stream faster than the screen
     * (streamFps, -1 when unknown) puts every interval near half a vsync, where rounding to whole
     * vsyncs splits them by noise: judder then says it is not measured, and the vsync counts and
     * timeline are left out.
     */
    @SuppressWarnings("deprecation")
    static String presentJitterText(Context context, PresentJitter.Snapshot window, float streamFps) {
        if (window == null || window.count == 0) return null;
        Locale locale = context.getResources().getConfiguration().locale;
        if (fasterThanScreen(streamFps, refreshHz(window.vsyncNs))) {
            return context.getString(window.releaseTime ? R.string.perf_overlay_frame_pacing_release_fast
                            : R.string.perf_overlay_frame_pacing_fast,
                    measurement(locale, window.averageMs, "%.1f"),
                    measurement(locale, window.jitterMs, "%.2f"));
        }
        StringBuilder histogram = new StringBuilder();
        for (int units = 0; units <= PresentJitter.MAX_UNITS; units++) {
            if (window.histogram[units] == 0) continue;
            if (histogram.length() > 0) histogram.append(" · ");
            histogram.append(units).append(units == PresentJitter.MAX_UNITS ? "+" : "").append(": ")
                    .append(measurement(locale, window.percent(units), "%.1f")).append('%');
        }
        return context.getString(window.releaseTime ? R.string.perf_overlay_frame_pacing_release
                        : R.string.perf_overlay_frame_pacing,
                measurement(locale, window.averageMs, "%.1f"),
                measurement(locale, window.jitterMs, "%.2f"),
                measurement(locale, window.judderPercent, "%.1f")) + '\n' +
                context.getString(R.string.perf_overlay_vsyncs_per_frame, histogram) + '\n' +
                window.timeline();
    }

    /**
     * The "Host" line starts with the average of the video frame header's per-frame processing time,
     * the same number Artemis and Moonlight show (hostMs). It must stay that: users compare it with
     * those clients, and the host timing reports' present to last packet sent includes the network
     * send, so it reads several times higher. Do not feed a report value into hostMs and do not split
     * hostMs by the send. A report's present to sent (hostToNetworkMs, -1 without reports) follows it
     * under its own name.
     */
    public static CharSequence statisticsText(Context context, String stream, float shownFps, float receivedFps,
                                               float videoMbps, float frameLossPercent, float networkMs, float varianceMs,
                                               float hostMs, float hostToNetworkMs, float decodeMs, float displayMs,
                                               boolean submissionOnly) {
        return statisticsText(context, stream, shownFps, receivedFps, videoMbps, -1, frameLossPercent, networkMs,
                varianceMs, hostMs, hostToNetworkMs, decodeMs, displayMs, submissionOnly);
    }

    /**
     * The statistics lines with the stream's bandwidth on the wire (wireMbps: every video and audio
     * datagram, FEC parity included, -1 before it was measured) after the video's own, as Moonlight
     * V+ shows its bandwidth. One short line for each part of the way, as on the desktop.
     */
    @SuppressWarnings("deprecation")
    public static CharSequence statisticsText(Context context, String stream, float shownFps, float receivedFps,
                                               float videoMbps, float wireMbps, float frameLossPercent, float networkMs,
                                               float varianceMs, float hostMs, float hostToNetworkMs, float decodeMs,
                                               float displayMs, boolean submissionOnly) {
        Locale locale = context.getResources().getConfiguration().locale;
        String frames = context.getString(R.string.stats_frame_rates,
                measurement(locale, shownFps, "%.1f"), measurement(locale, receivedFps, "%.1f"));
        String client = context.getString(submissionOnly ? R.string.stats_decode_submission : R.string.stats_client,
                measurement(locale, decodeMs, "%.2f"), measurement(locale, displayMs, "%.2f"));
        SpannableString text = new SpannableString(TextUtils.join("\n", new String[] {stream, frames,
                videoText(context, videoMbps, wireMbps), networkText(context, networkMs, varianceMs, frameLossPercent),
                hostText(context, hostMs, hostToNetworkMs), client}));
        text.setSpan(new StyleSpan(Typeface.BOLD), 0, stream.length(), Spanned.SPAN_EXCLUSIVE_EXCLUSIVE);
        return text;
    }

    /**
     * The statistics with "Decoder drops: N frames, the decoder fell behind" on its own last line while the
     * engine dropped frames over a full decode queue in the window; unchanged without. Those frames are
     * this device's and never part of the frame loss above (nightjar#80).
     */
    /**
     * The Frame Warp line of Statistics and Debug, from MoonBridge.frameWarpStatus(): whether the PC offers it and,
     * once it has learned the game's camera, the gain, the game's lag, the shift drawn last and the last second's
     * peak; then, once the PC sent them, its confidence and whether it has the gyro locked. Null with the setting off.
     */
    public static String frameWarpText(Context context, int status, float[] numbers) {
        Locale locale = context.getResources().getConfiguration().locale;
        switch (status) {
            case MoonBridge.FRAME_WARP_NOT_OFFERED: return context.getString(R.string.frame_warp_overlay_not_offered);
            case MoonBridge.FRAME_WARP_UPDATE_HOST: return context.getString(R.string.frame_warp_overlay_update_host);
            case MoonBridge.FRAME_WARP_LEARNING:
                return withConfidence(context, locale, context.getString(R.string.frame_warp_overlay_learning), numbers);
            case MoonBridge.FRAME_WARP_OFF_FOR_STREAM: return context.getString(R.string.frame_warp_overlay_off);
            case MoonBridge.FRAME_WARP_MOUSE:
            case MoonBridge.FRAME_WARP_STICK:
                boolean mouse = status == MoonBridge.FRAME_WARP_MOUSE;
                // Pixels per mouse count are a fraction; pixels per second of full stick are hundreds
                return withConfidence(context, locale, context.getString(
                        mouse ? R.string.frame_warp_overlay_mouse : R.string.frame_warp_overlay_stick,
                        measurement(locale, numbers[0], mouse ? "%.2f" : "%.0f"),
                        measurement(locale, numbers[1], "%.0f"),
                        measurement(locale, numbers[2], "%.1f"),
                        measurement(locale, numbers[3], "%.1f")), numbers);
            default: return null;
        }
    }

    // The Frame Warp line with the PC's confidence (numbers[4], 0 to 1, below 0 before the PC sent one) and its gyro
    // lock (numbers[5]); a shorter array, or no confidence yet, leaves it as it is.
    private static String withConfidence(Context context, Locale locale, String line, float[] numbers) {
        if (numbers.length < MoonBridge.FRAME_WARP_STATUS_NUMBERS || !(numbers[4] >= 0f)) return line;
        String percent = measurement(locale, Math.min(numbers[4], 1f) * 100f, "%.0f");
        return context.getString(numbers[5] > 0.5f ? R.string.frame_warp_overlay_confidence_gyro
                : R.string.frame_warp_overlay_confidence, line, percent);
    }

    public static CharSequence withDecoderDrops(Context context, CharSequence statistics, int decoderDrops) {
        if (decoderDrops <= 0) return statistics;
        return TextUtils.concat(statistics, "\n", context.getString(R.string.perf_overlay_decoder_drops, decoderDrops));
    }

    /** The statistics with what this device has to say ({@code null}: nothing) on a last line of its own. */
    static CharSequence withLine(CharSequence statistics, String line) {
        return line == null ? statistics : TextUtils.concat(statistics, "\n", line);
    }

    /**
     * Debug's line for the clock-synced time from capture to the display (or to submission), with an
     * uncertainty rounded up, as the desktop's {@code CaptureLatencyStats::format_hud} writes it. Only Debug
     * shows it: it includes the PC's and the screen's own waits, so next to the network's round trip it reads
     * as a fault. English, as all of Debug.
     */
    public static String captureLatencyLine(boolean displayConfirmed, long medianUs, long p95Us, long uncertaintyUs) {
        if (medianUs < 0 || uncertaintyUs < 0) return null;
        long medTenths = (medianUs + 50L) / 100L;
        long boundTenths = (uncertaintyUs + 99L) / 100L;
        StringBuilder sb = new StringBuilder();
        sb.append("Latency: ")
                .append(medTenths / 10L).append('.').append(medTenths % 10L)
                .append(" ms (±")
                .append(boundTenths / 10L).append('.').append(boundTenths % 10L)
                .append(" ms)");
        if (p95Us >= 0) {
            long p95Tenths = (p95Us + 50L) / 100L;
            sb.append(" · p95 ").append(p95Tenths / 10L).append('.').append(p95Tenths % 10L).append(" ms");
        }
        sb.append(displayConfirmed ? " capture to display" : " capture to submit");
        return sb.toString();
    }

    public static Health health(float shownFps, float receivedFps, float networkMs, float frameLossPercent,
                                float decodeMs) {
        return health(shownFps, receivedFps, -1, networkMs, frameLossPercent, decodeMs);
    }

    public static Health health(float shownFps, float receivedFps, float refreshHz, float networkMs,
                                float frameLossPercent, float decodeMs) {
        return health(shownFps, receivedFps, refreshHz, networkMs, frameLossPercent, decodeMs, 0);
    }

    /**
     * The dot is red for loss of 5% or more, a round trip of 80 ms or more, or a quarter of the frames the
     * screen can show not shown; amber from 1% loss, 40 ms, a tenth of those frames not shown, or decoding
     * slower than a received frame; green otherwise. Grey until there is a measurement. The frames the screen
     * can show are the received ones, but at most the panel's refresh rate (refreshHz, -1 when unknown): a
     * stream faster than the screen is not a fault. While the picture stands still the PC may send only two
     * frames a second: then a low shown rate is no fault, unless none was shown for three updates in a row
     * (unshownTicks). nightjar_policy::overlay::health decides, as on the desktop.
     */
    static Health health(float shownFps, float receivedFps, float refreshHz, float networkMs,
                         float frameLossPercent, float decodeMs, int unshownTicks) {
        return Health.values()[NightjarPolicyJni.overlayHealth(shownFps, receivedFps, refreshHz, networkMs,
                frameLossPercent, decodeMs, unshownTicks)];
    }

    // The overlay is always over video, so it takes the night (media) tones of the shared status tokens,
    // read from palette.xml (night_status_ok, night_status_warn, media_error, night_on_surface_variant and
    // night_tertiary), so they follow the 7.0 tokens instead of copies of them.
    static int healthColor(Context context, Health health) {
        switch (health) {
            case GOOD: return ContextCompat.getColor(context, R.color.night_status_ok);
            case FAIR: return ContextCompat.getColor(context, R.color.night_status_warn);
            case POOR: return ContextCompat.getColor(context, R.color.media_error);
            default: return ContextCompat.getColor(context, R.color.night_on_surface_variant);
        }
    }

    /** The compact line's mark: a dot while the stream is fine, a triangle or a cross when not, so shape says it too. */
    static String healthGlyph(Health health) {
        switch (health) {
            case FAIR: return "▲";
            case POOR: return "✕";
            default: return "●";
        }
    }

    /**
     * "● 119.9 FPS · 8 ms RTT · 0.1% loss": frames shown on this screen, the network round trip and the
     * video frames lost on the way. Each value only appears once it was measured.
     */
    public static CharSequence compactText(Context context, float shownFps, float receivedFps, float networkMs,
                                           float frameLossPercent, float decodeMs) {
        return compactText(context, shownFps, shownFps, receivedFps, networkMs, frameLossPercent, decodeMs);
    }

    /** The FPS the overlays show: frames submitted for display, which needs no render callbacks. */
    public static float renderedFps(float[] rates) {
        return rates[FrameLatencyStats.RENDERED_STAGE];
    }

    /** The compositor-confirmed FPS, -1 when the device does not report it. */
    public static float presentedFps(float[] rates) {
        return rates[FrameLatencyStats.PRESENTED_STAGE];
    }

    /**
     * The FPS the compact dot judges: the compositor-confirmed rate when the device reports it, so
     * frames dropped on screen still turn the dot amber or red, otherwise the rendered rate.
     */
    public static float healthFps(float[] rates) {
        float confirmed = rates[FrameLatencyStats.PRESENTED_STAGE];
        return available(confirmed) ? confirmed : renderedFps(rates);
    }

    /** As above, with the FPS the dot judges given apart from the one shown. */
    public static CharSequence compactText(Context context, float shownFps, float healthFps, float receivedFps,
                                           float networkMs, float frameLossPercent, float decodeMs) {
        return compactText(context, shownFps, healthFps, receivedFps, -1, networkMs, frameLossPercent, decodeMs);
    }

    /**
     * As above, judged against the panel's refresh rate (refreshHz, -1 when unknown). A stream clearly
     * faster than the screen gets "60 Hz screen" after the FPS, so the rate below the stream's reads as
     * the screen's limit, not a fault.
     */
    public static CharSequence compactText(Context context, float shownFps, float healthFps, float receivedFps,
                                           float refreshHz, float networkMs, float frameLossPercent, float decodeMs) {
        return compactText(context, shownFps, receivedFps, refreshHz, networkMs, frameLossPercent,
                health(healthFps, receivedFps, refreshHz, networkMs, frameLossPercent, decodeMs));
    }

    /** As above, behind a mark decided apart: the text says every loss, also one of too few frames to judge. */
    @SuppressWarnings("deprecation")
    static CharSequence compactText(Context context, float shownFps, float receivedFps, float refreshHz,
                                    float networkMs, float frameLossPercent, Health health) {
        Locale locale = context.getResources().getConfiguration().locale;
        ArrayList<String> values = new ArrayList<>();
        if (available(shownFps)) {
            values.add(context.getString(R.string.overlay_compact_fps, measurement(locale, shownFps, "%.1f")));
            if (fasterThanScreen(receivedFps, refreshHz)) {
                values.add(context.getString(R.string.overlay_compact_screen_hz, measurement(locale, refreshHz, "%.0f")));
            }
        }
        if (available(networkMs)) {
            values.add(context.getString(R.string.overlay_compact_rtt, measurement(locale, networkMs, "%.0f")));
        }
        if (available(frameLossPercent)) {
            values.add(context.getString(R.string.overlay_compact_loss, measurement(locale, frameLossPercent, "%.1f")));
        }
        if (values.isEmpty()) return "";
        SpannableString text = new SpannableString(healthGlyph(health) + " " + android.text.TextUtils.join(" · ", values));
        text.setSpan(new HealthSpan(context, health), 0, 1, Spanned.SPAN_EXCLUSIVE_EXCLUSIVE);
        return text;
    }

    /**
     * "● 120 · 8ms · 0%": Compact's values without their labels, behind the same mark, as desktop's
     * {@code overlay::micro}. Whole FPS and milliseconds; loss in whole percent, but with one decimal
     * below 1%, so a little loss never reads as none.
     */
    public static CharSequence microText(Context context, float shownFps, float healthFps, float receivedFps,
                                         float refreshHz, float networkMs, float frameLossPercent, float decodeMs) {
        return microText(context, shownFps, networkMs, frameLossPercent,
                health(healthFps, receivedFps, refreshHz, networkMs, frameLossPercent, decodeMs));
    }

    /** As above, behind a mark decided apart. */
    @SuppressWarnings("deprecation")
    static CharSequence microText(Context context, float shownFps, float networkMs, float frameLossPercent,
                                  Health health) {
        Locale locale = context.getResources().getConfiguration().locale;
        ArrayList<String> values = new ArrayList<>();
        if (available(shownFps)) values.add(measurement(locale, shownFps, "%.0f"));
        if (available(networkMs)) {
            values.add(context.getString(R.string.overlay_micro_rtt, measurement(locale, networkMs, "%.0f")));
        }
        if (available(frameLossPercent)) {
            String format = frameLossPercent > 0 && frameLossPercent < 1 ? "%.1f" : "%.0f";
            values.add(context.getString(R.string.overlay_micro_loss, measurement(locale, frameLossPercent, format)));
        }
        if (values.isEmpty()) return "";
        SpannableString text = new SpannableString(healthGlyph(health) + " " + TextUtils.join(" · ", values));
        text.setSpan(new HealthSpan(context, health), 0, 1, Spanned.SPAN_EXCLUSIVE_EXCLUSIVE);
        return text;
    }

    /** Appends optional battery percentage and local clock time to an already-populated compact line. */
    public static CharSequence withCompactDeviceInfo(CharSequence compactText, String batteryText, String clockText) {
        if (compactText == null || compactText.length() == 0) return compactText;
        boolean hasBattery = batteryText != null && !batteryText.isEmpty();
        boolean hasClock = clockText != null && !clockText.isEmpty();
        if (!hasBattery && !hasClock) return compactText;
        android.text.SpannableStringBuilder out = new android.text.SpannableStringBuilder(compactText);
        if (hasBattery) out.append(" \u00b7 ").append(batteryText);
        if (hasClock) out.append(" \u00b7 ").append(clockText);
        return out;
    }

    /** Colours the compact overlay's dot and remembers the health it stands for. */
    static final class HealthSpan extends ForegroundColorSpan {
        final Health health;

        HealthSpan(Context context, Health health) {
            super(healthColor(context, health));
            this.health = health;
        }
    }

    /** The compact line with its dot in words, for screen readers that would only read "black circle". */
    public static String describeCompact(Context context, CharSequence compactText) {
        if (!(compactText instanceof Spanned) || compactText.length() < 2) return null;
        HealthSpan[] spans = ((Spanned) compactText).getSpans(0, 1, HealthSpan.class);
        Health health = spans.length == 0 ? Health.UNKNOWN : spans[0].health;
        int label = health == Health.GOOD ? R.string.overlay_health_good : health == Health.FAIR ?
                R.string.overlay_health_fair : health == Health.POOR ? R.string.overlay_health_poor :
                R.string.overlay_health_unknown;
        return context.getString(label) + ": " + compactText.subSequence(2, compactText.length());
    }

    /** The compact line's description, with the host's lowered-bitrate notice after it when there is one. */
    public static String describeCompact(Context context, CharSequence compactText, LinkNoticeStatus status) {
        String description = describeCompact(context, compactText);
        if (description == null || status == null) return description;
        return description + ". " + linkNoticeText(context, status);
    }

    public static CharSequence debugText(Context context, String video, String network, String decode) {
        SpannableStringBuilder text = new SpannableStringBuilder();
        appendSection(context, text, context.getString(R.string.overlay_video), video);
        appendSection(context, text, context.getString(R.string.overlay_network), network);
        appendSection(context, text, context.getString(R.string.overlay_decode), decode);
        return text;
    }

    /**
     * The status line under the statistics: lasting facts about this stream, such as HDR or a codec the
     * PC or device lacks, in a quieter colour, so the messages that said them once are not needed again.
     */
    public static CharSequence withStatusLine(Context context, CharSequence base, java.util.List<String> notes) {
        if (notes.isEmpty()) return base;
        SpannableStringBuilder text = new SpannableStringBuilder(base);
        int start = text.length();
        for (String note : notes) text.append('\n').append(note);
        text.setSpan(new ForegroundColorSpan(healthColor(context, Health.UNKNOWN)), start, text.length(), Spanned.SPAN_EXCLUSIVE_EXCLUSIVE);
        return text;
    }

    /** "Host lowered the bitrate to 9 Mbps: network", the line the overlay shows while the host holds it down. */
    public static String linkNoticeText(Context context, LinkNoticeStatus status) {
        Locale locale = context.getResources().getConfiguration().locale;
        return context.getString(R.string.link_notice_lowered, status.currentMbps(locale));
    }

    /** The overlay with the host's lowered-bitrate notice as a last line in the warn colour; the overlay itself when there is none. */
    public static CharSequence withLinkNotice(Context context, CharSequence base, LinkNoticeStatus status) {
        if (status == null) return base;
        SpannableStringBuilder text = new SpannableStringBuilder(base);
        int start = text.length();
        text.append('\n').append(linkNoticeText(context, status));
        text.setSpan(new ForegroundColorSpan(healthColor(context, Health.FAIR)), start, text.length(),
                Spanned.SPAN_EXCLUSIVE_EXCLUSIVE);
        return text;
    }

    @SuppressWarnings("deprecation")
    public static CharSequence withHardwareMetrics(Context context, CharSequence base,
                                                    HardwareMetrics metrics, boolean debug) {
        if (metrics == null) return base;
        Locale locale = context.getResources().getConfiguration().locale;
        StringBuilder hardware = new StringBuilder(context.getString(R.string.hardware_cpu,
                hardwareValue(locale, metrics.cpu, "cpu_usage_percent", "%.1f")));
        if (debug) {
            hardware.append('\n').append(context.getString(R.string.hardware_sample,
                    metrics.sampledAtUnixMs, metrics.intervalMs));
        }
        for (int i = 0; i < metrics.gpus.size(); i++) {
            HardwareMetrics.Gpu gpu = metrics.gpus.get(i);
            Map<String, Double> values = gpu.metrics;
            if (!debug) {
                String usage = hardwareValue(locale, values, "gpu_usage_percent", "%.1f");
                String temp = hardwareValue(locale, values, "gpu_temperature_c", "%.1f");
                String power = hardwareValue(locale, values, "gpu_power_w", "%.1f");
                if (!gpu.label.isEmpty()) {
                    hardware.append('\n').append(context.getString(R.string.hardware_gpu_summary_named,
                            gpu.label, usage, temp, power));
                } else {
                    hardware.append('\n').append(context.getString(R.string.hardware_gpu_summary,
                            i + 1, usage, temp, power));
                }
                // The encoder load is left out where the PC sends none, as older PCs do.
                if (values.containsKey("gpu_encoder_percent")) {
                    hardware.append(" · ").append(context.getString(R.string.hardware_gpu_encoder_summary,
                            hardwareValue(locale, values, "gpu_encoder_percent", "%.1f")));
                }
                continue;
            }
            hardware.append("\n\n").append(context.getString(R.string.hardware_gpu_name, gpu.id,
                    gpu.name.isEmpty() ? context.getString(R.string.hardware_gpu_unnamed) : gpu.name));
            hardware.append('\n').append(context.getString(R.string.hardware_gpu_clocks,
                    hardwareValue(locale, values, "gpu_usage_percent", "%.1f"),
                    hardwareValue(locale, values, "gpu_clock_mhz", "%.0f"),
                    hardwareValue(locale, values, "gpu_memory_clock_mhz", "%.0f")));
            if (values.containsKey("gpu_encoder_percent")) {
                hardware.append('\n').append(context.getString(R.string.hardware_gpu_encoder,
                        hardwareValue(locale, values, "gpu_encoder_percent", "%.1f")));
            }
            hardware.append('\n').append(context.getString(R.string.hardware_gpu_temperatures,
                    hardwareValue(locale, values, "gpu_temperature_c", "%.1f"),
                    hardwareValue(locale, values, "gpu_hotspot_temperature_c", "%.1f"),
                    hardwareValue(locale, values, "gpu_memory_temperature_c", "%.1f")));
            hardware.append('\n').append(context.getString(R.string.hardware_gpu_fan_voltage,
                    hardwareValue(locale, values, "gpu_voltage_mv", "%.0f"),
                    hardwareValue(locale, values, "gpu_fan_rpm", "%.0f"),
                    hardwareValue(locale, values, "gpu_fan_percent", "%.1f")));
            hardware.append('\n').append(context.getString(R.string.hardware_gpu_power,
                    hardwareValue(locale, values, "gpu_power_w", "%.1f"),
                    hardwareValue(locale, values, "gpu_board_power_w", "%.1f")));
            hardware.append('\n').append(context.getString(R.string.hardware_gpu_memory,
                    hardwareValue(locale, values, "gpu_vram_used_mb", "%.0f"),
                    hardwareValue(locale, values, "gpu_vram_usage_percent", "%.1f")));
        }
        SpannableStringBuilder text = new SpannableStringBuilder(base);
        if (debug) {
            appendSection(context, text, context.getString(R.string.hardware_title), hardware.toString());
        } else {
            if (text.length() != 0) text.append('\n');
            text.append(hardware);
        }
        return text;
    }

    private static String hardwareValue(Locale locale, Map<String, Double> values, String key, String format) {
        Double value = values.get(key);
        return value == null ? "—" : String.format(locale, format, value);
    }

    private static void appendSection(Context context, SpannableStringBuilder text, String title, String body) {
        if (text.length() != 0) text.append("\n\n");
        int start = text.length();
        text.append(title);
        text.setSpan(new StyleSpan(Typeface.BOLD), start, text.length(), Spanned.SPAN_EXCLUSIVE_EXCLUSIVE);
        text.setSpan(new ForegroundColorSpan(ContextCompat.getColor(context, R.color.night_tertiary)), start, text.length(), Spanned.SPAN_EXCLUSIVE_EXCLUSIVE);
        text.append('\n').append(body);
    }
}
