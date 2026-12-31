package com.limelight.binding.video;

import android.app.Application;
import android.content.Context;
import android.content.res.Configuration;

import com.limelight.R;
import com.limelight.nvstream.av.video.HostTimingReport;
import com.limelight.nvstream.http.HardwareMetrics;
import com.limelight.nvstream.jni.MoonBridge;

import org.junit.Test;
import org.junit.runner.RunWith;
import org.robolectric.RobolectricTestRunner;
import org.robolectric.RuntimeEnvironment;
import org.robolectric.annotation.Config;

import java.util.Locale;

import static org.junit.Assert.*;

@RunWith(RobolectricTestRunner.class)
@Config(sdk = 29, application = Application.class)
public class PerformanceOverlayTest {
    private Context context(Locale locale) {
        Context app = RuntimeEnvironment.getApplication();
        Configuration config = new Configuration(app.getResources().getConfiguration());
        config.setLocale(locale);
        return app.createConfigurationContext(config);
    }

    @Test
    public void frameWarpLineShowsItsStateAndOnceLockedItsNumbers() {
        Context us = context(Locale.US);
        float[] none = new float[4];
        assertNull("no line with the setting off", PerformanceOverlay.frameWarpText(us, MoonBridge.FRAME_WARP_OFF, none));
        assertEquals("Frame Warp: not offered by the PC",
                PerformanceOverlay.frameWarpText(us, MoonBridge.FRAME_WARP_NOT_OFFERED, none));
        assertEquals("Frame Warp: learning", PerformanceOverlay.frameWarpText(us, MoonBridge.FRAME_WARP_LEARNING, none));
        assertEquals("Frame Warp: off for this stream",
                PerformanceOverlay.frameWarpText(us, MoonBridge.FRAME_WARP_OFF_FOR_STREAM, none));
        assertEquals("Frame Warp: locked 0.35 px/count, lag 33 ms, shift 12.3 px (peak 40.0)",
                PerformanceOverlay.frameWarpText(us, MoonBridge.FRAME_WARP_MOUSE, new float[] {0.346f, 33.4f, 12.3f, 40f}));
        assertEquals("Frame Warp: locked 1200 px/s, lag 17 ms, shift 0.0 px (peak 8.5)",
                PerformanceOverlay.frameWarpText(us, MoonBridge.FRAME_WARP_STICK, new float[] {1200f, 16.6f, 0f, 8.5f}));
        String german = PerformanceOverlay.frameWarpText(context(Locale.GERMANY), MoonBridge.FRAME_WARP_MOUSE,
                new float[] {0.346f, 33.4f, 12.3f, 40f});
        assertTrue("numbers follow the language: " + german,
                german.contains("0,35") && german.contains("12,3") && german.contains("40,0"));
    }

    @Test
    public void frameWarpLineAddsTheConfidenceAndGyroAndNamesAPcToUpdate() {
        Context us = context(Locale.US);
        assertEquals("before the PC's first confidence the line is as it was",
                "Frame Warp: locked 0.35 px/count, lag 33 ms, shift 12.3 px (peak 40.0)",
                PerformanceOverlay.frameWarpText(us, MoonBridge.FRAME_WARP_MOUSE,
                        new float[] {0.346f, 33.4f, 12.3f, 40f, -1f, 0f}));
        assertEquals("Frame Warp: locked 0.35 px/count, lag 33 ms, shift 12.3 px (peak 40.0), confidence 96%",
                PerformanceOverlay.frameWarpText(us, MoonBridge.FRAME_WARP_MOUSE,
                        new float[] {0.346f, 33.4f, 12.3f, 40f, 0.958f, 0f}));
        assertEquals("Frame Warp: learning, confidence 40%, gyro locked",
                PerformanceOverlay.frameWarpText(us, MoonBridge.FRAME_WARP_LEARNING, new float[] {0f, 0f, 0f, 0f, 0.4f, 1f}));
        assertEquals("Frame Warp: needs the current version on the PC",
                PerformanceOverlay.frameWarpText(us, MoonBridge.FRAME_WARP_UPDATE_HOST,
                        new float[MoonBridge.FRAME_WARP_STATUS_NUMBERS]));
        String german = PerformanceOverlay.frameWarpText(context(Locale.GERMANY), MoonBridge.FRAME_WARP_STICK,
                new float[] {1200f, 16.6f, 0f, 8.5f, 0.5f, 1f});
        assertTrue(german, german.startsWith("Frame Warp: erfasst 1200 px/s") && german.endsWith(", Gyro erfasst"));
        for (Locale locale : new Locale[] {Locale.US, Locale.GERMANY, Locale.JAPAN}) {
            for (int status : new int[] {MoonBridge.FRAME_WARP_LEARNING, MoonBridge.FRAME_WARP_MOUSE,
                    MoonBridge.FRAME_WARP_UPDATE_HOST}) {
                String line = PerformanceOverlay.frameWarpText(context(locale), status,
                        new float[] {1f, 1f, 1f, 1f, 1f, 1f});
                assertFalse(line, line.contains("Experimental") || line.contains("Frame Warp 1"));
            }
        }
    }

    @Test
    public void statisticsSeparatesMeasuredStagesInReadableLines() {
        String text = PerformanceOverlay.statisticsText(context(Locale.US), "1920 × 1080 · AV1 · HDR",
                59.94f, 60, 20.4f, 0.14f, 8, 1, 2.1f, -1, 4.6f, 1.2f, false).toString();
        assertEquals("1920 × 1080 · AV1 · HDR\n" +
                "Frame rate · 59.9 fps shown · 60.0 fps received\n" +
                "Video: 20.4 Mbps\n" +
                "Network: 8 ms ±1 · 0.14% loss\n" +
                "Host: 2.1 ms\n" +
                "Decode: 4.60 ms · Display wait: 1.20 ms", text);
        assertFalse(text.contains("13 ms"));
    }

    @Test
    public void theBandwidthOnTheWireFollowsTheVideoPayloadOnceMeasured() {
        String text = PerformanceOverlay.statisticsText(context(Locale.US), "1920 × 1080 · AV1 · HDR",
                59.94f, 60, 20.4f, 23.04f, 0.14f, 8, 1, 2.1f, -1, 4.6f, 1.2f, false).toString();
        assertTrue(text, text.contains("\nVideo: 20.4 Mbps · 23.0 on the wire\nNetwork: 8 ms ±1 · 0.14% loss\n"));
        String before = PerformanceOverlay.statisticsText(context(Locale.US), "s",
                60, 60, 20.4f, -1, 0, 8, 1, 2.1f, -1, 4.6f, 1.2f, false).toString();
        assertFalse(before, before.contains("on the wire"));
        assertEquals(64f, PerformanceOverlay.videoMbps(8_000_000, 1_000_000_000L), 0.001f);
    }

    @Test
    public void pyrowaveSubmissionIsLabelledAndNeverMixedWithCompletionPercentiles() {
        Context context = context(Locale.US);
        String statistics = PerformanceOverlay.statisticsText(context, "1920 × 1080 · PyroWave · SDR",
                120, 120, 900, 0, 4, 1, 1.5f, -1, 0.76f, 9.4f, true).toString();
        assertTrue(statistics.contains("CPU submission: 0.76 ms · Display wait: 9.40 ms"));

        double[][] completed = new double[5][5];
        completed[1] = new double[] {600, 6.77, 8.83, 10.65, 6.5};
        String debug = MediaCodecDecoderRenderer.formatLatencyOverlay(context, completed, 0.76f, true);
        assertTrue(debug.contains("Completed decode: 6.77 / 6.50 / 8.83 (n=600)"));
        assertFalse(debug.contains("0.76 / "));
    }

    @Test
    public void conventionalTimingRowKeepsItsExistingAverage() {
        double[][] completed = new double[5][5];
        completed[1] = new double[] {600, 4.6, 7, 8, 4.2};
        String debug = MediaCodecDecoderRenderer.formatLatencyOverlay(context(Locale.US), completed, 3.5f);
        assertTrue(debug, debug.startsWith("Delay in ms: avg/median/p95 (600 frames)"));
        assertTrue(debug.contains("Decode time: 3.50 / 4.20 / 7.00 (n=600)"));
        assertFalse(debug.contains("Completed decode"));
    }

    @Test
    public void unavailableReadingsAreNotDisplayedAsZerosOrGuessedFromOtherStages() {
        for (float missing : new float[] {-1, Float.NaN, Float.NEGATIVE_INFINITY, Float.POSITIVE_INFINITY}) {
            String text = PerformanceOverlay.statisticsText(context(Locale.US), "1280 × 720 · PyroWave · SDR",
                    missing, 60, missing, missing, missing, missing, missing, missing, missing, missing, false).toString();
            assertTrue(text.contains("Frame rate · — fps shown · 60.0 fps received"));
            assertTrue(text.contains("Video: — Mbps"));
            assertTrue(text.contains("Network: — ms ±— · —% loss"));
            assertTrue(text.contains("Host: — ms"));
            assertTrue(text.contains("Decode: — ms · Display wait: — ms"));
            // Nothing missing reads as a zero.
            assertFalse(text, text.replace("60.0", "").contains("0.0"));
        }
        assertEquals("0.00", PerformanceOverlay.measurement(Locale.US, 0, "%.2f"));
    }

    @Test
    public void germanUsesLocalizedLabelsAndMeasurements() {
        String text = PerformanceOverlay.statisticsText(context(Locale.GERMANY), "1920 × 1080 · HEVC · SDR",
                59.94f, 60, 20.4f, 0.14f, 8, 1, 2.1f, -1, 4.6f, 1.2f, false).toString();
        assertTrue(text, text.contains(context(Locale.GERMANY).getString(
                com.limelight.R.string.stats_frame_rates, "59,9", "60,0")));
        assertTrue(text, text.contains(context(Locale.GERMANY).getString(
                com.limelight.R.string.stats_video, "20,4") + "\nNetzwerk: 8 ms ±1 · 0,14 % Verlust"));
        assertTrue(text.contains("Host: 2,1 ms"));
    }

    @Test
    public void renderedFpsTracksSubmittedFramesInsteadOfReceivedOrConfirmedFrames() {
        FrameLatencyStats stats = new FrameLatencyStats();
        long startNs = 1000000000L;
        stats.onFrameReceived(startNs);
        for (int i = 1; i <= 120; i++) {
            long receiveNs = startNs + i * 16666666L;
            stats.onFrameReceived(receiveNs);
            stats.onDecoderInput(i, i, receiveNs, receiveNs, receiveNs, (char) 21);
            stats.onDecoderOutput(0, i, receiveNs + 4000000L);
            stats.onOutputReleased(0, receiveNs + 5000000L, true, true);
            if (i % 2 == 0) stats.onFrameRendered(i, receiveNs + 8000000L);
        }
        float[] rates = stats.getFrameRates(startNs + 2020000000L);
        double[][] summary = stats.summarize();
        String text = PerformanceOverlay.statisticsText(context(Locale.US), "1280 × 720 · PyroWave · SDR",
                PerformanceOverlay.renderedFps(rates), rates[0], 12, 1.2f, 8, 1, PerformanceOverlay.average(summary, 4),
                PerformanceOverlay.average(summary, 7), stats.takeDecodeTimeMs(),
                PerformanceOverlay.average(summary, 2), false).toString();
        // Every frame is released for rendering; only half get a render callback (rates[2] is 30).
        assertEquals(30, rates[2], 0.5f);
        assertTrue(text.contains("Frame rate · 60.0 fps shown"));
        assertTrue(text.contains("Host: 2.1 ms"));
        assertTrue(text.contains("Decode: 4.00 ms · Display wait: 4.00 ms"));
    }

    @Test
    public void compactDotJudgesCompositorConfirmedFramesWhenReported() {
        float[] confirmed = {60, 60, 30};
        float[] unreported = {60, 60, -1};
        assertEquals(60, PerformanceOverlay.renderedFps(confirmed), 0);
        assertEquals(30, PerformanceOverlay.healthFps(confirmed), 0);
        assertEquals(60, PerformanceOverlay.healthFps(unreported), 0);
        // The number shown is the rendered rate; on-screen drops still turn the dot red.
        CharSequence poor = PerformanceOverlay.compactText(context(Locale.US),
                PerformanceOverlay.renderedFps(confirmed), PerformanceOverlay.healthFps(confirmed), 60, 8, 0, 4);
        assertTrue(poor.toString().contains("60.0 fps"));
        assertEquals(PerformanceOverlay.Health.POOR, healthOf(poor));
        CharSequence good = PerformanceOverlay.compactText(context(Locale.US),
                PerformanceOverlay.renderedFps(unreported), PerformanceOverlay.healthFps(unreported), 60, 8, 0, 4);
        assertEquals(PerformanceOverlay.Health.GOOD, healthOf(good));
    }

    private static PerformanceOverlay.Health healthOf(CharSequence compact) {
        PerformanceOverlay.HealthSpan[] spans = ((android.text.Spanned) compact)
                .getSpans(0, 1, PerformanceOverlay.HealthSpan.class);
        assertEquals(1, spans.length);
        return spans[0].health;
    }

    @Test
    public void missingDisplayTimingAndHostSamplesRemainUnavailable() {
        for (boolean pyroWave : new boolean[] {false, true}) {
            FrameLatencyStats stats = new FrameLatencyStats();
            stats.onFrameReceived(1000000000L);
            stats.onDecoderInput(1, 1, 1000000000L, 1000000000L, 1000000000L, (char) 0);
            stats.onDecoderOutput(0, 1, 1004000000L);
            stats.onOutputReleased(0, 1005000000L, true, pyroWave);
            if (pyroWave) stats.discard(1, "render_unavailable");
            double[][] summary = stats.summarize();
            assertEquals(-1, stats.getFrameRates(2000000000L)[2], 0);
            assertEquals(-1, PerformanceOverlay.average(summary, 2), 0);
            assertEquals(-1, PerformanceOverlay.average(summary, 4), 0);
            assertEquals(4, stats.takeDecodeTimeMs(), 0);
        }
    }

    static HostTimingReport hostReport(long hostUs, long queueUs, long encodeUs, long sendUs) {
        long[] fields = {1, hostUs, queueUs, encodeUs, sendUs};
        byte[] data = new byte[4 + 20];
        data[0] = 1;
        data[1] = 1;
        for (int field = 0; field < 5; field++) {
            for (int b = 0; b < 4; b++) data[4 + 4 * field + b] = (byte) (fields[field] >> (8 * b));
        }
        return HostTimingReport.parse(data);
    }

    // Regression: the overlay's "Host processing" once showed the host timing reports' present to
    // last packet sent (4.92 ms on a REDMAGIC tablet) where Artemis showed the header's 0.5 ms.
    @Test
    public void aHostTimingReportNeverChangesTheHostProcessingLine() {
        FrameLatencyStats stats = new FrameLatencyStats();
        stats.onDecoderInput(1, 1, 1000000000L, 1000000000L, 1000000000L, (char) 5);
        stats.onHostTiming(hostReport(4900, 100, 600, 4200), 1000000000L);
        double[][] summary = stats.summarize();
        float header = PerformanceOverlay.average(summary, 4);
        String without = PerformanceOverlay.statisticsText(context(Locale.US), "1280 × 720 · PyroWave · SDR",
                120, 120, 450, 0, 8, 1, header, -1, 1, 1, false).toString();
        String with = PerformanceOverlay.statisticsText(context(Locale.US), "1280 × 720 · PyroWave · SDR",
                120, 120, 450, 0, 8, 1, header, PerformanceOverlay.average(summary, FrameLatencyStats.HOST_SENT_STAGE),
                1, 1, false).toString();
        // The same first value with and without a report, which only adds its own.
        assertTrue(without, without.contains("\nHost: 0.5 ms\n"));
        assertEquals(without.replace("\nHost: 0.5 ms\n", "\nHost: 0.5 ms · 4.9 incl. send\n"), with);
        String german = PerformanceOverlay.statisticsText(context(Locale.GERMANY), "1280 × 720 · PyroWave · SDR",
                120, 120, 450, 0, 8, 1, 0.5f, 4.9f, 1, 1, false).toString();
        assertTrue(german, german.contains("\nHost: 0,5 ms · 4,9 mit Senden\n"));
    }

    @Test
    public void hostProcessingIsTheHeaderAverageLikeArtemisComputesIt() {
        // Artemis: total of the frames' 100 us values over the frames that carried one, divided by 10.
        VideoStats window = new VideoStats();
        window.totalHostProcessingLatency = 5 + 6 + 4;
        window.framesWithHostProcessingLatency = 3;
        assertEquals(0.5f, window.getHostProcessingMs(), 0.00001f);
        VideoStats lastTwo = new VideoStats();
        lastTwo.add(window);
        VideoStats next = new VideoStats();
        next.totalHostProcessingLatency = 30;
        next.framesWithHostProcessingLatency = 3;
        lastTwo.add(next);
        assertEquals(0.75f, lastTwo.getHostProcessingMs(), 0.00001f);
        assertEquals(-1, new VideoStats().getHostProcessingMs(), 0);
    }

    @Test
    public void theDebugRowsKeepHostProcessingAndPutThePresentToSentUnderItsOwnLabel() {
        double[][] summary = new double[10][5];
        summary[4] = new double[] {600, 0.5, 1, 1.5, 0.4};
        String header = MediaCodecDecoderRenderer.formatLatencyOverlay(context(Locale.US), summary, -1);
        assertTrue(header, header.contains("Host processing: 0.50 / 0.40 / 1.00 (n=600)"));
        assertFalse(header, header.contains("+ send"));
        summary[FrameLatencyStats.HOST_SENT_STAGE] = new double[] {600, 5, 6, 7, 4.5};
        String reports = MediaCodecDecoderRenderer.formatLatencyOverlay(context(Locale.US), summary, -1);
        assertTrue(reports, reports.contains("Host processing: 0.50 / 0.40 / 1.00 (n=600)"));
        assertTrue(reports, reports.contains("Host to network: 5.00 / 4.50 / 6.00 (n=600)"));
    }

    @Test
    public void bitrateUsesActualElapsedTimeAndZeroTrafficIsAnObservedZero() {
        assertEquals(20, PerformanceOverlay.videoMbps(2500000, 1000000000L), 0);
        assertEquals(10, PerformanceOverlay.videoMbps(2500000, 2000000000L), 0);
        assertEquals(0, PerformanceOverlay.videoMbps(0, 1000000000L), 0);
        assertEquals(-1, PerformanceOverlay.videoMbps(2500000, 0), 0);
        assertEquals(24000, PerformanceOverlay.videoMbps(3000000000L, 1000000000L), 0);
    }

    @Test
    public void modeNamesKeepDetailedChoicesAndDefaultToCompact() {
        for (String value : new String[] {null, "compact", "unknown", ""}) {
            assertEquals("compact", PerformanceOverlay.normalizeMode(value));
        }
        assertEquals("statistics", PerformanceOverlay.normalizeMode("statistics"));
        assertEquals("statistics", PerformanceOverlay.normalizeMode("expanded"));
        assertEquals("debug", PerformanceOverlay.normalizeMode("advanced"));
        assertEquals("debug", PerformanceOverlay.normalizeMode("debug"));
        assertEquals("micro", PerformanceOverlay.normalizeMode("micro"));
    }

    @Test
    public void microIsCompactsNumbersWithoutTheirLabels() {
        Context context = context(Locale.US);
        CharSequence text = PerformanceOverlay.microText(context, 119.94f, 119.94f, 120, -1, 8, 0, 4.6f);
        assertEquals("● 120 · 8ms · 0%", text.toString());
        assertEquals(color(R.color.nj_color_ok), dotColor(text));
        assertEquals("Stream good: 120 · 8ms · 0%", PerformanceOverlay.describeCompact(context, text));
        // A little loss keeps a decimal so it never reads as none; from 1% it is whole and the mark turns amber.
        assertEquals("● 60 · 12ms · 0.4%", PerformanceOverlay.microText(context, 60, 60, 60, -1, 12, 0.4f, 4).toString());
        CharSequence lossy = PerformanceOverlay.microText(context, 60, 60, 60, -1, 12, 2.4f, 4);
        assertEquals("▲ 60 · 12ms · 2%", lossy.toString());
        assertEquals("", PerformanceOverlay.microText(context, -1, -1, -1, -1, -1, -1, -1).toString());
    }

    @Test
    public void theOverlayTextFadesLessThanItsPanel() {
        assertEquals(1f, PerformanceOverlay.textAlpha(100), 1e-6);
        assertEquals("whole from the default on", 1f, PerformanceOverlay.textAlpha(80), 1e-6);
        assertEquals(0.7f, PerformanceOverlay.textAlpha(20), 1e-6);
        assertEquals("Below the lowest setting counts as the lowest", 0.7f, PerformanceOverlay.textAlpha(0), 1e-6);
        assertEquals("High Contrast keeps full text opacity", 1f, PerformanceOverlay.textAlpha(20, true), 1e-6);
        assertEquals(0.7f, PerformanceOverlay.textAlpha(20, false), 1e-6);
    }

    @Test
    public void compactIsOneLineOfShownFpsRoundTripAndLoss() {
        CharSequence text = PerformanceOverlay.compactText(context(Locale.US), 119.94f, 120, 8, 0.14f, 4.6f);
        assertEquals("● 119.9 fps · 8 ms RTT · 0.1% loss", text.toString());
        assertFalse(text.toString().contains("\n"));
        // The figure is the measured network round trip, labelled as one: never a sum passed off as latency.
        assertFalse(text.toString().contains("13 ms"));
        assertEquals(color(R.color.nj_color_ok), dotColor(text));
        assertEquals("Stream good: 119.9 fps · 8 ms RTT · 0.1% loss",
                PerformanceOverlay.describeCompact(context(Locale.US), text));
    }

    @Test
    public void aLoweredBitrateIsAmberLastLineInEveryModeAndNothingWithoutANotice() {
        Context context = context(Locale.US);
        LinkNoticeStatus status = LinkNoticeStatus.parse(LinkNoticeStatus.STATE_LIMITED, 150_000, 37_500);
        CharSequence compact = PerformanceOverlay.compactText(context, 119.94f, 120, 8, 0.14f, 4.6f);
        CharSequence with = PerformanceOverlay.withLinkNotice(context, compact, status);
        assertEquals("● 119.9 fps · 8 ms RTT · 0.1% loss\nPC lowered the bitrate to 38 Mbps: network", with.toString());
        assertEquals(color(R.color.nj_color_ok), dotColor(with));
        android.text.Spanned spanned = (android.text.Spanned) with;
        android.text.style.ForegroundColorSpan[] amber = spanned.getSpans(compact.length(), with.length(),
                android.text.style.ForegroundColorSpan.class);
        assertEquals(1, amber.length);
        assertEquals(color(R.color.nj_color_warn), amber[0].getForegroundColor());
        assertEquals(compact.length(), spanned.getSpanStart(amber[0]));
        assertSame(compact, PerformanceOverlay.withLinkNotice(context, compact, null));
        String statistics = PerformanceOverlay.statisticsText(context, "AV1", 60, 60, 20, 0, 8, 1, 2, -1, 4, 1, false).toString();
        assertTrue(PerformanceOverlay.withLinkNotice(context, statistics, status).toString()
                .endsWith("Decode: 4.00 ms · Display wait: 1.00 ms\nPC lowered the bitrate to 38 Mbps: network"));
    }

    @Test
    public void compactDeviceInfoAppendsBatteryAndClockWithoutDroppingHealthSpan() {
        Context context = context(Locale.US);
        CharSequence compact = PerformanceOverlay.compactText(context, 119.94f, 120, 8, 0.14f, 4.6f);
        CharSequence withBoth = PerformanceOverlay.withCompactDeviceInfo(compact, "84%", "20:15");
        assertEquals("● 119.9 fps · 8 ms RTT · 0.1% loss · 84% · 20:15", withBoth.toString());
        assertEquals(color(R.color.nj_color_ok), dotColor(withBoth));
        assertEquals("Stream good: 119.9 fps · 8 ms RTT · 0.1% loss · 84% · 20:15",
                PerformanceOverlay.describeCompact(context, withBoth, null));

        // Desktop / Android TV devices with no battery still show the clock cleanly.
        CharSequence clockOnly = PerformanceOverlay.withCompactDeviceInfo(compact, null, "20:15");
        assertEquals("● 119.9 fps · 8 ms RTT · 0.1% loss · 20:15", clockOnly.toString());
        assertEquals(color(R.color.nj_color_ok), dotColor(clockOnly));

        // Waiting-for-video empty base text stays empty so callers show the localized waiting text instead.
        assertEquals("", PerformanceOverlay.withCompactDeviceInfo("", "84%", "20:15").toString());
        assertNull(PerformanceOverlay.withCompactDeviceInfo(null, "84%", "20:15"));
    }

    @Test
    public void theNoticeSaysMbpsInTheUsersLocaleAndTheCompactDescriptionCarriesIt() {
        LinkNoticeStatus floor = LinkNoticeStatus.parse(LinkNoticeStatus.STATE_FLOOR, 150_000, 4_500);
        assertEquals("PC lowered the bitrate to 4.5 Mbps: network",
                PerformanceOverlay.linkNoticeText(context(Locale.US), floor));
        assertEquals("PC hat die Bitrate auf 4,5 Mbps gesenkt: Netzwerk",
                PerformanceOverlay.linkNoticeText(context(Locale.GERMANY), floor));
        CharSequence compact = PerformanceOverlay.compactText(context(Locale.US), 119.94f, 120, 8, 0.14f, 4.6f);
        assertEquals("Stream good: 119.9 fps · 8 ms RTT · 0.1% loss. PC lowered the bitrate to 4.5 Mbps: network",
                PerformanceOverlay.describeCompact(context(Locale.US), compact, floor));
        assertEquals(PerformanceOverlay.describeCompact(context(Locale.US), compact),
                PerformanceOverlay.describeCompact(context(Locale.US), compact, null));
        assertNull(PerformanceOverlay.describeCompact(context(Locale.US), "", floor));
    }

    @Test
    public void compactLeavesOutUnmeasuredValuesAndWaitsWithoutAnyReading() {
        for (float missing : new float[] {-1, Float.NaN, Float.POSITIVE_INFINITY}) {
            assertEquals("● 60.0 fps · 0.0% loss",
                    PerformanceOverlay.compactText(context(Locale.US), 60, 60, missing, 0, 4).toString());
            assertEquals("● 12 ms RTT",
                    PerformanceOverlay.compactText(context(Locale.US), missing, missing, 12, missing, missing).toString());
            assertEquals("", PerformanceOverlay.compactText(context(Locale.US), missing, 60, missing, missing, 4).toString());
        }
        assertNull(PerformanceOverlay.describeCompact(context(Locale.US), ""));
    }

    @Test
    public void compactDotShowsHealthFromLossRoundTripAndShownFrames() {
        assertEquals(PerformanceOverlay.Health.GOOD, PerformanceOverlay.health(119.9f, 120, 8, 0.1f, 4));
        assertEquals(PerformanceOverlay.Health.FAIR, PerformanceOverlay.health(119.9f, 120, 8, 1.2f, 4));
        assertEquals(PerformanceOverlay.Health.FAIR, PerformanceOverlay.health(119.9f, 120, 45, 0, 4));
        assertEquals(PerformanceOverlay.Health.FAIR, PerformanceOverlay.health(100, 120, 8, 0, 4));
        // Decoding slower than one frame of the received rate cannot keep up.
        assertEquals(PerformanceOverlay.Health.FAIR, PerformanceOverlay.health(119.9f, 120, 8, 0, 9));
        assertEquals(PerformanceOverlay.Health.POOR, PerformanceOverlay.health(119.9f, 120, 8, 6, 4));
        assertEquals(PerformanceOverlay.Health.POOR, PerformanceOverlay.health(119.9f, 120, 90, 0, 4));
        assertEquals(PerformanceOverlay.Health.POOR, PerformanceOverlay.health(80, 120, 8, 0, 4));
        assertEquals(PerformanceOverlay.Health.UNKNOWN, PerformanceOverlay.health(-1, 60, -1, -1, 4));
        CharSequence poor = PerformanceOverlay.compactText(context(Locale.US), 30, 60, 120, 7, 4);
        // The lighter red of everything that stands over video.
        assertEquals(color(R.color.media_error), dotColor(poor));
        assertTrue(PerformanceOverlay.describeCompact(context(Locale.US), poor).startsWith("Stream struggling: "));
        // Shape says it as well as colour: a triangle for fair, a cross for poor.
        assertTrue(poor.toString().startsWith("✕ "));
        CharSequence fair = PerformanceOverlay.compactText(context(Locale.US), 119.9f, 120, 8, 1.2f, 4);
        assertTrue(fair.toString().startsWith("▲ "));
        assertTrue(PerformanceOverlay.describeCompact(context(Locale.US), fair).startsWith("Stream fair: "));
    }

    // Regression: a Retroid Pocket 5 (60 Hz panel) streaming 120 fps showed "▲ 103.0 fps" in amber
    // while Moonlight and Artemis showed a healthy 120 fps stream: the screen cannot show more than 60.
    @Test
    public void aStreamFasterThanTheScreenIsJudgedAgainstTheRefreshRateAndSaysSo() {
        assertEquals(PerformanceOverlay.Health.GOOD, PerformanceOverlay.health(60, 120, 60, 8, 0, 4));
        assertEquals(PerformanceOverlay.Health.GOOD, PerformanceOverlay.health(101.5f, 120, 60, 8, 0, 4));
        CharSequence text = PerformanceOverlay.compactText(context(Locale.US), 103, 101.5f, 120, 60, 8, 0, 4);
        assertEquals("● 103.0 fps · 60 Hz screen · 8 ms RTT · 0.0% loss", text.toString());
        assertEquals(PerformanceOverlay.Health.GOOD, healthOf(text));
        assertEquals("● " + context(Locale.GERMANY).getString(com.limelight.R.string.overlay_compact_fps, "103,0")
                        + " · 60-Hz-Bildschirm · 8 ms RTT · 0,0 % Verlust",
                PerformanceOverlay.compactText(context(Locale.GERMANY), 103, 101.5f, 120, 60, 8, 0, 4).toString());
        // Without a known refresh rate the dot judges the received rate as before.
        assertEquals(PerformanceOverlay.Health.POOR, PerformanceOverlay.health(60, 120, -1, 8, 0, 4));
        assertEquals("✕ 103.0 fps · 8 ms RTT · 0.0% loss",
                PerformanceOverlay.compactText(context(Locale.US), 103, 60, 120, -1, 8, 0, 4).toString());
    }

    @Test
    public void framesMissingBelowTheRefreshRateStillTurnTheDotRedWithoutAScreenHint() {
        assertEquals(PerformanceOverlay.Health.POOR, PerformanceOverlay.health(40, 60, 60, 8, 0, 4));
        assertEquals(PerformanceOverlay.Health.FAIR, PerformanceOverlay.health(50, 60, 60, 8, 0, 4));
        // Below the panel rate the frames still judge against the received rate.
        assertEquals(PerformanceOverlay.Health.POOR, PerformanceOverlay.health(40, 60, 120, 8, 0, 4));
        CharSequence text = PerformanceOverlay.compactText(context(Locale.US), 40, 40, 60, 60, 8, 0, 4);
        assertEquals("✕ 40.0 fps · 8 ms RTT · 0.0% loss", text.toString());
        // A 60 fps stream on a 59.94 Hz panel is not faster than the screen.
        assertFalse(PerformanceOverlay.fasterThanScreen(60, 59.94f));
        assertTrue(PerformanceOverlay.fasterThanScreen(120, 60));
        assertFalse(PerformanceOverlay.fasterThanScreen(120, -1));
        assertEquals("● 59.9 fps · 8 ms RTT · 0.0% loss",
                PerformanceOverlay.compactText(context(Locale.US), 59.94f, 59.94f, 60, 59.94f, 8, 0, 4).toString());
        assertEquals(60, PerformanceOverlay.refreshHz(16_666_667L), 0.01f);
        assertEquals(-1, PerformanceOverlay.refreshHz(0), 0);
        assertEquals("✕ 40.0 fps · 8 ms RTT · 0.0% loss", PerformanceOverlay.compactText(context(Locale.US),
                40, 40, 60, PerformanceOverlay.panelHz(0, 60), 8, 0, 4).toString());
    }

    // A PC may send a picture that stands still only twice a second.
    @Test
    public void aStillPicturesDotLeavesOutItsLowRateButNotFramesThatAreNeverShown() {
        assertEquals(PerformanceOverlay.Health.GOOD, PerformanceOverlay.health(1, 2, 60, 8, 0, 4));
        assertEquals(PerformanceOverlay.Health.GOOD, PerformanceOverlay.health(0, 2, 60, 8, 0, 4, 2));
        assertEquals(PerformanceOverlay.Health.POOR, PerformanceOverlay.health(0, 2, 60, 8, 0, 4, 3));
        // A loss of too few frames to judge stands in the text, and the dot stays green.
        PerformanceOverlay.Health unjudged = PerformanceOverlay.health(1, 1, 60, 8, -1, 4);
        CharSequence compact = PerformanceOverlay.compactText(context(Locale.US), 1, 1, 60, 8, 66.7f, unjudged);
        assertEquals("● 1.0 fps · 8 ms RTT · 66.7% loss", compact.toString());
        assertEquals(PerformanceOverlay.Health.GOOD, healthOf(compact));
        CharSequence micro = PerformanceOverlay.microText(context(Locale.US), 1, 8, 66.7f, unjudged);
        assertEquals("● 1 · 8ms · 67%", micro.toString());
        assertEquals(PerformanceOverlay.Health.GOOD, healthOf(micro));
    }

    @Test
    public void theReceivedFrameRateStandsOnceBesideTheShownOne() {
        String text = PerformanceOverlay.statisticsText(context(Locale.US), "1920 × 1080 · HEVC · SDR",
                103, 120, 20.4f, 0.14f, 8, 1, 2.1f, -1, 4.6f, 1.2f, false).toString();
        assertTrue(text, text.startsWith("1920 × 1080 · HEVC · SDR\nFrame rate · 103.0 fps shown · 120.0 fps received\n"));
        String before = PerformanceOverlay.statisticsText(context(Locale.US), "1920 × 1080 · HEVC · SDR",
                -1, -1, -1, -1, -1, -1, -1, -1, -1, -1, false).toString();
        assertTrue(before, before.startsWith("1920 × 1080 · HEVC · SDR\n"));
    }

    @Test
    public void estimatedDisplayDropsAreAPercentageOfASettledWindowAndAPlainDashUnmeasured() {
        assertEquals("Estimated display drops: 2.5% (2 s window ending 5 s ago)",
                PerformanceOverlay.displayDropsText(context(Locale.US), 2.5f));
        for (float missing : new float[] {-1, Float.NaN}) {
            assertEquals("Estimated display drops: — (2 s window ending 5 s ago)",
                    PerformanceOverlay.displayDropsText(context(Locale.US), missing));
        }
        assertEquals("Geschätzte Anzeigeverluste: 2,5% (2-s-Fenster bis vor 5 s)",
                PerformanceOverlay.displayDropsText(context(Locale.GERMANY), 2.5f));
    }

    // Regression (review): a reported rate of 0 Hz made the vsync Long.MAX_VALUE and the overlay said
    // "0 Hz screen" and never judged frames; the Vulkan and PyroWave paths had no vsync at all.
    @Test
    public void anImplausibleVsyncIsAnUnknownRefreshAndTheDisplayModeStandsInForAMissingClock() {
        assertEquals(-1, PerformanceOverlay.refreshHz(Long.MAX_VALUE), 0);
        assertEquals(-1, PerformanceOverlay.refreshHz(999_999L), 0);
        assertEquals(-1, PerformanceOverlay.refreshHz(100_000_001L), 0);
        assertEquals(10, PerformanceOverlay.refreshHz(100_000_000L), 0.001f);
        assertEquals(60, PerformanceOverlay.panelHz(0, 60), 0);
        assertEquals(60, PerformanceOverlay.panelHz(Long.MAX_VALUE, 60), 0);
        assertEquals(120, PerformanceOverlay.panelHz(8_333_333L, 60), 0.01f);
        for (float bad : new float[] {0, -1, Float.NaN, Float.POSITIVE_INFINITY, 5000}) {
            assertEquals(-1, PerformanceOverlay.panelHz(Long.MAX_VALUE, bad), 0);
        }
        // With the refresh unknown the frames judge against the received rate and no hint shows.
        float unknown = PerformanceOverlay.panelHz((long) (1e9 / 0.0), 0);
        assertEquals("✕ 40.0 fps · 8 ms RTT · 0.0% loss",
                PerformanceOverlay.compactText(context(Locale.US), 40, 40, 120, unknown, 8, 0, 4).toString());
    }

    @Test
    public void overlayColoursAreTheNightStatusTokens() {
        // Over video the overlay uses the media (night) tones whatever the app theme is.
        Context context = context(Locale.US);
        assertEquals(androidx.core.content.ContextCompat.getColor(context, com.limelight.R.color.night_status_ok),
                PerformanceOverlay.healthColor(context, PerformanceOverlay.Health.GOOD));
        assertEquals(androidx.core.content.ContextCompat.getColor(context, com.limelight.R.color.night_status_warn),
                PerformanceOverlay.healthColor(context, PerformanceOverlay.Health.FAIR));
        assertEquals(androidx.core.content.ContextCompat.getColor(context, com.limelight.R.color.media_error),
                PerformanceOverlay.healthColor(context, PerformanceOverlay.Health.POOR));
        assertEquals(androidx.core.content.ContextCompat.getColor(context, com.limelight.R.color.night_on_surface_variant),
                PerformanceOverlay.healthColor(context, PerformanceOverlay.Health.UNKNOWN));
    }

    @Test
    public void germanCompactUsesLocalizedNumbersAndWords() {
        CharSequence text = PerformanceOverlay.compactText(context(Locale.GERMANY), 59.94f, 60, 8, 0.14f, 4.6f);
        assertEquals("● 59,9 fps · 8 ms RTT · 0,1 % Verlust", text.toString());
        assertTrue(PerformanceOverlay.describeCompact(context(Locale.GERMANY), text).startsWith("Stream läuft gut: "));
    }

    private static int color(int res) {
        return RuntimeEnvironment.getApplication().getColor(res);
    }

    private static int dotColor(CharSequence text) {
        android.text.style.ForegroundColorSpan[] spans = ((android.text.Spanned) text).getSpans(0, 1,
                android.text.style.ForegroundColorSpan.class);
        assertEquals(1, spans.length);
        return spans[0].getForegroundColor();
    }

    @Test
    public void debugRetainsTimingPercentilesAndDriverFallbackDetails() {
        String detail = "GPU: Turnip\nFallback: system driver\n" +
                "Delay in ms: avg/p95/p99\nDecode: 4.00 / 5.00 / 6.00 (n=600)";
        String text = PerformanceOverlay.debugText(context(Locale.US), "1280 × 720 · PyroWave · HDR",
                "Network RTT: — ms", detail).toString();
        assertTrue(text.startsWith("Video\n1280 × 720"));
        assertTrue(text.contains("\n\nNetwork\nNetwork RTT: — ms"));
        assertTrue(text.endsWith("\n\nDecode\n" + detail));
    }

    @Test
    public void hardwareStatisticsIdentifyEachHostGpuAndPreserveMissingValues() throws Exception {
        HardwareMetrics metrics = HardwareMetrics.parse("{\"version\":1,\"sampled_at_unix_ms\":1000,\"interval_ms\":1000," +
                "\"cpu\":{\"cpu_usage_percent\":41.6},\"gpus\":[" +
                "{\"id\":11520,\"name\":\"AMD Radeon\",\"metrics\":{\"gpu_usage_percent\":50,\"gpu_temperature_c\":47,\"gpu_power_w\":28}}," +
                "{\"id\":7,\"name\":\"\",\"metrics\":{\"gpu_usage_percent\":0}}]}");
        String text = PerformanceOverlay.withHardwareMetrics(context(Locale.US), "Stream stats", metrics, false).toString();
        assertEquals("Stream stats\nPC CPU: 41.6%\nAMD Radeon: 50.0% · 47.0 °C · 28.0 W\n" +
                "PC GPU 2: 0.0% · — °C · — W", text);
        assertFalse(text.contains("11520"));
        assertFalse(text.contains("PC GPU 7"));
        assertFalse(text.contains("Encoder GPU"));
    }

    @Test
    public void hardwareStatisticsUseShortGpuNamesAndNeverShowRawHostIds() throws Exception {
        HardwareMetrics metrics = HardwareMetrics.parse("{\"version\":1,\"sampled_at_unix_ms\":1000,\"interval_ms\":1000," +
                "\"cpu\":{\"cpu_usage_percent\":24.5},\"gpus\":[" +
                "{\"id\":25856,\"name\":\"AMD Radeon(TM) 780M Graphics\",\"metrics\":{\"gpu_usage_percent\":0,\"gpu_temperature_c\":73,\"gpu_power_w\":35,\"gpu_encoder_percent\":0}}," +
                "{\"id\":-2147388038,\"name\":\"NVIDIA GeForce RTX 4070 Laptop GPU\",\"metrics\":{\"gpu_usage_percent\":74.9,\"gpu_encoder_percent\":16.1}}]}");
        String text = PerformanceOverlay.withHardwareMetrics(context(Locale.US), "Stream stats", metrics, false).toString();
        assertEquals("Stream stats\nPC CPU: 24.5%\n" +
                "Radeon 780M: 0.0% · 73.0 °C · 35.0 W · Encoder 0.0%\n" +
                "RTX 4070 Laptop GPU: 74.9% · — °C · — W · Encoder 16.1%", text);
        assertFalse(text.contains("25856"));
        assertFalse(text.contains("-2147388038"));

        // Duplicate GPU names get 1-based suffixes so identical dual cards stay distinguishable.
        HardwareMetrics dual = HardwareMetrics.parse("{\"version\":1,\"sampled_at_unix_ms\":1000,\"interval_ms\":1000," +
                "\"cpu\":{},\"gpus\":[" +
                "{\"id\":101,\"name\":\"NVIDIA GeForce RTX 4090\",\"metrics\":{\"gpu_usage_percent\":10}}," +
                "{\"id\":202,\"name\":\"NVIDIA GeForce RTX 4090\",\"metrics\":{\"gpu_usage_percent\":80}}]}");
        String dualText = PerformanceOverlay.withHardwareMetrics(context(Locale.US), "S", dual, false).toString();
        assertTrue(dualText, dualText.contains("RTX 4090 #1: 10.0%"));
        assertTrue(dualText, dualText.contains("RTX 4090 #2: 80.0%"));

        // Localized named GPU lines keep each locale's punctuation and units.
        String de = PerformanceOverlay.withHardwareMetrics(context(Locale.GERMANY), "S", metrics, false).toString();
        assertTrue(de, de.contains("Radeon 780M: 0,0 % · 73,0 °C · 35,0 W"));
        String fr = PerformanceOverlay.withHardwareMetrics(context(Locale.FRANCE), "S", metrics, false).toString();
        assertTrue(fr, fr.contains("RTX 4070 Laptop GPU : 74,9 % · — °C · — W"));
    }


    @Test
    public void hardwareDebugSeparatesGpuAndBoardPowerAndIncludesEveryReading() throws Exception {
        HardwareMetrics metrics = HardwareMetrics.parse("{\"version\":1,\"sampled_at_unix_ms\":1791712800000,\"interval_ms\":2000," +
                "\"cpu\":{},\"gpus\":[{\"id\":4,\"name\":\"AMD Radeon\",\"metrics\":{" +
                "\"gpu_usage_percent\":20,\"gpu_clock_mhz\":1200,\"gpu_memory_clock_mhz\":900," +
                "\"gpu_temperature_c\":47,\"gpu_hotspot_temperature_c\":51,\"gpu_memory_temperature_c\":50," +
                "\"gpu_voltage_mv\":950,\"gpu_fan_rpm\":0,\"gpu_fan_percent\":0," +
                "\"gpu_power_w\":28,\"gpu_board_power_w\":40,\"gpu_vram_used_mb\":2679,\"gpu_vram_usage_percent\":13.09}}]}");
        String text = PerformanceOverlay.withHardwareMetrics(context(Locale.US), "Decode\np95/p99", metrics, true).toString();
        assertTrue(text.startsWith("Decode\np95/p99\n\nPC hardware (all GPUs)\nPC CPU: —%"));
        assertTrue(text.contains("PC sample: 1791712800000 ms since Unix epoch · Interval: 2000 ms"));
        assertTrue(text.contains("GPU 4 · AMD Radeon"));
        assertTrue(text.contains("Usage: 20.0% · GPU clock: 1200 MHz · Memory clock: 900 MHz"));
        assertTrue(text.contains("GPU: 47.0 °C · Hotspot: 51.0 °C · Memory: 50.0 °C"));
        assertTrue(text.contains("Voltage: 950 mV · Fan: 0 RPM (0.0%)"));
        assertTrue(text.contains("GPU power: 28.0 W · Board power: 40.0 W"));
        assertTrue(text.contains("VRAM: 2679 MB (13.1%)"));
        assertFalse("no encoder line without a reading", text.contains("Video encoder"));
    }

    @Test
    public void encoderLoadShowsOnlyWhereThePcSendsIt() throws Exception {
        HardwareMetrics metrics = HardwareMetrics.parse("{\"version\":1,\"sampled_at_unix_ms\":1,\"interval_ms\":1000," +
                "\"cpu\":{},\"gpus\":[{\"id\":-5,\"name\":\"NVIDIA\",\"metrics\":{\"gpu_usage_percent\":60,\"gpu_encoder_percent\":22.5}}]}");
        String compact = PerformanceOverlay.withHardwareMetrics(context(Locale.US), "S", metrics, false).toString();
        assertTrue(compact, compact.endsWith("NVIDIA: 60.0% · — °C · — W · Encoder 22.5%"));
        String debug = PerformanceOverlay.withHardwareMetrics(context(Locale.US), "S", metrics, true).toString();
        assertTrue(debug, debug.contains("Video encoder: 22.5%"));
    }

    @Test
    public void hardwareMeasurementsLocalizeAndDoNotCarryMissingSamplesForward() throws Exception {
        HardwareMetrics metrics = HardwareMetrics.parse("{\"version\":1,\"sampled_at_unix_ms\":1000,\"interval_ms\":1000," +
                "\"cpu\":{\"cpu_usage_percent\":41.6},\"gpus\":[{\"id\":7,\"name\":\"\",\"metrics\":{}}]}");
        String text = PerformanceOverlay.withHardwareMetrics(context(Locale.GERMANY), "Stream", metrics, true).toString();
        assertTrue(text.contains("PC-CPU: 41,6 %"));
        assertTrue(text.contains("GPU 7 · Unbenannte GPU"));
        assertTrue(text.contains("Lüfter: — U/min (— %)"));
        HardwareMetrics empty = HardwareMetrics.parse("{\"version\":1,\"sampled_at_unix_ms\":2000,\"interval_ms\":1000,\"cpu\":{},\"gpus\":[]}");
        assertEquals("Stream\nPC CPU: —%", PerformanceOverlay.withHardwareMetrics(context(Locale.US), "Stream", empty, false).toString());
        CharSequence base = PerformanceOverlay.statisticsText(context(Locale.US), "AV1", 60, 60, 20, 0, 8, 1, 2, -1, 4, 1, false);
        assertSame(base, PerformanceOverlay.withHardwareMetrics(context(Locale.US), base, null, false));
        assertSame(base, PerformanceOverlay.withHardwareMetrics(context(Locale.US), base, null, true));
    }

    private static PresentJitter.Snapshot pacingWindow() {
        long vsync = 16_666_667L;
        PresentJitter jitter = new PresentJitter();
        jitter.setEnabled(true);
        long ns = 1_000_000_000L;
        jitter.record(ns);
        for (int i = 0; i < 40; i++) {
            ns += (i == 9 ? 3 : i == 30 ? 0 : 1) * vsync + (i == 30 ? 2_000_000L : 0);
            jitter.record(ns);
        }
        return jitter.snapshot(vsync);
    }

    @Test
    public void framePacingShowsAverageJitterHistogramAndTimeline() {
        PresentJitter.Snapshot window = pacingWindow();
        String text = PerformanceOverlay.presentJitterText(context(Locale.US), window);
        assertEquals(String.format(Locale.US, "Frame pacing: %.1f ms · jitter %.2f ms · judder 5.0%%\n",
                window.averageMs, window.jitterMs) +
                "Vsyncs per frame: 0: 2.5% · 1: 95.0% · 3: 2.5%\n" +
                "▁▁▃▁▁▁▁▁▁▁", text);
    }

    @Test
    public void framePacingFromReleaseTimesSaysSo() {
        PresentJitter.Snapshot window = pacingWindow();
        window.releaseTime = true;
        String text = PerformanceOverlay.presentJitterText(context(Locale.US), window);
        assertTrue(text, text.startsWith(String.format(Locale.US,
                "Frame pacing (release time): %.1f ms · jitter %.2f ms · judder 5.0%%\n", window.averageMs, window.jitterMs)));
        assertTrue(text, text.endsWith("Vsyncs per frame: 0: 2.5% · 1: 95.0% · 3: 2.5%\n▁▁▃▁▁▁▁▁▁▁"));
        text = PerformanceOverlay.presentJitterText(context(Locale.GERMANY), window);
        assertTrue(text, text.startsWith("Bildtakt (Freigabezeit): "));
    }

    // Regression: 120 fps on a 60 Hz panel put every interval on the half-vsync rounding edge, so noise
    // split them between 0 and 1 vsyncs and read as 14.2% judder.
    @Test
    public void judderIsNotMeasuredWhenTheStreamIsFasterThanTheScreen() {
        PresentJitter.Snapshot window = pacingWindow();
        String text = PerformanceOverlay.presentJitterText(context(Locale.US), window, 120);
        assertEquals(String.format(Locale.US,
                "Frame pacing: %.1f ms · jitter %.2f ms · judder not measured: stream faster than screen",
                window.averageMs, window.jitterMs), text);
        window.releaseTime = true;
        assertTrue(PerformanceOverlay.presentJitterText(context(Locale.US), window, 120)
                .startsWith("Frame pacing (release time): "));
        assertTrue(PerformanceOverlay.presentJitterText(context(Locale.GERMANY), window, 120)
                .endsWith("Ruckler nicht gemessen: Stream schneller als Bildschirm"));
        // At or below the refresh rate, or with the stream rate unknown, judder is counted as before.
        window.releaseTime = false;
        for (float fps : new float[] {60, 59, -1}) {
            assertEquals(PerformanceOverlay.presentJitterText(context(Locale.US), window),
                    PerformanceOverlay.presentJitterText(context(Locale.US), window, fps));
        }
        assertTrue(PerformanceOverlay.presentJitterText(context(Locale.US), window, 60).contains("judder 5.0%"));
    }

    @Test
    public void framePacingUsesTheLocaleAndIsLeftOutWithoutAWindow() {
        String text = PerformanceOverlay.presentJitterText(context(Locale.GERMANY), pacingWindow());
        assertTrue(text, text.startsWith("Bildtakt: "));
        assertTrue(text, text.contains("Ruckler 5,0 %"));
        assertTrue(text, text.contains("VSyncs pro Bild: 0: 2,5% · 1: 95,0% · 3: 2,5%"));
        assertNull(PerformanceOverlay.presentJitterText(context(Locale.US), null));
    }

    @Test
    public void statisticsRequiresConfirmedDisplayAndRoundsTheBoundUp() {
        Context us = context(Locale.US);
        assertEquals("Capture to display: 14.3 ms (±1.1 ms)",
                PerformanceOverlay.captureDisplayLine(us, true, 14_250, 1_001));
        assertNull(PerformanceOverlay.captureDisplayLine(us, false, 14_250, 1_001));
        assertNull(PerformanceOverlay.captureDisplayLine(us, true, -1, 0));
        assertNull(PerformanceOverlay.captureDisplayLine(us, true, 0, -1));
        assertEquals("Aufnahme bis Anzeige: 14,3 ms (±1,1 ms)",
                PerformanceOverlay.captureDisplayLine(context(Locale.GERMANY), true, 14_250, 1_001));
    }

    @Test
    public void captureLatencyLineShowsConservativeUncertaintyAndIdentifiesTheEndpoint() {
        assertEquals("Latency: 14.2 ms (±1.4 ms) · p95 18.6 ms capture to display",
                PerformanceOverlay.captureLatencyLine(true, 14_240L, 18_610L, 1_320L));
        assertEquals("Latency: 9.1 ms (±0.5 ms) · p95 11.4 ms capture to submit",
                PerformanceOverlay.captureLatencyLine(false, 9_050L, 11_400L, 410L));
        assertNull(PerformanceOverlay.captureLatencyLine(true, -1L, 12_000L, 1_000L));
        assertNull(PerformanceOverlay.captureLatencyLine(true, 10_000L, 12_000L, -1L));
    }
}
