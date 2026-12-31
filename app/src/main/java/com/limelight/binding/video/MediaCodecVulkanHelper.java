package com.limelight.binding.video;

import java.io.File;
import java.nio.ByteBuffer;
import java.util.Arrays;
import java.util.function.IntConsumer;

import android.media.MediaFormat;
import android.os.Build;
import android.os.SystemClock;
import android.view.Display;
import android.widget.Toast;

import com.limelight.LimeLog;
import com.limelight.R;
import com.limelight.nvstream.jni.MoonBridge;
import com.limelight.preferences.DirectToScreen;
import com.limelight.preferences.FrameGenerationChoice;
import com.limelight.preferences.HdrFormatChoice;
import com.limelight.preferences.PreferenceConfiguration;
import com.limelight.ui.StreamMessages;

/**
 * Manages the native Vulkan renderer, GLES upscaler/packed-chroma presenter,
 * Frame Warp negotiation, and Vulkan HDR/presentation diagnostics for
 * {@link MediaCodecDecoderRenderer}.
 */
final class MediaCodecVulkanHelper {
    // Native JitterBuffer presets (jni/vulkan/frame_pacer.h): order LowLatency, Balanced,
    // Smooth, LowestLatency, Instant.
    private static final int JITTER_LOW_LATENCY = 0, JITTER_BALANCED = 1, JITTER_SMOOTH = 2,
            JITTER_LOWEST_LATENCY = 3, JITTER_INSTANT = 4;

    /**
     * The Vulkan renderer's jitter preset for a frame pacing choice: Low latency takes no
     * buffer beyond the next vsync, Balanced keeps its buffer, the FPS cap keeps a short one,
     * and Smoothest the deepest. Unknown choices keep LowestLatency, the old fixed behaviour.
     */
    static int jitterBufferForFramePacing(int framePacing) {
        switch (framePacing) {
            case com.limelight.preferences.PreferenceConfiguration.FRAME_PACING_MIN_LATENCY:
                return JITTER_INSTANT;
            case com.limelight.preferences.PreferenceConfiguration.FRAME_PACING_BALANCED:
                return JITTER_BALANCED;
            case com.limelight.preferences.PreferenceConfiguration.FRAME_PACING_CAP_FPS:
                return JITTER_LOW_LATENCY;
            case com.limelight.preferences.PreferenceConfiguration.FRAME_PACING_MAX_SMOOTHNESS:
                return JITTER_SMOOTH;
            default:
                return JITTER_LOWEST_LATENCY;
        }
    }

    private final MediaCodecDecoderRenderer r;

    // What the Vulkan renderer leaves out of this screen's HDR, set by pickHdrFormat and said once
    volatile HdrFormatPolicy.DrawnLimit vulkanHdrLimit = HdrFormatPolicy.DrawnLimit.NONE;
    // pickHdrFormat counted on the Vulkan renderer for Frame Warp, not for "Render through Vulkan".
    volatile boolean vulkanForFrameWarp;
    private volatile boolean vulkanHdr10PlusRefusalTaken;
    // Render through Vulkan presents too few of the received frames on this display (decoder input thread).
    private final VulkanPaceCheck vulkanPace = new VulkanPaceCheck();
    private volatile boolean vulkanBehind;
    // Set once the renderer reports it gave up; the stream is then ended with a dialog that says so
    private volatile String vulkanFailure;
    // The screen tells the renderer when frames are shown, so frames wait for that report to count
    // as rendered, like MediaCodec's frame rendered callbacks on the direct path
    private boolean vulkanPresentReports;
    private final long[] vulkanReports = new long[3 * 256];
    private long lastScanoutLogNs;
    private long lastVulkanDiagnosticsNs;
    // The Vulkan renderer's last diagnostics line, for this stream's row in the problem report
    volatile String vulkanDiagnostics;
    // Why Vulkan draws this stream and what it never showed, for the same row
    final VulkanStreamReport report = new VulkanStreamReport();
    // Whether HDR10+ reached the screen at some time in this stream, for the same row
    volatile boolean hdr10PlusSeen;
    // The HDR format this stream had before the PC switched to SDR, for the same row
    volatile String hdrBeforeSdr;
    volatile HdrDisplayDiagnostics.StaticMetadataState metadataBeforeSdr;
    volatile boolean vulkanHandoverPending;
    // The renderer such a stream was handed back from: stopped, freed with the decoder
    volatile VulkanRendererBridge handedBackVulkan;
    // The Vulkan notice (why it is unused, or that it replaces the upscaler) is shown once per stream
    private boolean vulkanNoticeShown;
    private boolean frontBufferNoticeShown;
    private boolean frontBufferCompressionNoticeShown;
    // Frame Warp (docs/frame-warp.md): this stream's renderer, Vulkan or the GLES presenter, draws the shift.
    // False with the setting off, and then none of the Frame Warp code below runs.
    volatile boolean frameWarp;
    private boolean frameWarpNoticeShown;
    private boolean coverRendererShown;
    // Frame generation on this device; null with the setting off, and then none of its code runs.
    volatile DeviceFrameGeneration frameGeneration;
    // This stream was set up for it: its HDR format, its renderer in place of an upscaler, its buffers and its votes.
    private volatile boolean setUpForFrameGeneration;
    // The full-range notice, shown once a stream like the Frame Warp one.
    private boolean fullRangeNoticeShown;
    // The decoder's presentation time per output buffer index, for the GLES presenter's Frame Warp.
    private volatile long[] frameWarpOutputPtsUs = new long[16];
    private final Hdr10PlusSei.Scratch hdr10PlusScratch = new Hdr10PlusSei.Scratch();
    volatile boolean packingFailed;

    MediaCodecVulkanHelper(MediaCodecDecoderRenderer renderer) {
        this.r = renderer;
    }

    // Once a second, from the latency thread, which runs whether or not frames arrive (a frozen
    // picture is exactly when the renderer has given up).
    void pollVulkan() {
        VulkanRendererBridge vulkan = r.vulkanRenderer;
        if (vulkan == null) return;
        updatePerformanceHints(vulkan);
        String fatal = vulkan.getFatalReason();
        if (fatal != null) failVulkan(fatal);
        if (fatal == null && wantsFrontBuffer(r.prefs, false) && vulkan.isFrontBufferUnavailable()) {
            notifyFrontBufferUnavailable();
        }
        if (fatal == null && wantsFrontBuffer(r.prefs, false) && vulkan.isFrontBufferCompressionUnconfirmed()) {
            notifyFrontBufferCompressionUnconfirmed();
        }
        logVulkanDiagnostics(vulkan);
        r.colorLut.pollVulkanDomainAndStatus(vulkan);
        handBackFailedHdr(vulkan);
        drainVulkanPresentReports(vulkan);
        pollFrameGeneration(vulkan::takeFrameGen, vulkan::setFrameGenPaused);
    }

    private boolean generatesFrames() {
        return r.prefs.generatesFrames(drawnByPyroWave());
    }

    private boolean drawnByPyroWave() {
        return (r.videoFormat & MoonBridge.VIDEO_FORMAT_MASK_PYROWAVE) != 0;
    }

    /**
     * The engine's calls for a renderer that predicts frames, 0 for a stream without. PyroWave's renderer asks before
     * the stream has its format.
     */
    long frameGenApi(boolean pyroWave) { return r.prefs.generatesFrames(pyroWave) ? MoonBridge.frameGenApi() : 0; }

    /** Tells a renderer just made how the user wants the motion found. */
    void askFrameGeneration(boolean pyroWave, IntConsumer renderer) {
        if (r.prefs.generatesFrames(pyroWave)) renderer.accept(r.prefs.frameGeneration.method());
    }

    interface FrameGenNumbers { boolean take(long[] numbers); }
    interface FrameGenPause { void set(boolean paused); }

    /** Once a second, from the renderer that draws this stream. */
    void pollFrameGeneration(FrameGenNumbers numbersOf, FrameGenPause pause) {
        DeviceFrameGeneration generation = frameGeneration;
        if (generation == null) return;
        synchronized (generation) {  // with changeFrameGeneration(): the renderer keeps the last word
            if (generation.heat(r.restingForHeat() ? ThermalMonitor.HOT : ThermalMonitor.NORMAL)) {
                pause.set(generation.rests());
            }
        }
        long[] numbers = new long[DeviceFrameGeneration.NUMBERS];
        if (numbersOf.take(numbers)) generation.update(SystemClock.uptimeMillis(), numbers);
        sayFrameGeneration(generation);
    }

    /**
     * Whether only a new connection brings this choice: on where the stream was made without and could have it, Off
     * where it was made with it, so that nothing of it stays.
     */
    boolean frameGenerationReconnects(FrameGenerationChoice choice) {
        if (!choice.on()) return setUpForFrameGeneration;
        return frameGeneration == null && r.prefs.canGenerateFrames(drawnByPyroWave());
    }

    /**
     * The setting changed during the stream and stands in the preferences already. False where only a new connection
     * brings it ({@link #frameGenerationReconnects}).
     */
    boolean changeFrameGeneration(FrameGenerationChoice choice) {
        if (frameGenerationReconnects(choice)) return false;
        boolean on = choice.on();
        DeviceFrameGeneration generation = frameGeneration;
        if (generation == null) {
            if (!on) return true;
            frameGeneration = new DeviceFrameGeneration();
            declineUnlessGenerates();
            return true;
        }
        VulkanRendererBridge vulkan = r.vulkanRenderer;
        synchronized (generation) {
            generation.choose(on);
            if (vulkan != null) {
                if (on) vulkan.setFrameGenMethod(choice.method());
                vulkan.setFrameGenPaused(generation.rests());
            } else {
                if (on) r.pyroWaveRenderer.setFrameGenMethod(choice.method());
                r.pyroWaveRenderer.setFrameGenPaused(generation.rests());
            }
        }
        sayFrameGeneration(generation);
        return true;
    }

    /** Names what of this stream leaves no room for predicted pictures, whatever draws it. */
    private void declineUnlessGenerates() {
        if (r.prefs.splitScreen) declineFrameGeneration(R.string.frame_generation_reason_split);
        else if (!generatesFrames()) declineFrameGeneration(r.prefs.vrr ? R.string.frame_generation_reason_refreshes :
                R.string.frame_generation_needs_pacing);
    }

    /** The stream draws without frame generation, though it is asked for: the user is told why. */
    void declineFrameGeneration(int reason) {
        DeviceFrameGeneration generation = frameGeneration;
        if (generation == null) return;
        generation.decline(reason);
        sayFrameGeneration(generation);
    }

    private void sayFrameGeneration(DeviceFrameGeneration generation) {
        int reason = generation.takeNotice();
        if (reason == 0) return;
        String text;
        if (reason == R.string.frame_generation_needs_pacing) {
            text = r.context.getString(reason, r.context.getString(r.prefs.frameGenerationRestsWith()));
        } else if (reason == R.string.frame_generation_instead_own || reason == R.string.frame_generation_instead_chip) {
            text = r.context.getString(reason);
        } else {
            text = r.context.getString(R.string.frame_generation_unavailable, r.context.getString(reason));
        }
        LimeLog.warning(text);
        showNotice(text);
    }

    // Drains Vulkan present timings into FrameLatencyStats (display wait to queue time; scanout
    // to screen stage, Presented FPS and present jitter; scanout 0 = replaced).
    void drainVulkanPresentReports(VulkanRendererBridge vulkan) {
        if (vulkan == null || !vulkanPresentReports) return;
        synchronized (vulkanReports) {
            drainPresentReports(r.frameLatencyStats, vulkan, vulkanReports);
        }
    }

    static void drainPresentReports(FrameLatencyStats stats, VulkanRendererBridge vulkan, long[] reports) {
        for (int n; (n = vulkan.takePresentReports(reports)) > 0; ) {
            // A picture may have reached the screen while the previous batch was being processed.
            long receivedNs = System.nanoTime();
            for (int i = 0; i < n; i++) {
                long ptsUs = reports[3 * i], queuedNs = reports[3 * i + 1], scanoutNs = reports[3 * i + 2];
                if (ptsUs == 0 && queuedNs == 0 && scanoutNs == 0) stats.onPresentReportsLost();
                else if (scanoutNs == 0) stats.onFrameReplaced(ptsUs);
                else stats.onFrameShown(ptsUs, queuedNs, scanoutNs, receivedNs);
            }
            if (n < reports.length / 3) break;
        }
    }

    // Every 5 s: decoded to on screen, the compositor and panel included, which the overlays leave out.
    void logScanoutLatency(long nowNs) {
        if (nowNs - lastScanoutLogNs < 5_000_000_000L) return;
        lastScanoutLogNs = nowNs;
        String line = r.frameLatencyStats.takeScanoutLatency();
        if (line != null) LimeLog.info(line + scanoutNote(r.vulkanRenderer == null ? r.activeDecoderName : null));
    }

    /**
     * Android times a frame of an OMX decoder by the release fence of its buffer. On a hardware overlay
     * that signals once the next frame has replaced it, a refresh later or more.
     */
    static String scanoutNote(String directDecoder) {
        return directDecoder != null && directDecoder.startsWith("OMX.") ?
                " (OMX decoders can report a frame when it leaves the screen, a refresh or more late)" : "";
    }

    // Every 10 s, so a log started after the stream still has the output and swapchain the Vulkan
    // renderer chose and how often it waited; the last line goes into the problem report too.
    private void logVulkanDiagnostics(VulkanRendererBridge vulkan) {
        long nowNs = System.nanoTime();
        if (lastVulkanDiagnosticsNs != 0 && nowNs - lastVulkanDiagnosticsNs < 10_000_000_000L) return;
        String text = vulkan.getDiagnosticsText();
        if (text == null) return;
        lastVulkanDiagnosticsNs = nowNs;
        vulkanDiagnostics = text;
        LimeLog.info(text);
    }

    // Hand back once on a decoder restart. A successful HDR swapchain can still
    // receive SDR buffers or lose its HDR tag on the way to the compositor.
    private void handBackFailedHdr(VulkanRendererBridge vulkan) {
        if (r.vulkanHandedBack || vulkanFailure != null) return;
        boolean toneMapped = vulkan.isHdrToneMapped();
        if (!HdrPolicy.handsBackFromVulkan(Boolean.TRUE.equals(r.currentHdrMode),
                toneMapped || vulkan.hasHdrDataspaceMismatch())) return;
        String diagnostics = vulkan.getDiagnosticsText();
        if (!r.recovery.requestHdrHandback(vulkan)) return;
        // The renderer is let go at the handover: keep the reason in the problem report.
        if (diagnostics != null) vulkanDiagnostics = diagnostics;
        LimeLog.warning((toneMapped ? "Vulkan HDR can only be shown as SDR" : "Vulkan HDR dataspace mismatch") +
                (diagnostics == null ? "" : " (" + diagnostics + ")") +
                "; handing this stream to the standard renderer");
    }

    // The configure of the restart an HDR handover asked for: the codec has let go of the
    // Vulkan renderer's surface (stop, reset or recreate), so the renderer stops presenting here and,
    // once its stop finished, the decoder draws on the standard (direct/GL) path from this configure
    // on. The stopped renderer waits for cleanup rather than being freed on a recovery thread.
    // Returns false when the stream is stopping or the handover timed out and must NOT configure.
    boolean handOverFromVulkan() {
        if (!vulkanHandoverPending) return true;
        if (r.stopping) {
            vulkanHandoverPending = false;
            return false;
        }
        VulkanRendererBridge vulkan = r.vulkanRenderer;
        report.drain(r, vulkan);
        boolean stopFinished = vulkan == null || vulkan.stop();
        report.drain(r, vulkan);
        // A stop that gave up after RendererGate.STOP_WAIT_MS is still running, and its native part
        // may not have let go of the output window: MediaCodec must not configure onto that same
        // window then. The gate stays closed, so the Vulkan path cannot be kept either (it would
        // freeze on its last frame): end the stream and say why.
        if (!HdrPolicy.handOverAfterVulkanStop(vulkan != null, stopFinished)) {
            vulkanHandoverPending = false;
            r.recovery.stop();
            failVulkan("the renderer did not stop within " + RendererGate.STOP_WAIT_MS +
                    " ms while handing an HDR stream to the standard renderer");
            return false;
        }
        vulkanHandoverPending = false;
        r.wantVulkan = false;
        r.fullRangeVulkanPending = false;
        r.fullRangeVulkanActive = false;
        vulkanForFrameWarp = false;
        if (frameWarp) declineFrameWarp(R.string.frame_warp_reason_hdr);
        declineFrameGeneration(R.string.frame_warp_reason_hdr);
        r.reconfigure.publishVulkanRenderer(null);
        if (vulkan != null) handedBackVulkan = vulkan;
        r.colorLut.onPresenterHandedBackToDirect();
        r.magnifier.onPresenterHandedBackToDirect();
        // Frame Warp chooses Vulkan unasked; only a user who asked for it hears it is unused.
        if (r.prefs.vulkanRender) {
            // The standard renderer now shows the HDR: only say Vulkan is not used.
            notifyVulkan(r.context.getString(R.string.vulkan_render_fallback, "").trim());
        }
        // Balanced pacing on the direct path releases frames on the Choreographer, which the Vulkan
        // renderer paced itself and so never started.
        if (r.vsyncPacer.choreographerHandlerThread == null) r.vsyncPacer.startChoreographerThread();
        return true;
    }

    String getVulkanFailure() {
        return vulkanFailure;
    }

    // The renderer can no longer show frames (device lost, or submits kept failing). A frozen
    // picture would look like a network problem, so end the stream and say what happened.
    void failVulkan(String reason) {
        if (vulkanFailure != null) return;
        vulkanFailure = reason;
        LimeLog.severe("Vulkan renderer failed, ending the stream: " + reason);
        MoonBridge.bridgeClConnectionTerminated(MoonBridge.CLIENT_ERROR_VULKAN_RENDERER);
    }

    // Publishes a just-built upscaler only while the stream is not stopping, under the monitor
    // the stopping check in setup() also uses. Construction (GL init) stays outside the monitor;
    // when this returns false the caller closes the unpublished candidate itself, so an upscaler
    // built while the user leaves is never stranded on a stream nobody will clean up. The field
    // is volatile, so a publish that won the race against prepareForStop's stopping write is
    // visible to its unsynchronized read (the UI thread must not wait on this monitor).
    boolean publishUpscaler(GlesUpscaler candidate) {
        synchronized (r.codecRecoveryMonitor) {
            if (r.stopping) return false;
            r.upscaler = candidate;
            // The PC's HDR report may have come while this output was set up, with nothing to hand it to.
            if (r.currentHdrMode != null && (r.packing != null || candidate.drawsPqWarp() && r.currentHdrMode)) {
                candidate.setHdrMode(r.currentHdrMode, r.currentHdrMetadata);
            }
        }
        r.magnifier.onPresenterReady();
        return true;
    }

    void setupUpscaling() {
        VulkanRendererBridge.setAppContext(r.context);
        Display display = r.outputDisplay;
        float panelHz = display.getMode().getRefreshRate();
        r.upscalingPolicy = new UpscalingPolicy(Math.max(1, Math.min(r.refreshRate, Math.round(panelHz))));
        r.wantVulkan = false;
        frameWarp = false;
        // Only with the setting on: MoonBridge's statics load the native engine.
        boolean warpOffered = false;
        if (r.prefs.frameWarp || r.prefs.motionCover) {
            warpOffered = MoonBridge.isFrameWarpStream();
        }
        boolean pyroWave = (r.videoFormat & MoonBridge.VIDEO_FORMAT_MASK_PYROWAVE) != 0;
        boolean hdrOrTenBit = Boolean.TRUE.equals(r.currentHdrMode) || (r.videoFormat & MoonBridge.VIDEO_FORMAT_MASK_10BIT) != 0;
        boolean colorLutRequested = r.colorLut.wantsLutForStream();
        UpscalingPolicy.Mode choiceUpscaling = effectiveUpscalingForChoice(
                r.prefs.upscalingMode, r.initialWidth, r.initialHeight, r.renderWidth, r.renderHeight,
                r.prefs.stretchVideo, hdrOrTenBit, pyroWave, r.packing != null, colorLutRequested);
        // Predicted pictures are drawn like Frame Warp's, but by the Vulkan renderers alone (PyroWave's is one).
        frameGeneration = r.prefs.frameGeneration.on() ? new DeviceFrameGeneration(frameGeneration) : null;
        boolean generates = generatesFrames();
        setUpForFrameGeneration |= generates;
        declineUnlessGenerates();
        // A GLES PQ surface cannot carry Dolby Vision, HLG, dynamic metadata or SDR10.
        // Probe EGL only if Vulkan loses the choice (GlesUpscaler.initialize).
        boolean glesPq = warpOffered && hdrOrTenBit && !pyroWave && r.packing == null &&
                r.announcedHdrFormat == 0 && !r.codecSelector.sdr10 &&
                !Boolean.FALSE.equals(r.currentHdrMode) && r.codecSelector.packedHdrAvailable() &&
                (r.prefs.hdrFormat == HdrFormatChoice.HDR10 || !screenHasHdr10Plus());
        VideoRendererChoice choice = VideoRendererChoice.choose(r.prefs.vulkanRender, pyroWave, Build.VERSION.SDK_INT,
                VulkanRendererBridge::isSupported, r.packing != null, choiceUpscaling,
                warpOffered || generates && !pyroWave, hdrOrTenBit, colorLutRequested, glesPq);
        if (generates && !pyroWave && choice.renderer != VideoRendererChoice.Renderer.VULKAN) {
            declineFrameGeneration(r.packing != null ? R.string.frame_warp_reason_full_chroma :
                    R.string.frame_warp_reason_renderer);
            choice = VideoRendererChoice.choose(r.prefs.vulkanRender, false, Build.VERSION.SDK_INT,
                    VulkanRendererBridge::isSupported, r.packing != null, choiceUpscaling, warpOffered, hdrOrTenBit,
                    colorLutRequested, glesPq);
        }
        if (choice.frameWarpReason == VideoRendererChoice.FrameWarpReason.HDR) {
            declineFrameWarp(R.string.frame_warp_reason_hdr);
        } else if (choice.frameWarpReason == VideoRendererChoice.FrameWarpReason.FULL_CHROMA) {
            declineFrameWarp(R.string.frame_warp_reason_full_chroma);
        }
        if (choice.colorLutReason == VideoRendererChoice.ColorLutReason.UNSUPPORTED_HDR) {
            r.colorLut.notifyUnsupportedHdr();
        }
        if (choice.renderer == VideoRendererChoice.Renderer.VULKAN) {
            r.wantVulkan = true;
            frameWarp = choice.frameWarp && warpOffered;
            report.chosenBy(VulkanStreamReport.reasons(r.prefs.vulkanRender, warpOffered && r.prefs.frameWarp,
                    warpOffered && r.prefs.motionCover, generates,
                    colorLutRequested && (hdrOrTenBit || choiceUpscaling == UpscalingPolicy.Mode.OFF), hdrOrTenBit));
            r.upscalingPolicy.fail(UpscalingPolicy.Reason.DISABLED);
            if (choice.upscalingOverridden) {
                notifyVulkan(r.context.getString(R.string.vulkan_overrides_upscaling));
            }
            return;
        }
        if (choice.reason != VideoRendererChoice.Reason.NONE) {
            notifyVulkanUnused(vulkanUnusedReason(choice.reason));
        }
        if (choice.frameWarp && (r.videoFormat & MoonBridge.VIDEO_FORMAT_MASK_PYROWAVE) != 0) {
            // PyroWave's renderer shifts the picture itself, upscaled or not; it takes Frame Warp once the
            // decoder is set up (PyroWaveDecoderRenderer.setFrameWarp)
            frameWarp = true;
        } else if (choice.frameWarp) {
            // Drawn without upscaling: the GLES presenter shifts the picture instead.
            frameWarp = true;
            GlesUpscaler candidate = new GlesUpscaler(r.context, r.renderTarget, UpscalingPolicy.Mode.BILINEAR, r.initialWidth,
                    r.initialHeight, r.prefs.stretchVideo, 0, r.upscalingPolicy, null, glesPq, r.currentHdrMetadata, true);
            if (!publishUpscaler(candidate)) {
                candidate.close();
                return;
            }
            if (r.upscalingPolicy.getReason() != UpscalingPolicy.Reason.NONE) {
                closeUpscaler();
            } else {
                if (choice.upscalingOverridden) {
                    showNotice(r.context.getString(r.prefs.frameWarp ? R.string.frame_warp_replaces_upscaling :
                            R.string.motion_cover_replaces_upscaling));
                }
                notifyCoverRenderer("OpenGL ES");
                r.colorLut.applyToActivePresenter();
            }
            return;
        }
        if (r.packing != null) {
            GlesUpscaler candidate = new GlesUpscaler(r.context, r.renderTarget, UpscalingPolicy.Mode.BILINEAR,
                    r.initialWidth, r.initialHeight, r.prefs.stretchVideo, 0, r.upscalingPolicy, r.packing,
                    (r.videoFormat & MoonBridge.VIDEO_FORMAT_MASK_10BIT) != 0, r.currentHdrMetadata);
            if (r.packedHdr10Plus) candidate.setHdr10Plus(PackedHdr10Plus.open(r.renderTarget));
            if (!publishUpscaler(candidate)) {
                candidate.close();
                return;
            }
            r.colorLut.applyToActivePresenter();
            return;
        }
        if (r.prefs.upscalingMode == UpscalingPolicy.Mode.OFF) {
            if (choice.renderer == VideoRendererChoice.Renderer.GLES && choice.colorLut) {
                // LUT-only bilinear GLES presenter when Vulkan is unavailable on SDR streams.
                GlesUpscaler candidate = new GlesUpscaler(r.context, r.renderTarget, UpscalingPolicy.Mode.BILINEAR,
                        r.initialWidth, r.initialHeight, r.prefs.stretchVideo, 0, r.upscalingPolicy, null, false,
                        null, false, true);
                if (!publishUpscaler(candidate)) {
                    candidate.close();
                    return;
                }
                if (r.upscalingPolicy.getReason() != UpscalingPolicy.Reason.NONE) closeUpscaler();
                else r.colorLut.applyToActivePresenter();
                return;
            }
            r.upscalingPolicy.fail(UpscalingPolicy.Reason.DISABLED);
            return;
        }
        if ((r.videoFormat & MoonBridge.VIDEO_FORMAT_MASK_PYROWAVE) != 0) {
            // The Vulkan renderer runs SGSR itself; the GLES upscaler only serves MediaCodec.
            r.upscalingPolicy.fail(UpscalingPolicy.Reason.PYROWAVE);
            return;
        }
        int[] viewport = UpscalingPolicy.viewport(r.initialWidth, r.initialHeight, r.renderWidth, r.renderHeight, r.prefs.stretchVideo);
        boolean hostHdr = Boolean.TRUE.equals(r.currentHdrMode);
        UpscalingPolicy.Reason reason = UpscalingPolicy.colorReason(UpscalingPolicy.unavailableReason(
                r.prefs.upscalingMode, r.initialWidth, r.initialHeight, viewport[2], viewport[3], hdrOrTenBit, false, true),
                hostHdr, r.codecSelector.sdr10);
        if (reason == UpscalingPolicy.Reason.NO_UPSCALE && !hdrOrTenBit && choice.colorLut) {
            // Native-resolution stream needs no upscaling, but keep a lightweight bilinear GLES pass
            // so an active SDR 3D LUT is never silently dropped when an upscaling preference is set.
            GlesUpscaler candidate = new GlesUpscaler(r.context, r.renderTarget, UpscalingPolicy.Mode.BILINEAR,
                    r.initialWidth, r.initialHeight, r.prefs.stretchVideo, 0, r.upscalingPolicy, null, false,
                    null, false, true);
            if (!publishUpscaler(candidate)) {
                candidate.close();
                return;
            }
            if (r.upscalingPolicy.getReason() != UpscalingPolicy.Reason.NONE) closeUpscaler();
            else r.colorLut.applyToActivePresenter();
            return;
        }
        r.upscalingPolicy.fail(reason);
        if (reason == UpscalingPolicy.Reason.NONE) {
            GlesUpscaler candidate = new GlesUpscaler(r.context, r.renderTarget, r.prefs.upscalingMode, r.initialWidth, r.initialHeight,
                    r.prefs.stretchVideo, r.prefs.upscalingSharpness, r.upscalingPolicy);
            if (!publishUpscaler(candidate)) {
                candidate.close();
                return;
            }
            if (r.upscalingPolicy.getReason() != UpscalingPolicy.Reason.NONE) closeUpscaler();
            else r.colorLut.applyToActivePresenter();
        } else {
            notifyUpscalingFallback();
        }
    }

    /**
     * Resolves effective upscaling eligibility for {@link VideoRendererChoice}: when a 3D LUT is
     * requested on a native-resolution SDR stream with FSR1/SGSR1 selected, upscaling will not run
     * ({@link UpscalingPolicy.Reason#NO_UPSCALE}), so treat upscaling as {@code OFF} during renderer
     * selection so Vulkan or the LUT-only bilinear GLES pass preserves calibration.
     */
    static UpscalingPolicy.Mode effectiveUpscalingForChoice(UpscalingPolicy.Mode preferred,
                                                            int width, int height,
                                                            int renderWidth, int renderHeight,
                                                            boolean stretch, boolean hdrOrTenBit,
                                                            boolean pyroWave, boolean packed444,
                                                            boolean colorLutRequested) {
        if (!colorLutRequested || preferred == UpscalingPolicy.Mode.OFF || pyroWave || packed444
                || hdrOrTenBit || width <= 0 || height <= 0 || renderWidth <= 0 || renderHeight <= 0) {
            return preferred;
        }
        int[] viewport = UpscalingPolicy.viewport(width, height, renderWidth, renderHeight, stretch);
        UpscalingPolicy.Reason reason = UpscalingPolicy.unavailableReason(
                preferred, width, height, viewport[2], viewport[3], false, false, true);
        return reason == UpscalingPolicy.Reason.NO_UPSCALE ? UpscalingPolicy.Mode.OFF : preferred;
    }

    private String vulkanUnusedReason(VideoRendererChoice.Reason reason) {
        switch (reason) {
            case PYROWAVE: return r.context.getString(R.string.vulkan_reason_pyrowave);
            case API_LEVEL: return r.context.getString(R.string.vulkan_reason_api);
            case PACKED_444: return r.context.getString(R.string.vulkan_reason_packed);
            case UNSUPPORTED: {
                String detail = VulkanRendererBridge.getUnsupportedReason();
                return r.context.getString(R.string.vulkan_reason_unsupported) +
                        (detail == null || detail.isEmpty() ? "" : " (" + detail + ")");
            }
            default: return "";
        }
    }

    // Vulkan was asked for but is not the renderer: say why, in the log and once on screen.
    void notifyVulkanUnused(String reason) {
        notifyVulkan(r.context.getString(R.string.vulkan_render_fallback, reason));
    }

    private void notifyVulkan(String message) {
        LimeLog.warning(message);
        if (vulkanNoticeShown) return;
        vulkanNoticeShown = true;
        showNotice(message);
    }

    // What became of a stream whose decoder dropped full color range (nightjar#153). An earlier
    // Vulkan notice does not hold it back: that one said nothing about the black levels.
    void notifyFullRange(int message) {
        String text = r.context.getString(message);
        LimeLog.warning(text);
        if (fullRangeNoticeShown) return;
        fullRangeNoticeShown = true;
        showNotice(text);
    }

    private void showNotice(String message) {
        r.activity.runOnUiThread(() -> {
            if (r.stopping) return;
            StreamMessages messages = StreamMessages.activeFor(r.activity);
            if (messages != null) {
                if (r.prefs != null && r.prefs.disableWarnings) messages.note(message);
                else messages.alert(message, Toast.LENGTH_LONG);
            } else {
                Toast.makeText(r.context, message, Toast.LENGTH_LONG).show();
            }
        });
    }

    // Give automatic presenter changes their own notice. A later refusal must still get through.
    private void notifyCoverRenderer(String renderer) {
        if (coverRendererShown || !frameWarp || !r.prefs.motionCover) return;
        coverRendererShown = true;
        showNotice(r.context.getString(R.string.title_motion_cover) + " · " + renderer);
    }

    private void notifyFrameWarp(String message) {
        LimeLog.warning("Frame Warp: " + message);
        if (frameWarpNoticeShown) return;
        frameWarpNoticeShown = true;
        showNotice(message);
    }

    /** The stream offers Frame Warp or motion cover but this renderer cannot draw it: the host stops its work, and the user is told. */
    void declineFrameWarp(int reason) {
        frameWarp = false;
        MoonBridge.frameWarpDecline();
        notifyFrameWarp(r.context.getString(r.prefs.frameWarp ? R.string.frame_warp_unavailable :
                R.string.motion_cover_unavailable, r.context.getString(reason)));
    }

    void notifyFrontBufferUnavailable() {
        if (!frontBufferNoticeShown) {
            frontBufferNoticeShown = true;
            showNotice(r.context.getString(R.string.vulkan_front_buffer_unavailable));
        }
    }

    /**
     * Shown once per stream when the user chose "Fastest, may tear" and the GPU driver did
     * not confirm disabling framebuffer compression (nightjar#399). Not muted by quiet connection
     * warnings because it guides the user on a hardware-dependent setting they explicitly enabled.
     */
    void notifyFrontBufferCompressionUnconfirmed() {
        if (!frontBufferCompressionNoticeShown) {
            frontBufferCompressionNoticeShown = true;
            String message = r.context.getString(R.string.vulkan_front_buffer_compression_unconfirmed);
            LimeLog.warning(message);
            showActionableNotice(message);
        }
    }

    private void showActionableNotice(String message) {
        r.activity.runOnUiThread(() -> {
            if (r.stopping) return;
            StreamMessages messages = StreamMessages.activeFor(r.activity);
            if (messages != null) {
                messages.note(message);
                messages.alert(message, Toast.LENGTH_LONG);
            } else {
                Toast.makeText(r.context, message, Toast.LENGTH_LONG).show();
            }
        });
    }

    // Evaluate the final stream settings. A renderer chosen automatically for full
    // range, Frame Warp or a LUT must never opt a stream into tearing.
    static boolean wantsFrontBuffer(PreferenceConfiguration prefs, boolean pyroWave) {
        // PyroWave always draws through Vulkan, independently of the MediaCodec switch.
        return (pyroWave || prefs.vulkanRender) && prefs.directToScreen == DirectToScreen.FASTEST && !prefs.vrr &&
                prefs.framePacing == PreferenceConfiguration.FRAME_PACING_MIN_LATENCY;
    }

    /** How PyroWave shows its pictures, one of {@link PyroWaveDecoderRenderer}'s SCREEN_*. */
    static int pyroWaveScreen(PreferenceConfiguration prefs) {
        if (wantsFrontBuffer(prefs, true)) return PyroWaveDecoderRenderer.SCREEN_FRONT_BUFFER;
        return prefs.directToScreen == DirectToScreen.OFF ? PyroWaveDecoderRenderer.SCREEN_QUEUED
                : PyroWaveDecoderRenderer.SCREEN_DIRECT;
    }

    void configureVulkanHdr10Plus() {
        // Hosts without dynamic metadata control can still send HDR10+ in HDR10-only mode.
        boolean supported = HdrFormatPolicy.passesHdr10Plus(HdrPolicy.displayHdrTypes(r.outputDisplay),
                r.getStreamTransfer());
        r.vulkanHdr10Plus = supported && r.prefs.hdrFormat != HdrFormatChoice.HDR10;
        r.vulkanHdr10PlusNoted = null;
    }

    private void updatePerformanceHints(VulkanRendererBridge renderer) {
        renderer.setPerformanceHints(hintTargetNs(r.prefs, r.thermalLevel, r.streamFrameRateMilliHz, r.refreshRate));
    }

    static long hintTargetNs(PreferenceConfiguration prefs, int heat, int rateMilliHz, int fps) {
        if (heat != ThermalMonitor.NORMAL) return 0;
        // Keep the existing 2 ms budget on low-clocked cores unless the player opts into
        // using the full picture period. A missing rate cannot define a period either.
        int rate = rateMilliHz > 0 ? rateMilliHz : fps * 1000;
        if (!prefs.phonePerformanceHints || rate <= 0) return 2_000_000L;
        return 1_000_000_000_000L / rate;
    }

    VulkanRendererBridge createVulkanRenderer() {
        VulkanRendererBridge.setAppContext(r.context);
        int fpsMilliHz = r.streamFrameRateMilliHz > 0 ? r.streamFrameRateMilliHz : r.refreshRate * 1000;
        int pacing = FramePacingPolicy.vulkanMode(r.prefs.framePacing,
                r.unlockedAboveRefresh(fpsMilliHz, r.initialWidth, r.initialHeight));
        if (pacing != r.prefs.framePacing) {
            LimeLog.info("Vulkan renderer: the stream is faster than the refresh rate this screen reports; " +
                    "pictures are shown as they arrive");
        }
        VulkanRendererBridge renderer = VulkanRendererBridge.create(r.renderTarget,
                r.initialWidth, r.initialHeight, r.refreshRate, pacing,
                jitterBufferForFramePacing(pacing), 0, r.getPreferredColorSpace(),
                r.getPreferredColorRange() == MoonBridge.COLOR_RANGE_FULL,
                (r.videoFormat & MoonBridge.VIDEO_FORMAT_MASK_10BIT) != 0,
                r.getStreamTransfer() == MediaFormat.COLOR_TRANSFER_HLG,
                r.outputDisplay.getMode().getRefreshRate(),
                vulkanCodecName(), r.videoDecoder.getName(),
                // Written only with debug.moonlight.pacer_trace set
                new File(r.context.getFilesDir(), "pacer").getPath(), wantsFrontBuffer(r.prefs, false),
                frameWarp ? MoonBridge.frameWarpApi() : 0, frameGenApi(false));
        if (renderer != null && frameWarp && !renderer.drawsFrameWarp()) {
            declineFrameWarp(R.string.frame_warp_reason_renderer);
        }
        if (renderer != null) {
            if (!r.prefs.vulkanRender) notifyCoverRenderer("Vulkan");
            askFrameGeneration(false, renderer::setFrameGenMethod);
            configureVulkanHdr10Plus();
            vulkanPresentReports = renderer.reportsPresentTimes();
            LimeLog.info("Using Vulkan renderer, presentation timing " +
                    (vulkanPresentReports ? "supported for queued frames" : "unavailable") +
                    ", chosen by " + report.started(vulkanPresentReports));
            updatePerformanceHints(renderer);
            renderer.setVsyncOffset(r.outputDisplay.getAppVsyncOffsetNanos());
            renderer.setAdaptiveRefresh(r.vsyncPacer.holdsNothingForVrr());
            if (r.streamFrameRateMilliHz >= FramePacingPolicy.MIN_FPS_MILLI_HZ
                    && r.streamFrameRateMilliHz <= FramePacingPolicy.MAX_FPS_MILLI_HZ) {
                renderer.setStreamFrameRateMilliHz(r.streamFrameRateMilliHz);
            }
            // A 10-bit stream starts in HDR10 before the PC's HDR report arrives, as the decoder is
            // configured (assumesHdr), so the report doesn't recreate the swapchain a second in.
            if (r.currentHdrMode != null ? r.currentHdrMode : r.codecSelector.assumesHdr()) {
                renderer.setHdrMode(true, r.currentHdrMetadata);
            }
        }
        return renderer;
    }

    private String vulkanCodecName() {
        if ((r.videoFormat & MoonBridge.VIDEO_FORMAT_MASK_H265) != 0) return "hevc";
        if ((r.videoFormat & MoonBridge.VIDEO_FORMAT_MASK_AV1) != 0) return "av1";
        return "h264";
    }

    void closeUpscaler() {
        closeUpscaler(false);
    }

    void closeUpscaler(boolean handoverToVulkan) {
        if (r.upscaler != null) {
            noteHdr10PlusSeen();
            boolean warp = r.upscaler.drawsFrameWarp();
            r.upscaler.close();
            synchronized (r.reconfigure.vulkanRateLock) {
                r.upscaler = null;
                r.refreshHostFrameClockForRendererChangeLocked();
            }
            if (handoverToVulkan || r.stopping) {
                return;
            }
            r.colorLut.onPresenterHandedBackToDirect();
            r.magnifier.onPresenterHandedBackToDirect();
            if (warp) {
                switch (r.upscalingPolicy.getReason()) {
                    case HDR: declineFrameWarp(R.string.frame_warp_reason_hdr); break;
                    case SLOW: declineFrameWarp(R.string.upscaling_slow); break;
                    case DROPPED: declineFrameWarp(R.string.upscaling_dropped); break;
                    default: declineFrameWarp(R.string.frame_warp_reason_renderer);
                }
            } else {
                notifyUpscalingFallback();
            }
        }
    }

    void notifyUpscalingFallback() {
        UpscalingPolicy.Reason reason = r.upscalingPolicy.getReason();
        if (reason != UpscalingPolicy.Reason.NONE && reason != UpscalingPolicy.Reason.DISABLED &&
                reason != UpscalingPolicy.Reason.NO_UPSCALE) {
            String message = r.context.getString(R.string.upscaling_fallback, upscalingReason(reason));
            LimeLog.info(message);
            showNotice(message);
        }
    }

    private String upscalingReason(UpscalingPolicy.Reason reason) {
        switch (reason) {
            case HDR: return r.context.getString(R.string.upscaling_hdr);
            case TEN_BIT: return r.context.getString(R.string.upscaling_tenbit);
            case PYROWAVE: return r.context.getString(R.string.upscaling_pyrowave);
            case NO_UPSCALE: return r.context.getString(R.string.upscaling_native);
            case UNSUPPORTED: return r.context.getString(R.string.upscaling_unsupported);
            case GPU_ERROR: return r.context.getString(R.string.upscaling_gpu_error);
            case SLOW: return r.context.getString(R.string.upscaling_slow);
            case DROPPED: return r.context.getString(R.string.upscaling_dropped);
            case SIZE_CHANGED: return r.context.getString(R.string.upscaling_size_changed);
            default: return "";
        }
    }

    /**
     * The overlay's packed full-chroma line: the bit depth and HDR state, and why HDR is off when it was dropped.
     * The video line above it already reads "YUV 4:4:4 (packed)".
     */
    private String packedStats() {
        boolean tenBit = (r.videoFormat & MoonBridge.VIDEO_FORMAT_MASK_10BIT) != 0;
        String drop = r.codecSelector.packedHdrDrop;
        if (drop != null) return "8-bit SDR, HDR off: " + drop;
        if (!tenBit) return "8-bit SDR";
        Boolean hdr = r.currentHdrMode;
        return "10-bit " + (hdr == null ? "(waiting for the PC's HDR report)" :
                hdr ? packedHdr10PlusText(false) : "SDR (the PC reports SDR)");
    }

    /** @param ended for a whole stream's row, not for the picture on screen */
    String packedHdr10PlusText(boolean ended) {
        GlesUpscaler presenter = r.upscaler;
        PackedHdr10Plus hdr10Plus = presenter == null ? null : presenter.hdr10Plus();
        return PackedHdr10Plus.describe(r.prefs.hdrFormat == HdrFormatChoice.HDR10, screenHasHdr10Plus(),
                r.packedHdr10Plus, presenter != null && presenter.isColorLutActive(),
                hdr10Plus == null ? null : hdr10Plus.state(), ended);
    }

    /**
     * Whether HDR10+ reached the screen in this stream. Each way to the screen only knows its present
     * state, so this is also called before one ends or starts over.
     */
    boolean noteHdr10PlusSeen() {
        GlesUpscaler presenter = r.packing == null ? null : r.upscaler;
        PackedHdr10Plus packed = presenter == null ? null : presenter.hdr10Plus();
        if (vulkanPassesHdr10Plus() || (packed != null && packed.hasPassed()) ||
                MediaCodecHdrControl.directPassesHdr10Plus(r)) {
            hdr10PlusSeen = true;
        }
        return hdr10PlusSeen;
    }

    boolean screenHasHdr10Plus() {
        return HdrFormatPolicy.passesHdr10Plus(HdrPolicy.displayHdrTypes(r.outputDisplay),
                MediaFormat.COLOR_TRANSFER_ST2084);
    }

    /** Whether the next stream's packed 4:4:4 pictures are asked for with HDR10+ (nightjar#315). */
    boolean wantsPackedHdr10Plus() {
        return r.prefs.packed444 && !r.codecSelector.sdr10 && r.codecSelector.packedHdrAvailable() &&
                r.prefs.hdrFormat != HdrFormatChoice.HDR10 && screenHasHdr10Plus();
    }

    /** The overlay's name of what PyroWave's Vulkan renderer enlarges with. */
    static String pyroWaveModeName(UpscalingPolicy.Mode mode, String bilinearName) {
        return mode == UpscalingPolicy.Mode.BILINEAR ? bilinearName : "SGSR (Vulkan)";
    }

    String upscalingStats() {
        if (r.packing != null) return packedStats();
        if ((r.videoFormat & MoonBridge.VIDEO_FORMAT_MASK_PYROWAVE) != 0) {
            UpscalingPolicy.Reason reason = r.pyroWaveRenderer.getUpscalingReason();
            String mode = reason == UpscalingPolicy.Reason.NONE ?
                    pyroWaveModeName(r.prefs.upscalingMode, r.context.getString(R.string.upscaling_bilinear)) :
                    r.context.getString(R.string.upscaling_direct);
            String text = r.context.getString(R.string.perf_overlay_upscaling_pyrowave, mode);
            String explanation = upscalingReason(reason);
            return explanation.isEmpty() ? text : text + '\n' + explanation;
        }
        GlesUpscaler presenter = r.upscaler;
        boolean active = presenter != null;
        String mode = active ? (presenter.drawsFrameWarp() ? r.context.getString(r.prefs.frameWarp ?
                R.string.title_frame_warp : R.string.title_motion_cover) :
                r.context.getResources().getStringArray(R.array.upscaling_names)[r.prefs.upscalingMode.ordinal()]) :
                r.context.getString(R.string.upscaling_direct);
        float addedMs = r.upscalingPolicy == null ? -1 : r.upscalingPolicy.getAddedMs();
        String text = r.context.getString(R.string.perf_overlay_upscaling, mode, MediaCodecTelemetry.metric(active ? addedMs : 0, " ms"));
        if (active) text += '\n' + r.context.getString(R.string.upscaling_timing_estimate);
        else if (addedMs >= 0) text += '\n' + r.context.getString(R.string.upscaling_last_timing, MediaCodecTelemetry.metric(addedMs, " ms"));
        if (r.upscalingPolicy != null) {
            String reason = upscalingReason(r.upscalingPolicy.getReason());
            if (!reason.isEmpty()) text += '\n' + reason;
        }
        return text;
    }

    /** Why packed full chroma stopped, in the words of the packed path (it has no direct output to fall back to). */
    private String packedFailureReason() {
        UpscalingPolicy.Reason reason = r.upscalingPolicy.getReason();
        GlesUpscaler current = r.upscaler;
        switch (reason) {
            case SLOW: return "the GPU reconstruction could not keep up with the frame rate";
            case GPU_ERROR: {
                String detail = current == null ? null : current.failureDetail();
                return "the GPU path or decoder surface failed" + (detail == null ? "" : ": " + detail);
            }
            case HDR: return "this display no longer reports HDR10 output";
            case SIZE_CHANGED: return "the output surface changed size";
            default: return upscalingReason(reason);
        }
    }

    void checkUpscaling() {
        GlesUpscaler current = r.upscaler;
        if (current == null || r.stopping) return;
        if (r.packing != null && (r.videoFormat & MoonBridge.VIDEO_FORMAT_MASK_10BIT) != 0 &&
                !r.codecSelector.packedHdrAvailable()) r.upscalingPolicy.fail(UpscalingPolicy.Reason.HDR);
        current.checkHealth();
        if (r.upscalingPolicy.getReason() != UpscalingPolicy.Reason.NONE) {
            if (r.packing != null) {
                if (!packingFailed) {
                    packingFailed = true;
                    String reason = packedFailureReason();
                    MediaCodecDecoderRenderer.PackedFailureListener listener = r.reconfigure.packedFailureListener;
                    if (listener != null) {
                        // The listener reconnects without packed chroma, or ends the stream itself.
                        listener.onPackedFailure(reason);
                    } else {
                        MoonBridge.bridgeClDisplayMessage("Packed full-chroma presentation stopped: " + reason);
                        MoonBridge.bridgeClConnectionTerminated(-1);
                    }
                }
                return;
            }
            synchronized (r.codecRecoveryMonitor) {
                if (r.stopping) return;
                r.codecRecoveryAttempts = 0;
                r.session.requestRestart("upscaler failure");
            }
        }
    }

    void checkUpscalingOutputFormat() {
        GlesUpscaler current = r.upscaler;
        if (current == null) return;
        // AV1 from AMD encoders arrives with its alignment padding uncropped; the upscaler samples
        // the stream's part of it, and only a picture of another size ends upscaling.
        float[] crop = UpscalingPolicy.checkOutputFormat(r.outputFormat, r.packing != null, r.initialWidth, r.initialHeight,
                Boolean.TRUE.equals(r.currentHdrMode), r.codecSelector.sdr10,
                current.drawsPqWarp(), r.upscalingPolicy);
        if (crop == null) return;
        current.setPictureCrop(crop);
        if (crop[0] != 1f || crop[1] != 1f) {
            LimeLog.info("Upscaling samples the " + r.initialWidth + "x" + r.initialHeight +
                    " stream of a padded decoded picture (scale " + crop[0] + " x " + crop[1] + ")");
        }
    }

    /** The decoder time of output index, as noteDecoderOutput() kept it for GlesUpscaler.needsPts(); -1 unknown. */
    long frameWarpPtsUs(int index) {
        long[] pts = frameWarpOutputPtsUs;
        return index >= 0 && index < pts.length ? pts[index] : -1;
    }

    void recordFrameWarpPts(int index, long ptsUs) {
        if ((frameWarp || r.packing != null && r.packedHdr10Plus) && index >= 0) {
            long[] pts = frameWarpOutputPtsUs;
            if (index >= pts.length) {
                long[] grown = Arrays.copyOf(pts, index + 16);
                grown[index] = ptsUs;
                frameWarpOutputPtsUs = grown;
            } else {
                pts[index] = ptsUs;
            }
        }
    }

    void handOutputToVulkan(int lastIndex, long lastPtsUs) {
        // Vulkan owns the presentation clock. The boolean overload preserves the
        // decoder timestamp used to associate the image with its metadata.
        r.frameLatencyStats.onOutputReleased(lastIndex, System.nanoTime(), true,
                vulkanPresentReports);
        r.videoDecoder.releaseOutputBuffer(lastIndex, true);
        r.frameLatencyStats.onArtemisDecodeCounted(lastPtsUs);
    }

    /** Input thread: the frame's HDR10+ payload, {@code previous} itself when it is the same, null without one. */
    private byte[] hdr10PlusIfChanged(ByteBuffer direct, byte[] data, int length, byte[] previous) {
        if ((r.videoFormat & MoonBridge.VIDEO_FORMAT_MASK_AV1) != 0) {
            return direct != null ? Hdr10PlusSei.av1IfChanged(direct, length, previous, hdr10PlusScratch)
                    : Hdr10PlusSei.av1IfChanged(data, length, previous, hdr10PlusScratch);
        }
        if ((r.videoFormat & MoonBridge.VIDEO_FORMAT_MASK_H265) != 0) {
            return direct != null ? Hdr10PlusSei.hevcIfChanged(direct, length, previous, hdr10PlusScratch)
                    : Hdr10PlusSei.hevcIfChanged(data, length, previous, hdr10PlusScratch);
        }
        return null;
    }

    /**
     * Takes a packed 4:4:4 frame's HDR10+ for the presenter that unpacks it, and returns the range
     * of its unit, which the decoder does not get; null for a frame without one.
     */
    int[] takePackedHdr10Plus(long timestampUs, ByteBuffer direct, byte[] data, int length) {
        GlesUpscaler presenter = r.upscaler;
        PackedHdr10Plus hdr10Plus = presenter == null ? null : presenter.hdr10Plus();
        byte[] previous = hdr10Plus == null ? null : hdr10Plus.noted();
        byte[] t35 = hdr10PlusIfChanged(direct, data, length, previous);
        // A frame without one ends the last one's: the PC stopped measuring and shows static HDR10.
        if (hdr10Plus != null && t35 != previous) hdr10Plus.note(timestampUs, t35);
        if (t35 == null) return null;
        return hdr10PlusScratch.unit;
    }

    /** The presenter that unpacks 4:4:4 hands this stream's HDR10+ metadata to the screen. */
    boolean packedPassesHdr10Plus() {
        GlesUpscaler presenter = r.packing == null ? null : r.upscaler;
        PackedHdr10Plus hdr10Plus = presenter == null ? null : presenter.hdr10Plus();
        return hdr10Plus != null && hdr10Plus.state() == PackedHdr10Plus.State.PASSED;
    }

    // The frame's HDR10+ payload when it differs from the last one; a frame without one ends it.
    void noteVulkanHdr10Plus(VulkanRendererBridge vulkan, long timestampUs, ByteBuffer direct,
                             byte[] data, int length) {
        byte[] previous = r.vulkanHdr10PlusNoted;
        byte[] t35 = hdr10PlusIfChanged(direct, data, length, previous);
        if (t35 == previous) return;
        if (t35 == null) {
            // The PC stopped measuring and carries static HDR10 only from here on.
            r.vulkanHdr10PlusNoted = null;
            vulkan.noteHdr10Plus(timestampUs, null);
            return;
        }
        if (previous == null) LimeLog.info("HDR10+ metadata in the stream (" + t35.length + " bytes)");
        r.vulkanHdr10PlusNoted = t35;
        vulkan.noteHdr10Plus(timestampUs, t35);
    }

    /** The Vulkan renderer tone maps the PC's HDR to SDR because its surface refused HDR. */
    boolean isVulkanHdrToneMapped() {
        VulkanRendererBridge vulkan = r.vulkanRenderer;
        return vulkan != null && vulkan.isHdrToneMapped();
    }

    /** The Vulkan renderer presents HDR10 or HLG, not tone mapped: its current swapchain is an HDR one. */
    boolean isVulkanHdrOutput() {
        VulkanRendererBridge vulkan = r.vulkanRenderer;
        return vulkan != null && Boolean.TRUE.equals(r.currentHdrMode) &&
                HdrRecomposition.rendererShowsHdr(vulkan.getRendererText());
    }

    /** The Vulkan renderer hands this stream's HDR10+ metadata to the screen. */
    boolean vulkanPassesHdr10Plus() {
        VulkanRendererBridge vulkan = r.vulkanRenderer;
        return vulkan != null && vulkan.getHdr10PlusState() == VulkanRendererBridge.HDR10_PLUS_PASSED;
    }

    boolean takeVulkanHdr10PlusRefused() {
        VulkanRendererBridge vulkan = r.vulkanRenderer;
        if (vulkan == null || vulkanHdr10PlusRefusalTaken ||
                vulkan.getHdr10PlusState() != VulkanRendererBridge.HDR10_PLUS_REFUSED) {
            return false;
        }
        vulkanHdr10PlusRefusalTaken = true;
        return true;
    }

    boolean takeVulkanBehind() {
        if (!vulkanBehind) return false;
        vulkanBehind = false;
        return true;
    }

    HdrFormatPolicy.DrawnLimit takeVulkanHdrLimit() {
        if (r.vulkanRenderer == null) return HdrFormatPolicy.DrawnLimit.NONE;
        HdrFormatPolicy.DrawnLimit limit = vulkanHdrLimit;
        vulkanHdrLimit = HdrFormatPolicy.DrawnLimit.NONE;
        return limit;
    }

    void onFlipStatsWindow() {
        VulkanRendererBridge vulkan = r.vulkanRenderer;
        if (vulkan != null) {
            int presented = vulkan.takePresentedFrames();
            if (presented > 0) r.pictureShown = true;
            r.activeWindowVideoStats.totalFramesRendered += presented;
            long windowMs = SystemClock.uptimeMillis() - r.activeWindowVideoStats.measurementStartTimestamp;
            if (vulkanPace.window(r.activeWindowVideoStats.totalFramesReceived, presented, windowMs,
                    r.outputDisplay.getRefreshRate())) {
                LimeLog.warning("Render through Vulkan presents " + presented + " of " +
                        r.activeWindowVideoStats.totalFramesReceived + " frames received in " + windowMs +
                        " ms at " + Math.round(r.outputDisplay.getRefreshRate()) + " Hz, under " +
                        Math.round(VulkanPaceCheck.MIN_SHARE * 100) + "% for " +
                        VulkanPaceCheck.BEHIND_MS / 1000 + " s");
                vulkanBehind = true;
            }
            // The display mode can change mid-stream
            vulkan.setVsyncOffset(r.outputDisplay.getAppVsyncOffsetNanos());
            vulkan.setAdaptiveRefresh(r.vsyncPacer.holdsNothingForVrr());
        }
    }
}
