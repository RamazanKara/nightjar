package com.limelight.binding.video;

import java.time.Instant;
import java.time.temporal.ChronoUnit;
import java.util.Locale;

import android.media.MediaCodec.CodecException;
import android.media.MediaCodecInfo;
import android.media.MediaFormat;
import android.os.Build;
import android.os.SystemClock;

import com.limelight.LimeLog;
import com.limelight.R;
import com.limelight.nvstream.jni.MoonBridge;
import com.limelight.nvstream.jni.NightjarPolicyJni;
import com.limelight.nvstream.jni.StreamEngine;
import com.limelight.preferences.HdrFormatChoice;
import com.limelight.preferences.PreferenceConfiguration;
import com.limelight.utils.RecentStreams;

/**
 * Formats the live performance overlay, recent-stream problem-report rows,
 * pacing summaries, and {@link MediaCodecDecoderRenderer.RendererException}
 * diagnostics for {@link MediaCodecDecoderRenderer}.
 */
final class MediaCodecOverlayReport {
    private MediaCodecOverlayReport() {}

    /** This stream's line in the problem report: only device names and counters, no address. */
    static void addRecentStreamRow(MediaCodecDecoderRenderer r) {
        boolean pyroWave = (r.videoFormat & MoonBridge.VIDEO_FORMAT_MASK_PYROWAVE) != 0;
        if (r.streamStartMs < 0 || (!pyroWave && r.activeDecoderName == null)) return;
        long startMs = r.streamStartMs;
        r.streamStartMs = -1;
        VulkanRendererBridge vulkan = r.vulkanRenderer;
        // The last stats window's presents, which flipStatsWindow has not taken yet.
        r.vulkanHelper.report.drain(r, vulkan);
        r.activeWindowVideoStats.totalFramesRendered += r.pendingRenderedFrames.getAndSet(0);
        VideoStats total = new VideoStats();
        total.add(r.globalVideoStats);
        total.add(r.activeWindowVideoStats);
        KeyframeSafetyNet safetyNet = r.keyframeSafetyNet;
        KeyframeSafetyNet.Counts repairs = r.repairCounts;
        MediaFormat output = r.outputFormat;
        boolean rfi = r.refFrameInvalidationActive;
        boolean lowLatency = r.configuredFormat != null && MediaCodecHelper.asksForAndroidLowLatency(r.configuredFormat);
        String vulkanLine = vulkan != null ? vulkan.getDiagnosticsText() : null;
        if (vulkanLine == null) vulkanLine = r.vulkanHelper.vulkanDiagnostics;
        r.vulkanHelper.vulkanDiagnostics = null;
        String vulkanUse = r.vulkanHelper.report.takeRowPart();
        String directHdr10PlusLine = describeDirectHdr10Plus(r);
        String customFlagsSummary = describeCustomFlags(r);
        String picture = describePicture(r);
        boolean hdrStream = r.prefs.enableHdr || Boolean.TRUE.equals(r.currentHdrMode) || r.vulkanHelper.hdrBeforeSdr != null;
        String hdrDisplayLine = hdrStream ? r.hdrDisplayDiagnostics.summary(r.outputDisplay) : null;
        HdrDisplayDiagnostics.StaticMetadataState beforeSdr = r.vulkanHelper.metadataBeforeSdr;
        String hdrMetaLine = hdrStream && !pyroWave && r.packing == null
                ? "hdr meta " + (beforeSdr != null && !Boolean.TRUE.equals(r.currentHdrMode)
                        ? beforeSdr.label + ", SDR at the end" : r.hdrStaticMetadataState.get().label) : null;
        String row = Instant.ofEpochMilli(startMs).truncatedTo(ChronoUnit.SECONDS) + " " +
                (SystemClock.uptimeMillis() - r.streamStartUptimeMs) / 1000 + " s" +
                " | " + (pyroWave ? "PyroWave" : r.activeDecoderName + " " + configuredMime(r)) +
                " | " + r.initialWidth + "x" + r.initialHeight + " " + r.refreshRate + " fps" +
                " HDR " + onOff(Boolean.TRUE.equals(r.currentHdrMode) || r.vulkanHelper.hdrBeforeSdr != null) +
                (r.getPreferredColorRange() == MoonBridge.COLOR_RANGE_FULL ? " full range" : "") +
                " | picture " + picture +
                (hdrDisplayLine != null ? " | " + hdrDisplayLine : "") +
                (hdrMetaLine != null ? " | " + hdrMetaLine : "") +
                " | engine " + StreamEngine.label() +
                " | low latency " + onOff(lowLatency) + ", vendor " + describeVendor(r) +
                (customFlagsSummary != null ? ", custom flags " + customFlagsSummary : "") +
                ", hints " + onOff(r.prefs.phonePerformanceHints) + ", RFI " + onOff(rfi) +
                ", keyframe net " + onOff(safetyNet != null) +
                " | frames in " + r.numFramesIn + " out " + r.numFramesOut + " rendered " + total.totalFramesRendered +
                " lost " + total.framesLost + " in " + total.frameLossEvents + " events" +
                " | " + describePacing(r) +
                describeScreen(r) +
                " | dropped " + r.frameLatencyStats.describeDrops(r.numFramesOut - total.totalFramesRendered) +
                " | decode avg " + r.telemetry.averageDecodeText() +
                " | keyframes " + r.telemetry.keyframesReceived + ", largest " + r.telemetry.largestKeyframeBytes + " B" +
                (repairs != null ? " | " + repairs.describe() : "") +
                " | input waits " + r.telemetry.inputStalls.total() + ", worst " + r.telemetry.inputStalls.totalMaxMs() + " ms" +
                ", input buffer " + r.telemetry.inputBufferBytes + " B, " + r.telemetry.receiveBufferStats() +
                r.framePresenter.surfaceStamps.report() +
                " | output " + (output == null ? "none" : FullRangePolicy.outputDescription(output)) +
                (directHdr10PlusLine != null ? " | " + directHdr10PlusLine : "") +
                (vulkanUse != null ? " | " + vulkanUse : "") +
                (vulkanLine != null ? " | " + vulkanLine : "") +
                " | hottest " + thermalName(r.hottestThermalLevel) + ", thermal protection " + onOff(r.prefs.thermalProtection);
        RecentStreams.add(row);
        logStreamSummary(row);
        r.vulkanHelper.hdr10PlusSeen = false;
        r.vulkanHelper.hdrBeforeSdr = null;
        r.vulkanHelper.metadataBeforeSdr = null;
        r.repairCounts = null;
        r.hottestThermalLevel = ThermalMonitor.NORMAL;
    }

    /** The report log keeps 300 characters a line: the row goes in lines of whole " | " parts. */
    private static void logStreamSummary(String row) {
        String[] parts = row.split(" \\| ");
        StringBuilder line = new StringBuilder();
        boolean continued = false;
        for (int i = 0; i < parts.length; i++) {
            if (line.length() > 0 && line.length() + 3 + parts[i].length() > 270) {
                LimeLog.info("Stream summary: " + (continued ? "| " : "") + line + " |");
                line.setLength(0);
                continued = true;
            }
            line.append(line.length() > 0 ? " | " : "").append(parts[i]);
        }
        LimeLog.info("Stream summary: " + (continued ? "| " : "") + line);
    }

    /** The row's words for the picture, the same as on a computer: chroma, depth and HDR format, and why it is less than was asked for. */
    private static String describePicture(MediaCodecDecoderRenderer r) {
        return NightjarPolicyJni.videoPictureReport(r.videoFormat, r.packing != null,
                r.prefs.enableYuv444 && r.codecSelector.native444Picked, r.codecSelector.without444, describeHdr(r));
    }

    /** The HDR format as the overlay names it, or why the stream has less than was asked for; null for plain SDR. */
    private static String describeHdr(MediaCodecDecoderRenderer r) {
        String packedDrop = r.packing == null ? null : r.codecSelector.packedHdrDrop;
        if (packedDrop != null) return "SDR, HDR off: " + packedDrop;
        if (!Boolean.TRUE.equals(r.currentHdrMode)) {
            if (r.vulkanHelper.hdrBeforeSdr != null) return r.vulkanHelper.hdrBeforeSdr + ", SDR at the end";
            boolean asked = (r.videoFormat & MoonBridge.VIDEO_FORMAT_MASK_10BIT) != 0 && !r.codecSelector.sdr10;
            return !asked ? null : r.currentHdrMode == null ? "no HDR report from the PC" : "SDR (the PC reports SDR)";
        }
        boolean hdr10Plus = r.vulkanHelper.noteHdr10PlusSeen();
        if (r.packing != null) return hdr10Plus ? "HDR10+" : r.vulkanHelper.packedHdr10PlusText(true);
        int format = r.announcedHdrFormat;
        if (hdr10Plus || HdrFormatPolicy.dolbyVision(format) ||
                HdrFormatPolicy.transfer(format) == MediaFormat.COLOR_TRANSFER_HLG) {
            return HdrFormatPolicy.overlayWord(format, r.dolbyVisionActive, hdr10Plus);
        }
        // PyroWave carries no HDR10+.
        if ((r.videoFormat & MoonBridge.VIDEO_FORMAT_MASK_PYROWAVE) != 0) return "HDR10";
        boolean hdr10Only = r.prefs.hdrFormat == HdrFormatChoice.HDR10;
        boolean screen = r.vulkanHelper.screenHasHdr10Plus();
        boolean vulkan = r.vulkanRenderer != null;
        boolean none = (vulkan ? r.vulkanHdr10Plus : r.directHdr10Plus) &&
                (vulkan ? r.vulkanHdr10PlusNoted : r.directHdr10PlusNoted) == null;
        // With metadata that reached no screen, the row's direct or Vulkan part says why.
        return hdr10Only || !screen || none ?
                PackedHdr10Plus.describe(hdr10Only, screen, true, false, null, true) : "HDR10";
    }

    /** Before the PC's switch to SDR resets what {@link #describeHdr} reads: the row is about all of the stream. */
    static void noteHdrBeforeSdr(MediaCodecDecoderRenderer r) {
        if (Boolean.TRUE.equals(r.currentHdrMode)) {
            r.vulkanHelper.hdrBeforeSdr = describeHdr(r);
            r.vulkanHelper.metadataBeforeSdr = r.hdrStaticMetadataState.get();
        }
    }

    private static String describePacing(MediaCodecDecoderRenderer r) {
        long refreshNs;
        synchronized (r.vsyncMonitor) {
            refreshNs = r.outputVsyncAvailable ? r.vsyncIntervalNs : 0;
        }
        int pacing = r.prefs.framePacing;
        return "pacing " + (pacing == PreferenceConfiguration.FRAME_PACING_MIN_LATENCY ? (r.prefs.ultraLowLatency ? "ultra low latency" : "low latency") :
                pacing == PreferenceConfiguration.FRAME_PACING_BALANCED ? "balanced" :
                pacing == PreferenceConfiguration.FRAME_PACING_CAP_FPS ? "frame rate limit" :
                pacing == PreferenceConfiguration.FRAME_PACING_MAX_SMOOTHNESS ? "smoothest" : "mode " + pacing) +
                (pacing == PreferenceConfiguration.FRAME_PACING_BALANCED ? " (release passes as outputs came out " +
                        r.balancedOnOutput + ", outputs queued for vsync " + r.balancedOnVsync + ")" : "") +
                describeBunches(r) +
                (r.sourceBeat.planned() > 0 ? ", in the game's own rhythm " + r.sourceBeat.planned() + ", " +
                        r.sourceBeat.held() + " held a refresh" : "") +
                (r.vsyncPacer.externalHold != null ? ", Balanced on an external display: " +
                        r.vsyncPacer.externalHold.held() + " held a refresh" : "") +
                (r.vulkanOutputs > 0 ? ", Vulkan renderer " + r.vulkanOutputs + " outputs" : "") +
                // Fractional V-Sync, or Smoothest and the FPS limit at a whole multiple (smoothDisplayNs).
                (r.heldAnchorRefreshes > 1 ? ", each frame held " + r.heldAnchorRefreshes + " refreshes" : "") +
                describeLowLatencyReleaseMode(r) +
                ", PC frame times " + describeHostFrameTimes(r) +
                ", " + describePhaseReporting(r) +
                ", ARR screen " + onOff(r.outputHasArrSupport) +
                ", VRR " + onOff(r.prefs.vrr) +
                ", vsync " + (refreshNs > 0 ? String.format(Locale.ROOT, "%.2f ms", refreshNs / 1e6) : "unknown");
    }

    /** Two parts of the row: what was planned for the screen, and what it did where the device says so. */
    private static String describeScreen(MediaCodecDecoderRenderer r) {
        long refreshNs;
        synchronized (r.vsyncMonitor) {
            refreshNs = r.vsyncIntervalNs;
        }
        String plan = describePlan(r.refreshSlots);
        String atOnce = describeAtOnce(r.shownAtOnce);
        String screen = r.frameLatencyStats.describeScreen(refreshNs);
        return (plan != null ? " | " + plan : "") + (atOnce != null ? " | " + atOnce : "") + (screen != null ? " | " + screen : "");
    }

    /**
     * What became of the pictures that got a refresh of their own. A picture whose refresh the next one
     * took was never seen, however even the counts look, so the row says that first.
     */
    static String describePlan(RefreshSlots slots) {
        long pictures = slots.planned() + slots.shared();
        if (pictures == 0) return null;
        return "planned for the screen " + pictures + ": " + slots.shared() + " nobody saw (the next one took their refresh), " +
                slots.givenBack() + " of them to give a spare refresh back; " + slots.late() + " times no new one was ready, so " +
                slots.repeated() + " refreshes showed the one before again";
    }

    /** The same for Ultra low latency, where no picture gets a refresh planned. */
    static String describeAtOnce(ShownAtOnce shown) {
        if (shown.pictures() == 0) return null;
        return "sent to the screen at once " + shown.pictures() + ": " + shown.unseen() +
                " nobody saw (the next one took their refresh); " + shown.late() + " times no new one was ready, so " +
                shown.repeated() + " refreshes showed the one before again";
    }

    private static String describeBunches(MediaCodecDecoderRenderer r) {
        long times = r.bunches.opened();
        return times > 0 ? ", pictures came in bunches " + times + (times == 1 ? " time, " : " times, ") +
                r.bunches.waited() + " waited behind another" : "";
    }

    private static String describeLowLatencyReleaseMode(MediaCodecDecoderRenderer r) {
        return r.framePresenter != null ? r.framePresenter.describeReleaseMethod() : "";
    }

    private static String describeHostFrameTimes(MediaCodecDecoderRenderer r) {
        if (!r.hostFrameTimes) return "off";
        String summary = r.hostFrameClock.summary();
        return summary != null ? "on (" + summary + ")" : "on";
    }

    private static String describePhaseReporting(MediaCodecDecoderRenderer r) {
        String off = !r.prefs.phaseLock ? "off in settings" : !r.hostPhaseLock ? "other PC" :
                r.vsyncPacer.adaptiveInUse() ? "adaptive screen" : r.phaseReports > 0 ? null :
                r.telemetry.phaseLockOff != null ? r.telemetry.phaseLockOff :
                r.vulkanOutputs > 0 ? "Vulkan" : r.balancedOnVsync > 0 ? "Balanced queue" : "no reports";
        return "client phase reporting " + (off == null ? "on (host steering unconfirmed)" : "off (" + off + ")") + ", report batches " + r.phaseReports;
    }

    private static String thermalName(int level) {
        return level == ThermalMonitor.HOT ? "hot" : level == ThermalMonitor.WARM ? "warm" : "normal";
    }

    private static String configuredMime(MediaCodecDecoderRenderer r) {
        return r.configuredFormat == null ? "" : r.configuredFormat.getString(MediaFormat.KEY_MIME);
    }

    private static String onOff(boolean on) {
        return on ? "on" : "off";
    }

    /**
     * Concise direct-surface HDR10+ dynamic metadata status for recent-stream problem-report rows
     * ({@code nightjar-problem.txt}), or null when standard HDR10/SDR/Vulkan/Dolby Vision is active (nightjar#272).
     */
    static String describeDirectHdr10Plus(MediaCodecDecoderRenderer r) {
        if (r.vulkanRenderer != null || r.upscaler != null || r.packing != null ||
                r.dolbyVisionActive || (r.videoFormat & MoonBridge.VIDEO_FORMAT_MASK_PYROWAVE) != 0 ||
                !r.directHdr10Plus || !Boolean.TRUE.equals(r.currentHdrMode)) {
            return null;
        }
        boolean active = MediaCodecHdrControl.directPassesHdr10Plus(r);
        if (!active && r.directHdr10PlusNoted == null) {
            return null;
        }
        StringBuilder flags = new StringBuilder();
        if (r.directHdr10PlusNoted != null) appendFlag(flags, "sei");
        if (r.directHdr10PlusParamApplied) appendFlag(flags, "param");
        else if (r.directHdr10PlusParamRefused) appendFlag(flags, "refused");
        if (r.directHdr10PlusProfileSupported) appendFlag(flags, "profile");
        if (r.directHdr10PlusOutputConfirmed) appendFlag(flags, "out");
        return (active ? "hdr10+ direct (" : "hdr10+ direct inactive (") + flags + ")";
    }

    private static void appendFlag(StringBuilder sb, String flag) {
        if (sb.length() > 0) sb.append('/');
        sb.append(flag);
    }

    /** neverSeen: pictures released to the screen whose refresh the next one took. */
    static String formatPacingDropsLine(String drops, long neverSeen) {
        boolean hasDrops = drops != null && !drops.isEmpty() && !"none".equals(drops);
        if (!hasDrops && neverSeen <= 0) return null;
        if (!hasDrops) return "Never seen: " + neverSeen + ", the next one took their refresh";
        if (neverSeen > 0) return "Discarded before display: " + drops + " | never seen " + neverSeen;
        return "Discarded before display: " + drops;
    }

    /** How long before their real deadline outputs are ready: the PC was told one that is roomNs earlier. */
    static String formatReadyLine(int reportedUs, long roomNs) {
        return "Timed to your screen: ready " + MediaCodecTelemetry.metric((reportedUs + roomNs / 1000) / 1000f, " ms") + " before its refresh";
    }

    static String formatAudioDiagnosticsLine(int codec, int bitrateKbps, int channels, int sampleRateHz, int bitDepth) {
        if (codec == 0 && channels <= 0) return null;
        StringBuilder sb = new StringBuilder("Audio: ");
        boolean any = false;
        String codecName = codec == MoonBridge.AUDIO_CODEC_OPUS ? "Opus"
                : codec == MoonBridge.AUDIO_CODEC_PCM ? "PCM"
                : codec == MoonBridge.AUDIO_CODEC_AC3 ? "AC-3"
                : codec == MoonBridge.AUDIO_CODEC_EAC3 ? "E-AC-3"
                : null;
        if (codecName != null) {
            sb.append(codecName);
            any = true;
        }
        if (bitrateKbps > 0) {
            if (any) sb.append(" · ");
            sb.append(java.math.BigDecimal.valueOf(bitrateKbps, 3).stripTrailingZeros().toPlainString()).append(" Mbps");
            any = true;
        }
        if (channels > 0) {
            if (any) sb.append(" · ");
            sb.append(channels == 2 ? "stereo"
                    : channels == 6 ? "5.1"
                    : channels == 8 ? "7.1"
                    : channels + " ch");
            any = true;
        }
        if (sampleRateHz > 0) {
            if (any) sb.append(" · ");
            if (sampleRateHz % 1000 == 0) {
                sb.append(sampleRateHz / 1000).append(" kHz");
            } else {
                sb.append(String.format(Locale.US, "%.1f kHz", sampleRateHz / 1000.0));
            }
            any = true;
        }
        if (bitDepth > 0) {
            if (any) sb.append(" · ");
            sb.append(bitDepth).append("-bit");
        }
        return sb.toString();
    }

    /** Once a second, with the overlay on or off: the Control Center's light goes by it too. */
    static void judgeHealth(MediaCodecDecoderRenderer r) {
        MediaCodecTelemetry t = r.telemetry;
        VideoStatsFps fps = t.overlayFps;
        if (fps == null) return;
        float[] rates = r.frameLatencyStats.getFrameRates(System.nanoTime());
        float shown = PerformanceOverlay.healthFps(rates);
        long rttInfo = MoonBridge.getEstimatedRttInfo();
        t.unshownTicks = NightjarPolicyJni.overlayUnshownTicks(t.unshownTicks, shown, rates[0]);
        t.health = PerformanceOverlay.health(shown, rates[0], panelHz(r), rttInfo == -1 ? -1 : (int) (rttInfo >> 32),
                fps.judgedLossPercent, t.getDecodeTimeMs(), t.unshownTicks);
    }

    private static float panelHz(MediaCodecDecoderRenderer r) {
        long vsyncNs;
        synchronized (r.vsyncMonitor) {
            vsyncNs = r.vsyncIntervalNs;
        }
        return PerformanceOverlay.panelHz(vsyncNs, r.outputDisplay == null ? -1 : r.outputDisplay.getMode().getRefreshRate());
    }

    static void updatePerformanceOverlay(MediaCodecDecoderRenderer r) {
        MediaCodecTelemetry t = r.telemetry;
        VideoStatsFps fps = t.overlayFps;
        if (r.perfListener == null || fps == null) return;
        float[] frameRates = r.frameLatencyStats.getFrameRates(System.nanoTime());
        // Rendered FPS counts frames submitted for display, like other Moonlight clients;
        // compositor confirmations (stage 2) only feed the latency diagnostics.
        String shownFps = MediaCodecTelemetry.metric(PerformanceOverlay.renderedFps(frameRates), " fps");
        float displayDropPercent = r.frameLatencyStats.getDisplayDropPercent(System.nanoTime());
        boolean mediaCodec = (r.videoFormat & MoonBridge.VIDEO_FORMAT_MASK_PYROWAVE) == 0;
        long rttInfo = MoonBridge.getEstimatedRttInfo();
        float networkMs = rttInfo == -1 ? -1 : (int) (rttInfo >> 32);
        float varianceMs = rttInfo == -1 ? -1 : (int) rttInfo;
        String codec = (r.videoFormat & MoonBridge.VIDEO_FORMAT_MASK_PYROWAVE) != 0 ? "PyroWave" :
                (r.videoFormat & MoonBridge.VIDEO_FORMAT_MASK_AV1) != 0 ? "AV1" :
                (r.videoFormat & MoonBridge.VIDEO_FORMAT_MASK_H265) != 0 ? "HEVC" : "H.264";
        boolean hdr10PlusActive = r.vulkanHelper.vulkanPassesHdr10Plus() || r.vulkanHelper.packedPassesHdr10Plus() ||
                MediaCodecHdrControl.directPassesHdr10Plus(r);
        String color = Boolean.TRUE.equals(r.currentHdrMode) ?
                HdrFormatPolicy.overlayWord(r.announcedHdrFormat, r.dolbyVisionActive, hdr10PlusActive) :
                Sdr10Policy.overlayColor((r.videoFormat & MoonBridge.VIDEO_FORMAT_MASK_10BIT) != 0, r.codecSelector.sdr10, r.currentHdrMode);
        String stream = r.reconfigure.streamWidth + " × " + r.reconfigure.streamHeight + " · " + codec + " · " + color;
        StringBuilder video = new StringBuilder();
        video.append(stream).append('\n');
        video.append(r.context.getString(R.string.perf_overlay_resolution_source, r.context.getString(
                r.prefs.resolutionFollowsScreen ?
                        (r.prefs.fromPcProfile ? R.string.resolution_source_native_profile : R.string.resolution_source_native) :
                        (r.prefs.fromPcProfile ? R.string.resolution_source_fixed_profile : R.string.resolution_source_fixed))))
                .append('\n');
        if (r.prefs.layersText != null) {
            video.append(r.prefs.layersText).append('\n');
        }
        if (r.prefs.hostDisplay != null) {
            video.append(r.context.getString(R.string.perf_overlay_host_display,
                    r.context.getString(r.prefs.hostDisplay.label))).append('\n');
        }
        video.append(r.context.getString(R.string.perf_overlay_incomingfps, frameRates[0])).append('\n');
        video.append(r.context.getString(R.string.perf_overlay_shownfps, shownFps)).append('\n');
        if (frameRates[2] >= 0) {
            video.append(r.context.getString(R.string.perf_overlay_onscreenfps,
                    MediaCodecTelemetry.metric(frameRates[2], " fps"))).append('\n');
        }
        video.append(PerformanceOverlay.displayDropsText(r.context, displayDropPercent)).append('\n');
        long vsyncNs;
        synchronized (r.vsyncMonitor) {
            vsyncNs = r.vsyncIntervalNs;
        }
        String pacing = PerformanceOverlay.presentJitterText(r.context, r.frameLatencyStats.presentJitter(vsyncNs),
                frameRates[0]);
        if (pacing != null) video.append(pacing).append('\n');
        // Packed full chroma travels as a 4:2:0 stream twice as tall, but the picture shown is 4:4:4.
        video.append(r.packing != null ? "YUV 4:4:4 (packed)" :
                (r.videoFormat & MoonBridge.VIDEO_FORMAT_MASK_YUV444) != 0 ? "YUV 4:4:4" : "YUV 4:2:0");
        if ((r.videoFormat & MoonBridge.VIDEO_FORMAT_MASK_10BIT) != 0) {
            video.append(" 10-bit");
        }
        String network = PerformanceOverlay.videoText(r.context, t.receivedVideoMbps, t.wireMbps) + '\n' +
                (fps.decoderDrops > 0 ? r.context.getString(R.string.perf_overlay_decoder_drops, fps.decoderDrops) + '\n' : "") +
                PerformanceOverlay.networkText(r.context, networkMs, varianceMs, fps.lossPercent);
        StringBuilder decode = new StringBuilder(t.decoderDiagnostics);
        decode.append('\n').append(r.context.getString(R.string.perf_overlay_streaming_engine, StreamEngine.summary()));
        // The timing block below already lists decode time; show it here only without that block.
        if (mediaCodec && t.latencyOverlay.isEmpty()) {
            decode.append('\n').append(t.shownDecodeTimeMs >= 0 ? r.context.getString(R.string.perf_overlay_dectime, t.shownDecodeTimeMs) :
                    r.context.getString(R.string.latency_input_output) + ": " + r.context.getString(R.string.latency_unavailable));
        }
        if (!mediaCodec) {
            decode.append('\n').append(r.context.getString(R.string.perf_overlay_pyrowave_submit,
                    PerformanceOverlay.measurement(r.context.getResources().getConfiguration().locale, t.shownDecodeTimeMs, "%.2f")));
            int gpuUs = r.pyroWaveRenderer.getLastGpuDecodeUs();
            float[] waits = r.pyroWaveRenderer.getWaits();
            decode.append('\n').append(MediaCodecTelemetry.formatPyroWaveStats(t.pyroWaveLossPercent, t.pyroWaveQueueDelayMs, gpuUs))
                    .append("\nWaits per frame: free planes ").append(MediaCodecTelemetry.metric(waits[0], " ms"))
                    .append(" | screen image ").append(MediaCodecTelemetry.metric(waits[1], " ms"))
                    .append("\nReplaced by a newer frame: before decode ").append(MediaCodecTelemetry.metric(t.pyroWaveSkippedPercent, "%"))
                    .append(" | before display ").append(MediaCodecTelemetry.metric(waits[2], "%"));
            String hostTimes = PyroWaveDecoderRenderer.hostTimesLine(waits[3]);
            if (hostTimes != null) decode.append('\n').append(hostTimes);
            if (MoonBridge.isPyroWaveEarlyStream()) {
                decode.append('\n').append(PyroWaveDecoderRenderer.earlyRecordsLine(r.pyroWaveRenderer.getEarlyRecords()));
            }
        }
        int leadUs = MoonBridge.getPhaseLockLeadUs();
        if (leadUs != Integer.MIN_VALUE) decode.append('\n').append(formatReadyLine(leadUs, r.vsyncPacer.reportedRoomNs()));
        String writtenLine = mediaCodec ? r.writtenTimes.describe() : null;
        if (writtenLine != null) decode.append('\n').append(writtenLine);
        String hostFrameLine = r.hostFrameTimes && mediaCodec ? r.hostFrameClock.overlayLine() : null;
        if (hostFrameLine != null) decode.append('\n').append(hostFrameLine);
        String schedulerLine = r.hostFrameTimes && mediaCodec ? r.presentScheduler.overlayLine() : null;
        if (schedulerLine != null) decode.append('\n').append(schedulerLine);
        String dropsLine = mediaCodec ?
                formatPacingDropsLine(r.frameLatencyStats.describeDrops(0),
                        r.refreshSlots.shared() + r.shownAtOnce.unseen()) : null;
        if (dropsLine != null) decode.append('\n').append(dropsLine);
        decode.append('\n').append(r.vulkanHelper.upscalingStats());
        DeviceFrameGeneration generation = r.vulkanHelper.frameGeneration;
        String generationLine = generation == null ? null :
                generation.overlayLine(r.context, PerformanceOverlay.renderedFps(frameRates));
        if (generationLine != null) decode.append('\n').append(generationLine).append(generation.debugDetail());
        String audioLine = formatAudioDiagnosticsLine(
                t.audioCodec, t.audioBitrateKbps, t.audioChannels, t.audioSampleRateHz, t.audioBitDepth);
        if (audioLine != null) decode.append('\n').append(audioLine);
        decode.append('\n').append(t.thermalStats());
        MoonBridge.tickCaptureClockProbe();
        long[] captureLatencyBuf = new long[4];
        String displayLatency = null;
        if (MoonBridge.captureLatencyStats(captureLatencyBuf)) {
            displayLatency = PerformanceOverlay.captureDisplayLine(r.context,
                    captureLatencyBuf[0] != 0 && r.frameLatencyStats.displayTimesUsable(),
                    captureLatencyBuf[1], captureLatencyBuf[3]);
            String captureLatencyDebugLine = PerformanceOverlay.captureLatencyLine(
                    captureLatencyBuf[0] != 0, captureLatencyBuf[1], captureLatencyBuf[2], captureLatencyBuf[3]);
            if (captureLatencyDebugLine != null) {
                decode.append('\n').append(captureLatencyDebugLine);
            }
        }
        decode.append('\n').append(t.latencyOverlay);
        double[][] timings = t.recentLatencySummary;
        float panelHz = panelHz(r);
        CharSequence statsText = PerformanceOverlay.statisticsText(r.context, stream, PerformanceOverlay.renderedFps(frameRates),
                frameRates[0], t.receivedVideoMbps, t.wireMbps, fps.lossPercent,
                networkMs, varianceMs, t.shownHostProcessingMs,
                PerformanceOverlay.average(timings, FrameLatencyStats.HOST_SENT_STAGE), t.shownDecodeTimeMs,
                PerformanceOverlay.average(timings, 2), !mediaCodec);
        statsText = PerformanceOverlay.withLine(statsText, displayLatency);
        statsText = PerformanceOverlay.withDecoderDrops(r.context, statsText, fps.decoderDrops);
        statsText = PerformanceOverlay.withLine(statsText, generationLine);
        statsText = PerformanceOverlay.withLine(statsText, t.heatLine());
        statsText = PerformanceOverlay.withLine(statsText, t.batteryLine());
        float healthFps = PerformanceOverlay.healthFps(frameRates);
        r.perfListener.onPerfSnapshot(new PerformanceHudConfig.Snapshot(
                stream,
                PerformanceOverlay.renderedFps(frameRates),
                PerformanceOverlay.health(healthFps, frameRates[0], panelHz, networkMs, fps.judgedLossPercent,
                        t.shownDecodeTimeMs, t.unshownTicks),
                frameRates[0],
                panelHz,
                t.receivedVideoMbps,
                t.wireMbps,
                fps.lossPercent,
                networkMs,
                varianceMs,
                t.shownHostProcessingMs,
                PerformanceOverlay.average(timings, FrameLatencyStats.HOST_SENT_STAGE),
                t.shownDecodeTimeMs,
                PerformanceOverlay.average(timings, 2),
                !mediaCodec,
                fps.decoderDrops,
                r.frameLatencyStats.displayedInterval(System.nanoTime())));
        r.perfListener.onPerfUpdate(video.toString(), network, decode.toString(),
                statsText,
                PerformanceOverlay.compactText(r.context, PerformanceOverlay.renderedFps(frameRates),
                        frameRates[0], panelHz, networkMs, fps.lossPercent, t.health),
                PerformanceOverlay.microText(r.context, PerformanceOverlay.renderedFps(frameRates),
                        networkMs, fps.lossPercent, t.health));
    }

    static String formatRendererException(MediaCodecDecoderRenderer renderer, Exception originalException, String delimiter) {
        String str;
        if ((renderer.videoFormat & MoonBridge.VIDEO_FORMAT_MASK_AV1) != 0) {
            if (renderer.numFramesIn == 0) {
                str = "PreIFrameError";
            } else if (renderer.outputFormat == null) {
                str = "PreOutputConfigError";
            } else if (renderer.numFramesOut == 0) {
                str = "PreOutputError";
            } else if (renderer.numFramesOut <= renderer.refreshRate * 30) {
                str = "EarlyOutputError";
            } else {
                str = "ErrorWhileStreaming";
            }
        } else if (renderer.numVpsIn == 0 && renderer.numSpsIn == 0 && renderer.numPpsIn == 0) {
            str = "PreSPSError";
        } else if (renderer.numSpsIn > 0 && renderer.numPpsIn == 0) {
            str = "PrePPSError";
        } else if (renderer.numPpsIn > 0 && renderer.numFramesIn == 0) {
            str = "PreIFrameError";
        } else if (renderer.numFramesIn > 0 && renderer.outputFormat == null) {
            str = "PreOutputConfigError";
        } else if (renderer.outputFormat != null && renderer.numFramesOut == 0) {
            str = "PreOutputError";
        } else if (renderer.numFramesOut <= renderer.refreshRate * 30) {
            str = "EarlyOutputError";
        } else {
            str = "ErrorWhileStreaming";
        }

        // The decoders that run the format: 10-bit SDR may use other ones than the 8-bit stream.
        MediaCodecInfo hevcShown = (renderer.videoFormat & MoonBridge.VIDEO_FORMAT_MASK_H265) != 0 ?
                renderer.decoderFor(renderer.videoFormat) : renderer.hevcDecoder;
        MediaCodecInfo av1Shown = (renderer.videoFormat & MoonBridge.VIDEO_FORMAT_MASK_AV1) != 0 ?
                renderer.decoderFor(renderer.videoFormat) : renderer.av1Decoder;
        str += "Format: " + String.format("%x", renderer.videoFormat) + delimiter;
        str += "AVC Decoder: " + ((renderer.avcDecoder != null) ? renderer.avcDecoder.getName() : "(none)") + delimiter;
        str += "HEVC Decoder: " + ((hevcShown != null) ? hevcShown.getName() : "(none)") + delimiter;
        str += "AV1 Decoder: " + ((av1Shown != null) ? av1Shown.getName() : "(none)") + delimiter;
        str += codecCapabilities("AVC", "video/avc", renderer.avcDecoder, renderer.initialWidth, renderer.initialHeight, delimiter);
        str += codecCapabilities("HEVC", "video/hevc", hevcShown, renderer.initialWidth, renderer.initialHeight, delimiter);
        str += codecCapabilities("AV1", "video/av01", av1Shown, renderer.initialWidth, renderer.initialHeight, delimiter);
        str += "Configured format: " + renderer.configuredFormat + delimiter;
        str += "Input format: " + renderer.session.inputFormat + delimiter;
        str += "Output format: " + renderer.outputFormat + delimiter;
        str += "Adaptive playback: " + renderer.adaptivePlayback + delimiter;
        str += "GL Renderer: " + renderer.glRenderer + delimiter;
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.S) {
            str += "SOC: " + Build.SOC_MANUFACTURER + " - " + Build.SOC_MODEL + delimiter;
            str += "Performance class: " + Build.VERSION.MEDIA_PERFORMANCE_CLASS + delimiter;
        }
        str += "Consecutive crashes: " + renderer.consecutiveCrashCount + delimiter;
        str += "RFI active: " + renderer.refFrameInvalidationActive + delimiter;
        str += "Using modern SPS patching: " + (Build.VERSION.SDK_INT >= Build.VERSION_CODES.O) + delimiter;
        str += "Fused IDR frames: " + renderer.decodeLoop.fusedIdrFrame + delimiter;
        str += "Video dimensions: " + renderer.initialWidth + " × " + renderer.initialHeight + delimiter;
        str += "Target: " + renderer.refreshRate + " fps" + delimiter;
        str += "Bitrate: " + com.limelight.ui.BitrateSlider.text(renderer.context, renderer.prefs.bitrate) + delimiter;
        str += "CSD stats: " + renderer.numVpsIn + ", " + renderer.numSpsIn + ", " + renderer.numPpsIn + delimiter;
        str += "Frames in-out: " + renderer.numFramesIn + ", " + renderer.numFramesOut + delimiter;
        str += "Total frames received: " + renderer.globalVideoStats.totalFramesReceived + delimiter;
        str += "Total frames rendered: " + renderer.globalVideoStats.totalFramesRendered + delimiter;
        str += "Frame losses: " + renderer.globalVideoStats.framesLost + " in " + renderer.globalVideoStats.frameLossEvents + " loss events" + delimiter;
        str += "Average end-to-end client latency: " + renderer.getAverageEndToEndLatency() + "ms" + delimiter;
        str += "Average hardware decoder latency: " + renderer.frameLatencyStats.getAverageDecoderLatency() + "ms" + delimiter;
        str += "Frame pacing mode: " + renderer.prefs.framePacing +
                (renderer.prefs.ultraLowLatency ? " (ultra low latency)" : "") + delimiter;

        if (originalException instanceof CodecException) {
            CodecException ce = (CodecException) originalException;
            str += "Diagnostic Info: " + ce.getDiagnosticInfo() + delimiter;
            str += "Recoverable: " + ce.isRecoverable() + delimiter;
            str += "Transient: " + ce.isTransient() + delimiter;
            str += "Codec Error Code: " + ce.getErrorCode() + delimiter;
        }

        str += originalException.toString();
        return str;
    }

    private static String codecCapabilities(String label, String mime, MediaCodecInfo codec, int width, int height, String delimiter) {
        if (codec == null) return "";
        MediaCodecInfo.VideoCapabilities caps = codec.getCapabilitiesForType(mime).getVideoCapabilities();
        String s = label + " supported width range: " + caps.getSupportedWidths() + delimiter;
        try {
            return s + label + " achievable frame rate range: " + caps.getAchievableFrameRatesFor(width, height) + delimiter;
        } catch (IllegalArgumentException e) {
            return s + label + " achievable frame rate range: UNSUPPORTED!" + delimiter;
        }
    }

    static String describeVendor(MediaCodecDecoderRenderer r) {
        String offReason = r.session.vendorLowLatencyOffReason;
        if (offReason == null && r.session.hungKeysOfConfigured() != null) {
            offReason = "hang";
        }
        return offReason == null ? "on" : "off (" + offReason + ")";
    }

    /**
     * Concise actionable diagnostics for Stream Doctor's technical section covering
     * vendor-key quarantine, full-range Vulkan fallback, decoder color mismatches,
     * and dead render callbacks. Empty when no anomaly is active.
     */
    static String diagnosticSummary(MediaCodecDecoderRenderer r) {
        StringBuilder out = new StringBuilder();
        String decoder = r.activeDecoderName != null ? r.activeDecoderName : "(none)";
        String offReason = r.session.vendorLowLatencyOffReason;
        MediaCodecDecoderRenderer.HungKeys hung = r.session.hungKeysOfConfigured();
        if ("vulkan".equals(offReason)) {
            if (r.vulkanRenderer != null) {
                appendLine(out, "Vendor low-latency keys: off on " + decoder +
                        " because Vulkan is drawing" +
                        (r.fullRangeVulkanActive ? " (switched for full color range)" : ""));
            } else if (r.wantVulkan) {
                appendLine(out, "Vendor low-latency keys: off on " + decoder +
                        " because Vulkan rendering is pending");
            } else {
                appendLine(out, "Vendor low-latency keys: off on " + decoder +
                        " (configured for Vulkan rendering)");
            }
        } else if ("hang".equals(offReason) || (offReason == null && hung != null)) {
            appendLine(out, (hung != null && hung.withAndroidFlag() ? "Low-latency keys" : "Vendor low-latency keys") +
                    ": off after an earlier hang on " + decoder +
                    (hung != null ? " (" + MediaCodecTelemetry.describeKeys(hung.keys) + ")" : "") +
                    " — reset in Settings > Advanced > Compatibility to retry");
        } else if ("setting".equals(offReason)) {
            appendLine(out, "Vendor low-latency keys: off in Settings (MediaTek decoder tuning = Off)");
        } else if ("override".equals(offReason)) {
            appendLine(out, "Vendor low-latency keys: off by debug.nightjar.mtk_preset override");
        } else if ("hevc_off".equals(offReason)) {
            appendLine(out, "Vendor low-latency keys: off (HEVC low-latency flags disabled)");
        } else if ("av1_off".equals(offReason)) {
            appendLine(out, "Low-latency keys: off (AV1 low-latency flags disabled)");
        } else if ("fallback".equals(offReason)) {
            appendLine(out, "Vendor low-latency keys: off on " + decoder +
                    " (not applied after configure fallback)");
        }
        if (!r.session.customDecoderFlagsApplied.isEmpty()) {
            appendLine(out, "Custom decoder flags active: " +
                    MediaCodecTelemetry.describeKeys(r.session.customDecoderFlagsApplied));
        } else if (!r.session.customDecoderFlagsDropped.isEmpty()) {
            appendLine(out, "Custom decoder flags dropped after configure rejection: " +
                    MediaCodecTelemetry.describeKeys(r.session.customDecoderFlagsDropped));
        }
        if (!r.session.customDecoderFlagsSkipped.isEmpty()) {
            appendLine(out, "Custom decoder flags skipped: " +
                    MediaCodecTelemetry.describeKeys(r.session.customDecoderFlagsSkipped));
        }
        if (r.fullRangeVulkanActive && r.vulkanRenderer != null && !"vulkan".equals(offReason)) {
            appendLine(out, "Full color range: decoder fell back to Vulkan rendering");
        }
        appendColorMismatch(out, r);
        boolean direct = r.vulkanRenderer == null && r.upscaler == null && r.packing == null
                && (r.videoFormat & MoonBridge.VIDEO_FORMAT_MASK_PYROWAVE) == 0;
        if (direct && r.activeDecoderName != null) {
            if (r.compositorWatch.isCallbackRecoveryLocked()) {
                appendLine(out, "Display callbacks: recovered with compositor keepalive");
            } else if (!r.session.frameRenderedListenerSet) {
                appendLine(out, "Display callbacks: OnFrameRendered listener unavailable");
            }
        }
        return out.toString();
    }

    private static void appendColorMismatch(StringBuilder out, MediaCodecDecoderRenderer r) {
        MediaFormat format = r.outputFormat;
        if (format == null || r.dolbyVisionActive || r.packing != null
                || (r.videoFormat & MoonBridge.VIDEO_FORMAT_MASK_PYROWAVE) != 0) {
            return;
        }
        boolean hdr = r.currentHdrMode != null ? r.currentHdrMode : r.codecSelector.assumesHdr();
        Integer range = format.containsKey(MediaFormat.KEY_COLOR_RANGE)
                ? format.getInteger(MediaFormat.KEY_COLOR_RANGE) : null;
        Integer standard = format.containsKey(MediaFormat.KEY_COLOR_STANDARD)
                ? format.getInteger(MediaFormat.KEY_COLOR_STANDARD) : null;
        Integer transfer = format.containsKey(MediaFormat.KEY_COLOR_TRANSFER)
                ? format.getInteger(MediaFormat.KEY_COLOR_TRANSFER) : null;
        int wantedRange = r.getPreferredColorRange();
        if (!hdr) {
            if (range != null && range != 0) {
                if (wantedRange == MoonBridge.COLOR_RANGE_LIMITED && range == MediaFormat.COLOR_RANGE_FULL) {
                    appendLine(out, "Color mismatch: requested SDR limited range, decoder reports full range");
                } else if (wantedRange == MoonBridge.COLOR_RANGE_FULL && range == MediaFormat.COLOR_RANGE_LIMITED) {
                    appendLine(out, "Color mismatch: requested SDR full range, decoder reports limited range");
                }
            }
            int wantedSpace = r.getPreferredColorSpace();
            int wantedStandard = wantedSpace == MoonBridge.COLORSPACE_REC_601
                    ? MediaFormat.COLOR_STANDARD_BT601_NTSC
                    : wantedSpace == MoonBridge.COLORSPACE_REC_2020
                    ? MediaFormat.COLOR_STANDARD_BT2020
                    : MediaFormat.COLOR_STANDARD_BT709;
            if (standard != null && standard != 0 && standard != wantedStandard) {
                appendLine(out, "Color mismatch: requested color-standard " + colorStandardName(wantedStandard)
                        + ", decoder reports " + colorStandardName(standard));
            }
            if (transfer != null && transfer != 0 && (transfer == MediaFormat.COLOR_TRANSFER_ST2084
                    || transfer == MediaFormat.COLOR_TRANSFER_HLG)) {
                appendLine(out, "Color mismatch: SDR stream, decoder reports HDR transfer "
                        + colorTransferName(transfer));
            }
        } else {
            if (range != null && range != 0) {
                if (wantedRange == MoonBridge.COLOR_RANGE_LIMITED && range == MediaFormat.COLOR_RANGE_FULL) {
                    appendLine(out, "Color mismatch: requested HDR limited range, decoder reports full range");
                } else if (wantedRange == MoonBridge.COLOR_RANGE_FULL && range == MediaFormat.COLOR_RANGE_LIMITED) {
                    appendLine(out, "Color mismatch: requested HDR full range, decoder reports limited range");
                }
            }
            if (standard != null && standard != 0 && standard != MediaFormat.COLOR_STANDARD_BT2020) {
                appendLine(out, "Color mismatch: HDR stream expects BT.2020, decoder reports "
                        + colorStandardName(standard));
            }
            if (transfer != null && transfer != 0) {
                if (transfer == MediaFormat.COLOR_TRANSFER_SDR_VIDEO) {
                    appendLine(out, "Color mismatch: HDR stream, decoder reports SDR transfer");
                } else {
                    int wantedTransfer = r.getStreamTransfer();
                    if ((wantedTransfer == MediaFormat.COLOR_TRANSFER_ST2084
                            || wantedTransfer == MediaFormat.COLOR_TRANSFER_HLG)
                            && (transfer == MediaFormat.COLOR_TRANSFER_ST2084
                            || transfer == MediaFormat.COLOR_TRANSFER_HLG)
                            && transfer != wantedTransfer) {
                        appendLine(out, "Color mismatch: requested HDR transfer " + colorTransferName(wantedTransfer)
                                + ", decoder reports " + colorTransferName(transfer));
                    }
                }
            }
        }
    }

    private static String colorStandardName(int standard) {
        switch (standard) {
            case MediaFormat.COLOR_STANDARD_BT709: return "BT.709";
            case MediaFormat.COLOR_STANDARD_BT601_NTSC: return "BT.601 NTSC";
            case MediaFormat.COLOR_STANDARD_BT601_PAL: return "BT.601 PAL";
            case MediaFormat.COLOR_STANDARD_BT2020: return "BT.2020";
            default: return String.valueOf(standard);
        }
    }

    private static String colorTransferName(int transfer) {
        switch (transfer) {
            case MediaFormat.COLOR_TRANSFER_SDR_VIDEO: return "SDR";
            case MediaFormat.COLOR_TRANSFER_ST2084: return "PQ (ST 2084)";
            case MediaFormat.COLOR_TRANSFER_HLG: return "HLG";
            default: return String.valueOf(transfer);
        }
    }

    private static String describeCustomFlags(MediaCodecDecoderRenderer r) {
        if (!r.session.customDecoderFlagsApplied.isEmpty()) {
            return MediaCodecTelemetry.describeKeys(r.session.customDecoderFlagsApplied);
        }
        if (!r.session.customDecoderFlagsDropped.isEmpty()) {
            return "dropped (" + MediaCodecTelemetry.describeKeys(r.session.customDecoderFlagsDropped) + ")";
        }
        if (!r.session.customDecoderFlagsSkipped.isEmpty()) {
            return "skipped (" + MediaCodecTelemetry.describeKeys(r.session.customDecoderFlagsSkipped) + ")";
        }
        return null;
    }

    private static void appendLine(StringBuilder out, String line) {
        if (out.length() > 0) out.append('\n');
        out.append(line);
    }
}
