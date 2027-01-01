package com.limelight.nvstream.jni;

import com.limelight.LimeLog;
import com.limelight.binding.audio.AndroidAudioRenderer;
import com.limelight.binding.video.MediaCodecDecoderRenderer;
import com.limelight.binding.video.PackedFallback;
import com.limelight.nativeapi.HostEndpoint;
import com.limelight.nvstream.NvConnectionListener;
import com.limelight.nvstream.RateChangeResult;
import com.limelight.nvstream.av.audio.AudioRenderer;
import com.limelight.nvstream.av.video.HostTimingReport;
import com.limelight.nvstream.av.video.VideoDecoderRenderer;
import com.limelight.nvstream.http.HostCapabilities;

import java.nio.ByteBuffer;
import java.util.function.BooleanSupplier;

/**
 * Static JNI bridge connecting Android stream renderers, input senders, and control-stream
 * handlers to the native streaming and Nightjar core libraries.
 */
public class MoonBridge implements MoonBridgeConstants {
    /* Wire values match client/protocol/core and client/protocol/client (originally derived from Moonlight's Limelight.h). */

    public static final short LI_CCAP_ANALOG_TRIGGERS = 0x01;
    public static final short LI_CCAP_RUMBLE          = 0x02;
    public static final short LI_CCAP_TRIGGER_RUMBLE  = 0x04;
    public static final short LI_CCAP_TOUCHPAD        = 0x08;
    public static final short LI_CCAP_ACCEL           = 0x10;
    public static final short LI_CCAP_GYRO            = 0x20;
    public static final short LI_CCAP_BATTERY_STATE   = 0x40;
    public static final short LI_CCAP_RGB_LED         = 0x80;
    public static final short LI_CCAP_DUAL_TOUCHPAD   = 0x100;
    public static final short LI_CCAP_HAPTICS_PCM     = (short)0x8000;
    /** Plays a host's controller speaker PCM (0x5602). Only on an LI_CTYPE_PS arrival: a Steam Controller's 0x4000 is another flag. */
    public static final short LI_CCAP_PS_SPEAKER_PCM  = 0x4000;

    private static volatile AudioRenderer audioRenderer;
    private static volatile VideoDecoderRenderer videoRenderer;
    private static volatile NvConnectionListener connectionListener;
    private static volatile BooleanSupplier connectionCancelled;
    // Whether the listener was told that this start failed or that its connection ended.
    private static volatile boolean startFailureReported;
    private static volatile boolean packed444Requested;
    private static volatile int networkGracePeriodMs;

    static volatile Runnable usbListener;
    static volatile int hdrFormatRequested;
    static volatile boolean roamingRequested = true;
    static volatile boolean roamingMeteredRequested;
    static volatile int audioPassthroughRequested;
    static volatile int videoFecRequested = -2;
    static volatile boolean pyrowaveEarlyRequested;
    static volatile boolean codecDirectRequested;
    static volatile boolean receiveDecodePriorityRequested;
    static volatile boolean receiveCoalescingRequested = true;
    static volatile int decodeQueueBound;
    static volatile boolean frameWarpWanted;
    static volatile boolean frameWarpRequested;
    static volatile boolean frameWarpHostTooOld;
    static volatile boolean motionCoverRequested;
    static volatile boolean wifiKeepAwakeRequested;
    static volatile int screenRateX100;
    static volatile boolean controllerSpeakerRequested;
    static volatile String gyroButtonRequested = "always";

    static {
        // The slim native library: AAudio output, USB audio for the DualSense and the controller tables.
        try {
            System.loadLibrary("moonlight-core");
        } catch (UnsatisfiedLinkError e) {
            // Host JVM unit tests (Robolectric / JUnit) run without Android's libmoonlight-core.so;
            // on Android ART/Dalvik, keep failing fast if the bundled library is missing.
            String runtime = System.getProperty("java.runtime.name", "");
            if (runtime.toLowerCase(java.util.Locale.ROOT).contains("android")) {
                throw e;
            }
        }
        // Not the Rust engine's library: its init() initialises this class, so loading it from here
        // would take RustBridge's lock under this class's init lock while another thread in
        // RustBridge.initStream() waits the other way round. The forwarders load it on first use.
    }

    public static int bridgeDrSetup(int videoFormat, int width, int height, int redrawRate) {
        VideoDecoderRenderer renderer = videoRenderer;
        if (renderer != null) {
            // This stream's DESCRIBE has the PC's packed modes now: they name why 10-bit was not picked.
            int packedModes = getHostPacked444Modes();
            if (packedModes > 0) renderer.setHostPacked444Modes(packedModes);
            // And the ANNOUNCE is out: the renderer decodes the HDR format it actually asked for.
            renderer.setAnnouncedHdrFormat(getAnnouncedHdrFormat());
            return renderer.setup(videoFormat, width, height, redrawRate);
        }
        else {
            return -1;
        }
    }

    public static int bridgeDrSetupPacking(int version, int width, int height, int colorSpace, int colorRange) {
        VideoDecoderRenderer renderer = videoRenderer;
        return renderer == null ? -1 : renderer.setChromaPacking(version, width, height, colorSpace, colorRange);
    }

    public static void bridgeClDisplayMessage(String message) {
        NvConnectionListener listener = connectionListener;
        if (listener != null) listener.displayMessage(message);
    }

    public static void bridgeDrStart() {
        VideoDecoderRenderer renderer = videoRenderer;
        if (renderer != null) renderer.start();
    }

    public static void bridgeDrStop() {
        VideoDecoderRenderer renderer = videoRenderer;
        if (renderer != null) renderer.stop();
    }

    public static void bridgeDrCleanup() {
        VideoDecoderRenderer renderer = videoRenderer;
        if (renderer != null) renderer.cleanup();
    }

    public static void bridgeDrSubmitChunks(byte[] data, int length, boolean first) {
        VideoDecoderRenderer renderer = videoRenderer;
        if (renderer != null) renderer.submitChunks(data, length, first);
    }

    // The engine's chunk batch in place; see VideoDecoderRenderer.submitChunksDirect.
    public static void bridgeDrSubmitChunksDirect(ByteBuffer data, int length, boolean first) {
        VideoDecoderRenderer renderer = videoRenderer;
        if (renderer != null) renderer.submitChunksDirect(data, length, first);
    }

    // Raw native pointer fast path for PyroWave chunks (avoids NewDirectByteBuffer upcalls).
    public static void drSubmitChunksRaw(long dataPtr, int length, boolean first) {
        VideoDecoderRenderer renderer = videoRenderer;
        if (renderer instanceof MediaCodecDecoderRenderer) {
            ((MediaCodecDecoderRenderer) renderer).submitChunksRaw(dataPtr, length, first);
        }
    }

    public static int bridgeDrSubmitDecodeUnit(byte[] decodeUnitData, int decodeUnitLength, int decodeUnitType,
                                               int frameNumber, int frameType, char frameHostProcessingLatency,
                                               long receiveTimeUs, long enqueueTimeUs, long receiveTimeNs,
                                               long presentationTimeUs) {
        VideoDecoderRenderer renderer = videoRenderer;
        return renderer == null ? DR_OK : renderer.submitDecodeUnit(decodeUnitData, decodeUnitLength,
                decodeUnitType, frameNumber, frameType, frameHostProcessingLatency, receiveTimeUs, enqueueTimeUs,
                receiveTimeNs, presentationTimeUs);
    }

    // The engine's picture data in place; see VideoDecoderRenderer.submitDirectDecodeUnit.
    public static int bridgeDrSubmitDirectDecodeUnit(ByteBuffer decodeUnitData, int decodeUnitLength, int decodeUnitType,
                                                     int frameNumber, int frameType, char frameHostProcessingLatency,
                                                     long receiveTimeUs, long enqueueTimeUs, long receiveTimeNs,
                                                     long presentationTimeUs) {
        VideoDecoderRenderer renderer = videoRenderer;
        return renderer == null ? DR_OK : renderer.submitDirectDecodeUnit(decodeUnitData, decodeUnitLength,
                decodeUnitType, frameNumber, frameType, frameHostProcessingLatency, receiveTimeUs, enqueueTimeUs,
                receiveTimeNs, presentationTimeUs);
    }

    // Raw native pointer fast path for PyroWave pictures (avoids NewDirectByteBuffer upcalls).
    public static int drSubmitRawDecodeUnit(long dataPtr, int decodeUnitLength, int decodeUnitType,
                                            int frameNumber, int frameType, char frameHostProcessingLatency,
                                            long receiveTimeUs, long enqueueTimeUs, long receiveTimeNs,
                                            long presentationTimeUs) {
        VideoDecoderRenderer renderer = videoRenderer;
        if (renderer instanceof MediaCodecDecoderRenderer) {
            return ((MediaCodecDecoderRenderer) renderer).submitRawDecodeUnit(dataPtr, decodeUnitLength,
                    decodeUnitType, frameNumber, frameType, frameHostProcessingLatency, receiveTimeUs, enqueueTimeUs,
                    receiveTimeNs, presentationTimeUs);
        }
        return DR_OK;
    }

    public static int bridgeArInit(int audioConfiguration, int sampleRate, int samplesPerFrame) {
        AudioRenderer renderer = audioRenderer;
        return renderer == null ? -1 : renderer.setup(new AudioConfiguration(audioConfiguration), sampleRate, samplesPerFrame);
    }

    public static void bridgeArStart() {
        AudioRenderer renderer = audioRenderer;
        if (renderer != null) renderer.start();
    }

    public static void abortAudioPlayback() {
        AudioRenderer renderer = audioRenderer;
        if (renderer instanceof AndroidAudioRenderer) ((AndroidAudioRenderer) renderer).abortPlayback();
    }

    public static void bridgeArStop() {
        AudioRenderer renderer = audioRenderer;
        if (renderer != null) renderer.stop();
    }

    public static void bridgeArCleanup() {
        AudioRenderer renderer = audioRenderer;
        if (renderer != null) renderer.cleanup();
    }

    // A loss already played by AAudio can leave the decoder alone.
    public static int arSkipLostSample(int frames, int pendingMs) {
        AudioRenderer renderer = audioRenderer;
        return renderer instanceof AndroidAudioRenderer
                && ((AndroidAudioRenderer) renderer).skipLostSample(frames, pendingMs) ? 1 : 0;
    }

    // Direct native-memory stereo AAudio fast path (zero short[] copy, zero getPendingAudioDuration JNI).
    public static int arPlaySampleDirect(long pcmPtr, int length, int pendingMs) {
        AudioRenderer renderer = audioRenderer;
        if (renderer instanceof AndroidAudioRenderer) {
            return ((AndroidAudioRenderer) renderer).playDecodedAudioDirect(pcmPtr, length, pendingMs);
        }
        return -1;
    }

    // Fallback short[] path with pending audio duration forwarded from Rust (zero getPendingAudioDuration JNI).
    public static void arPlaySamplePending(short[] pcmData, int length, int pendingMs) {
        AudioRenderer renderer = audioRenderer;
        if (renderer instanceof AndroidAudioRenderer) {
            ((AndroidAudioRenderer) renderer).playDecodedAudio(pcmData, length, pendingMs);
        } else if (renderer != null) {
            renderer.playDecodedAudio(pcmData, length);
        }
    }

    public static int bridgeArInitEncoded(int audioConfiguration, int codec) {
        AudioRenderer renderer = audioRenderer;
        return renderer == null ? -1 : renderer.setupEncoded(new AudioConfiguration(audioConfiguration), codec);
    }

    public static void bridgeArPlayEncoded(byte[] frame, int length) {
        AudioRenderer renderer = audioRenderer;
        if (renderer != null) renderer.playEncodedAudio(frame, length);
    }

    public static void bridgeClStageStarting(int stage) {
        // LiStartConnection resets its interrupt flag before this first callback.
        BooleanSupplier cancelled = connectionCancelled;
        if (cancelled != null && cancelled.getAsBoolean()) {
            interruptConnection();
            return;
        }
        NvConnectionListener listener = connectionListener;
        if (listener != null) {
            listener.stageStarting(getStageName(stage));
        }
    }

    public static void bridgeClStageComplete(int stage) {
        NvConnectionListener listener = connectionListener;
        if (listener != null) {
            listener.stageComplete(getStageName(stage));
        }
    }

    /**
     * Whether the listener heard, since {@link #setupBridge}, that the start failed or the
     * connection ended. A start that returns a failure without either has told nobody.
     */
    public static boolean startFailureReported() {
        return startFailureReported;
    }

    public static void markStartFailureReported(NvConnectionListener listener) {
        if (listener != null && listener == connectionListener) {
            startFailureReported = true;
        }
    }

    public static void bridgeClStageFailed(int stage, int errorCode) {
        NvConnectionListener listener = connectionListener;
        if (listener != null) {
            startFailureReported = true;
            listener.stageFailed(getStageName(stage), getPortFlagsFromStage(stage), errorCode);
        }
    }

    public static void bridgeClConnectionStarted() {
        NvConnectionListener listener = connectionListener;
        if (listener != null) {
            listener.connectionStarted();
        }
    }

    public static void bridgeClConnectionTerminated(int errorCode) {
        NvConnectionListener listener = connectionListener;
        if (listener != null) {
            startFailureReported = true;
            listener.connectionTerminated(errorCode);
        }
    }

    public static void bridgeClRumble(short controllerNumber, short lowFreqMotor, short highFreqMotor) {
        NvConnectionListener listener = connectionListener;
        if (listener != null) {
            listener.rumble(controllerNumber, lowFreqMotor, highFreqMotor);
        }
    }

    public static void bridgeClConnectionStatusUpdate(int connectionStatus) {
        NvConnectionListener listener = connectionListener;
        if (listener != null) {
            listener.connectionStatusUpdate(connectionStatus);
        }
    }

    public static void bridgeClSetHdrMode(boolean enabled, byte[] hdrMetadata) {
        NvConnectionListener listener = connectionListener;
        if (listener != null) {
            listener.setHdrMode(enabled, hdrMetadata);
        }
    }

    public static void bridgeClRumbleTriggers(short controllerNumber, short leftTrigger, short rightTrigger) {
        NvConnectionListener listener = connectionListener;
        if (listener != null) {
            listener.rumbleTriggers(controllerNumber, leftTrigger, rightTrigger);
        }
    }

    public static void bridgeClSetMotionEventState(short controllerNumber, byte eventType, short sampleRateHz) {
        NvConnectionListener listener = connectionListener;
        if (listener != null) {
            listener.setMotionEventState(controllerNumber, eventType, sampleRateHz);
        }
    }

    public static void bridgeClSetControllerLED(short controllerNumber, byte r, byte g, byte b) {
        NvConnectionListener listener = connectionListener;
        if (listener != null) {
            listener.setControllerLED(controllerNumber, r, g, b);
        }
    }

    public static void bridgeClSetAdaptiveTriggers(short controllerNumber, byte eventFlags, byte typeLeft,
                                                   byte typeRight, byte[] left, byte[] right) {
        NvConnectionListener listener = connectionListener;
        if (listener != null) {
            listener.setAdaptiveTriggers(controllerNumber, eventFlags, typeLeft, typeRight, left, right);
        }
    }

    public static void bridgeClControllerHaptics(short controllerNumber, int sequence, byte[] pcm) {
        NvConnectionListener listener = connectionListener;
        if (listener != null) {
            listener.controllerHaptics(controllerNumber, sequence, pcm);
        }
    }

    // Steam Controller (2026) haptic report (0x5504) and settings write (0x5505) routed to the
    // physical SteamController2026Driver when a controller advertises LI_CCAP_STEAM_HAPTIC / SETTINGS.
    public static void bridgeClSteamHaptic(short controllerNumber, byte[] report) {
        NvConnectionListener listener = connectionListener;
        if (listener != null) listener.steamHaptic(controllerNumber, report);
    }

    public static void bridgeClSteamSettings(short controllerNumber, byte command, byte[] triples) {
        NvConnectionListener listener = connectionListener;
        if (listener != null) listener.steamSettings(controllerNumber, command, triples);
    }

    // Host cursor shape message (0x5541, docs/protocol/cursor-shape.md), on the control stream's
    // receive thread; only between an accepted sendCursorShapeRequest(true) and the next false.
    public static void bridgeClCursorShape(byte[] message) {
        NvConnectionListener listener = connectionListener;
        if (listener != null) listener.cursorShape(message);
    }

    // Host cursor position sync (0x5542), on the control stream's receive thread when the host
    // announced 0x5542 and sendCursorShapeRequest(true) opted in with a v2 request.
    public static void bridgeClCursorPosition(boolean visible, int xNorm, int yNorm, int seq) {
        NvConnectionListener listener = connectionListener;
        if (listener != null) listener.cursorPosition(visible, xNorm, yNorm, seq);
    }

    // Host cursor state (0x5542 version 2) for automatic mouse mode, on the control stream's receive
    // thread after an accepted sendCursorStateRequest(true): flags (1 visible, 2 clipped, 4 composited),
    // the hotspot and the inclusive clip, normalized 0..65535 across the stream (the clip is zeros
    // without the clipped flag). Already in seq order with duplicates dropped.
    public static void bridgeClCursorState(int flags, int xNorm, int yNorm, int clipLeft, int clipTop,
                                           int clipRight, int clipBottom, int seq) {
        NvConnectionListener listener = connectionListener;
        if (listener != null) listener.cursorState(flags, xNorm, yNorm, clipLeft, clipTop, clipRight, clipBottom, seq);
    }

    public static void bridgeClUsbChanged() {
        Runnable listener = usbListener;
        if (listener != null) listener.run();
    }

    public static native long openUsbMicrophone(int fd, int endpoint, int interval);
    public static native int readUsbMicrophone(long handle, byte[] samples);

    public static void bridgeClLinkNotice(int state, int ceilingKbps, int currentKbps) {
        NvConnectionListener listener = connectionListener;
        if (listener != null) listener.linkNotice(state, ceilingKbps, currentKbps);
    }

    public static void bridgeClRateChange(int serial, int bitrateKbps, int fpsMillihz, int bitrateStatus,
                                          int bitrateReason, int fpsStatus, int fpsReason, int ownKbps) {
        NvConnectionListener listener = connectionListener;
        if (listener != null) {
            listener.rateChange(new RateChangeResult(serial, bitrateKbps, fpsMillihz, bitrateStatus,
                    bitrateReason, fpsStatus, fpsReason, ownKbps));
        }
    }

    public static void bridgeClScreenChange(int sequence, int reason, int panel) {
        NvConnectionListener listener = connectionListener;
        if (listener != null) listener.screenChange(sequence, reason, panel);
    }

    public static void bridgeClDvrState(int requestId, int state, int reason, int bufferedSecs,
                                        int capacitySecs, int recordingSecs, long quotaUsedBytes,
                                        long quotaLimitBytes) {
        NvConnectionListener listener = connectionListener;
        if (listener != null) {
            listener.dvrState(requestId, state, reason, bufferedSecs, capacitySecs, recordingSecs,
                    quotaUsedBytes, quotaLimitBytes);
        }
    }

    public static void bridgeClDvrClip(int requestId, int outcome, int reason, int durationSecs,
                                       long fileBytes) {
        NvConnectionListener listener = connectionListener;
        if (listener != null) listener.dvrClip(requestId, outcome, reason, durationSecs, fileBytes);
    }

    public static void bridgeClQuickSuspend(int requestId, int state, int reason, int suspendedCount,
                                            long suspendedSinceUnixMs) {
        NvConnectionListener listener = connectionListener;
        if (listener != null) {
            listener.quickSuspend(requestId, state, reason, suspendedCount, suspendedSinceUnixMs);
        }
    }

    public static void bridgeClTextInput(int kind, int inputType, int flags, int element) {
        bridgeClTextInput(kind, inputType, flags, element, -1, -1, -1, -1);
    }

    public static void bridgeClTextInput(int kind, int inputType, int flags, int element,
                                         int left, int top, int right, int bottom) {
        NvConnectionListener listener = connectionListener;
        if (listener != null) listener.textInput(kind, inputType, flags, element, left, top, right, bottom);
    }

    public static void bridgeClClipboardSync(String text) {
        NvConnectionListener listener = connectionListener;
        if (listener != null) listener.clipboardSync(text);
    }

    public static void bridgeClClipboardSyncImage(byte[] png, String companionText) {
        NvConnectionListener listener = connectionListener;
        if (listener != null) listener.clipboardSyncImage(png, companionText);
    }

    public static void bridgeClClipboardSyncBlobRef(String id, String mime, long size, String companionText) {
        NvConnectionListener listener = connectionListener;
        if (listener != null) listener.clipboardSyncBlobRef(id, mime, size, companionText);
    }

    public static void bridgeClClipboardSyncRefused(int reason) {
        NvConnectionListener listener = connectionListener;
        if (listener != null) listener.clipboardSyncRefused(reason);
    }

    public static void bridgeClAccessNotice(int seconds) {
        NvConnectionListener listener = connectionListener;
        if (listener != null) listener.accessNotice(seconds);
    }

    public static void bridgeClGuestsChanged() {
        NvConnectionListener listener = connectionListener;
        if (listener != null) listener.guestsChanged();
    }

    // The launch curtain changed: CurtainBridge.state() says how.
    public static void bridgeClLaunchCurtain() {
        NvConnectionListener listener = connectionListener;
        if (listener != null) listener.launchCurtainChanged();
    }

    // Couch Party Audio state sync (0x554C, Opcode::StateSync) on the control receive thread.
    public static void bridgeClPartyAudio(byte[] payload) {
        NvConnectionListener listener = connectionListener;
        if (listener != null) listener.partyAudio(payload);
    }

    public static void bridgeClHostTiming(byte[] payload) {
        VideoDecoderRenderer renderer = videoRenderer;
        HostTimingReport report = HostTimingReport.parse(payload);
        if (renderer != null && report != null) renderer.onHostTiming(report);
    }

    public static void bridgeClControllerAudio(int kind, byte[] payload) {
        NvConnectionListener listener = connectionListener;
        if (listener != null) listener.controllerAudio(kind, payload);
    }

    public static native long openUsbHaptics(int fd, int endpoint, int interval);
    /** True only when the kernel reported a supported speed when opening this handle. */
    public static native boolean isUsbSpeedKnown(long handle);
    public static native boolean writeUsbHaptics(long handle, byte[] samples);
    public static native void closeUsbHaptics(long handle);
    public static native void restoreUsbAudio(int fd, int controlInterface);

    public static void setupBridge(VideoDecoderRenderer videoRenderer, AudioRenderer audioRenderer,
                                   NvConnectionListener connectionListener, BooleanSupplier connectionCancelled) {
        MoonBridge.videoRenderer = videoRenderer;
        MoonBridge.audioRenderer = audioRenderer;
        MoonBridge.connectionListener = connectionListener;
        MoonBridge.connectionCancelled = connectionCancelled;
        startFailureReported = false;
    }

    public static void cleanupBridge() {
        MoonBridge.videoRenderer = null;
        MoonBridge.audioRenderer = null;
        MoonBridge.connectionListener = null;
        MoonBridge.connectionCancelled = null;
    }

    public static void requestPacked444(boolean requested) {
        packed444Requested = requested;
    }

    /**
     * A start that cannot go on, found before the engine ran a stage. The failure is reported as an
     * engine's would be: nothing else ends the connecting screen, which shows {@code message}. The
     * start's result stays -1, so what the PC offers is not forgotten for a refusal that is not its own.
     */
    private static int refuseStart(String stage, int errorCode, String message) {
        NvConnectionListener listener = connectionListener;
        if (listener != null) {
            listener.displayMessage(message);
            startFailureReported = true;
            listener.stageFailed(stage, 0, errorCode);
        }
        return -1;
    }

    /**
     * Full chroma cannot start on this device, found before the engine ran a stage: reported as the
     * engine's refusal would be, and the session reconnects without full chroma as it does when a PC
     * refuses it.
     */
    private static int refusePacked444(String message) {
        return refuseStart(PackedFallback.CHECK_STAGE, CLIENT_ERROR_PACKED_444_REFUSED, message);
    }

    public static int startConnection(String address, String appVersion,
                                      String rtspSessionUrl, int serverCodecModeSupport,
                                      int width, int height, int fps,
                                      int bitrate, int packetSize, int streamingRemotely,
                                      int audioConfiguration, int supportedVideoFormats,
                                      int clientRefreshRateX100,
                                      byte[] riAesKey, byte[] riAesIv,
                                      int videoCapabilities,
                                      int colorSpace, int colorRange,
                                      boolean unbatchedInput, boolean networkPriority, int hostFeatures,
                                      boolean inputOnly, boolean remoteMonitor, boolean speakersOnly, boolean enableMic,
                                      boolean hapticsPcm,
                                      int pyrowaveLinkMbps, int pyrowavePaceMbps, boolean clientWireless) {
        // There is one engine: a stream it cannot start fails here, on the connecting screen, saying why.
        String refusal = RustBridge.startRefusal(appVersion, serverCodecModeSupport, inputOnly);
        StreamEngine.record(refusal);
        if (refusal != null) {
            LimeLog.warning("Streaming engine: " + StreamEngine.summary());
            return refuseStart(ENGINE_STAGE, CLIENT_ERROR_ENGINE_UNAVAILABLE, refusal);
        }
        LimeLog.info("Streaming engine: " + StreamEngine.summary());
        int packedModes = 0;
        if (packed444Requested) {
            VideoDecoderRenderer renderer = videoRenderer;
            packedModes = renderer == null ? 0 :
                    renderer.preparePacked444Modes(supportedVideoFormats, width, height, fps);
            if (packedModes == 0) {
                return refusePacked444("Full chroma requires a hardware decoder for the coded size/rate and verified raw 8/10-bit GL_EXT_YUV_target sampling.");
            }
        }
        if (!RustBridge.initStream()) return -1;
        if (motionCoverRequested) hostFeatures |= HostCapabilities.NATIVE_MOTION_COVER;
        NightjarJni.setGyroButton(gyroButtonRequested);
        return NightjarJni.startConnection(address, appVersion, rtspSessionUrl, serverCodecModeSupport,
                width, height, fps, bitrate, packetSize, streamingRemotely, audioConfiguration,
                supportedVideoFormats, clientRefreshRateX100, riAesKey, riAesIv, videoCapabilities,
                colorSpace, colorRange,
                hostFeatures, inputOnly, speakersOnly, enableMic, hapticsPcm,
                pyrowaveLinkMbps, pyrowavePaceMbps, clientWireless, networkGracePeriodMs, packed444Requested, packedModes,
                remoteMonitor, unbatchedInput, networkPriority, roamingRequested, roamingMeteredRequested,
                audioPassthroughRequested, hdrFormatRequested, videoFecRequested, pyrowaveEarlyRequested,
                codecDirectRequested, receiveDecodePriorityRequested, frameWarpRequested,
                receiveCoalescingRequested, decodeQueueBound, wifiKeepAwakeRequested, screenRateX100,
                controllerSpeakerRequested);
    }

    /** Call before startConnection(); 0 keeps the native 10 second control timeout. */
    public static void setNetworkGracePeriodMs(int gracePeriodMs) {
        networkGracePeriodMs = gracePeriodMs;
    }

    public static boolean sendServerCommand(byte[] payload) {
        return NightjarJni.isAvailable() && NightjarJni.sendServerCommand(payload);
    }

    // Frames the engine dropped because its decode queue overflowed (the overflowing frame and those
    // dropped until the key frame it asked for), since the stream started: local, not network loss.
    public static long getDecoderDrops() {
        return NightjarJni.isAvailable() ? NightjarJni.getDecoderDrops() : 0L;
    }

    /**
     * The flags of the stream's ports this device cannot reach on the test server, 0 for none, or
     * ML_TEST_RESULT_INCONCLUSIVE when the test could not run (also when the Rust library did not load).
     */
    public static int testClientConnectivity(String testServerHostName, int referencePort, int testFlags) {
        return NightjarJni.isAvailable() ? NightjarJni.testClientConnectivity(testServerHostName, referencePort, testFlags)
                : ML_TEST_RESULT_INCONCLUSIVE;
    }

    public static int getPortFlagsFromTerminationErrorCode(int errorCode) {
        return PortFlags.fromTerminationErrorCode(errorCode);
    }

    /** The ports as a PC with this HTTP port has them. */
    public static String stringifyPortFlags(int portFlags, String separator, int httpPort) {
        return PortFlags.stringify(portFlags, separator, httpPort);
    }

    // The RTT is in the top 32 bits, and the RTT variance is in the bottom 32 bits
    public static long getEstimatedRttInfo() {
        return NightjarJni.isAvailable() ? NightjarJni.getEstimatedRttInfo() : -1L;
    }

    public static native byte guessControllerType(int vendorId, int productId);

    public static native boolean guessControllerHasPaddles(int vendorId, int productId);

    public static native boolean guessControllerHasShareButton(int vendorId, int productId);

    // Phase lock: reports how long a frame waited from ready to the next display latch, so a
    // Rubylight host can time frames to land just before it.
    // Collects locally; true means a new report is ready for the background sender.
    public static boolean reportFrameSlack(long slackNs, long periodNs) {
        return NightjarJni.isAvailable() && NightjarJni.reportFrameSlack(slackNs, periodNs);
    }

    public static void flushPhaseLockReport() {
        if (NightjarJni.isAvailable()) NightjarJni.flushPhaseLockReport();
    }

    public static void resetPhaseLock() {
        if (NightjarJni.isAvailable()) NightjarJni.resetPhaseLock();
    }

    public static void releasePhaseLock() {
        if (NightjarJni.isAvailable()) NightjarJni.releasePhaseLock();
    }

    // The video socket's receive buffer in bytes: asked in the top 32 bits, what the system granted in
    // the bottom. -1 when unknown.
    public static long getVideoReceiveBufferInfo() {
        return NightjarJni.isAvailable() ? NightjarJni.getVideoReceiveBufferInfo() : -1L;
    }

    // Whether this connection's host named the control message in its DESCRIBE answer
    // (a=x-rl-control, Rubylight 2.2.0+). False before the RTSP handshake and for other hosts.
    public static boolean hostSupportsControlMessage(int messageType) {
        return NightjarJni.isAvailable() && NightjarJni.hostSupportsControlMessage(messageType);
    }

    /**
     * The packed full-chroma modes the PC's DESCRIBE offered this stream (0 without), from the end
     * of the RTSP handshake on; -1 before it.
     */
    public static int getHostPacked444Modes() {
        return NightjarJni.isAvailable() ? NightjarJni.getHostPacked444Modes() : -1;
    }

    /** {@link #AUDIO_CODEC_AC3} and {@link #AUDIO_CODEC_EAC3} as this PC would send them for the stream's channels. */
    public static int getHostDolby() {
        return NightjarJni.isAvailable() ? NightjarJni.getHostDolby() : 0;
    }

    public static int getMicrophoneState() {
        return NightjarJni.isAvailable() ? NightjarJni.getMicrophoneState() : MIC_STATE_OFF;
    }

    // Asks the host to continue at width x height and fpsMillihz / 1000 fps; it answers with an
    // IDR at the new size. Only call when hostSupportsControlMessage(CONTROL_MESSAGE_RECONFIGURE).
    // Returns false when the request could not be sent.
    public static boolean requestReconfigure(int width, int height, int fpsMillihz) {
        return NightjarJni.isAvailable() && NightjarJni.requestReconfigure(width, height, fpsMillihz);
    }

    // PresentClock.schedule onto a display's vsync grid (present_clock.rs schedule_on_grid). out:
    // release time (ns), vsync (ns), vsync index from the anchor, flags (1 late, 2 shares the
    // previous frame's vsync), hold (us), host-to-vsync latency (us, -1 without clock sync) and
    // how late the frame was (us).
    public static boolean presentClockScheduleOnGrid(long hostUs, long readyNs, long anchorNs, long intervalNs,
            long leadNs, long slackNs, long[] out) {
        return NightjarJni.isAvailable() && NightjarJni.presentClockScheduleOnGrid(hostUs, readyNs, anchorNs, intervalNs, leadNs, slackNs, out);
    }

    /** Runs on any thread whenever usbList() may have changed; null stops. */
    public static void setUsbListener(Runnable listener) {
        usbListener = listener;
    }

    /**
     * Asks the host to attach the device open on fd (a UsbDeviceConnection's, which the caller
     * may close afterwards) at its usbfs path: a request id, or USB_*. {@code ahead} names the launch
     * it comes along with ({@link #usbStartAhead}), whose stream it belongs to; 0 without one.
     */
    public static int usbAttach(int fd, String path, String name, HostEndpoint host, long ahead) {
        if (host == null) return USB_HOST_FAILED;
        if (!RustBridge.initStream()) return USB_NO_STREAM;
        return NightjarJni.usbAttach(fd, path, name, host.address, host.httpPort, host.httpsPort,
                host.serverCertificatePem, host.uniqueId, host.clientCertificateDer,
                host.clientPrivateKeyPkcs8, ahead);
    }

    /**
     * Devices come along with the launch {@code ahead}, new for each, which the PC is about to be asked for and which has to
     * name it as well. One that is late goes to its stream.
     */
    public static void usbStartAhead(long ahead) {
        if (NightjarJni.isAvailable()) NightjarJni.usbStartAhead(ahead);
    }

    /** That launch ended without a stream: what was attached for it goes back. Nothing once its stream took over. */
    public static void usbEndAhead(long ahead) {
        if (NightjarJni.isAvailable()) NightjarJni.usbEndAhead(ahead);
    }

    /**
     * Goes on with an attachment in its phase "ready": the PC takes the device now, which was given back while it was
     * locked and is open on fd again. The request id, whatever became of it (usbList says), or USB_*.
     */
    public static int usbResume(int requestId, int fd, String path) {
        return NightjarJni.isAvailable() ? NightjarJni.usbResume(requestId, fd, path) : USB_NO_STREAM;
    }

    /** Detaches an attachment of this stream; false when it is not attached. */
    public static boolean usbDetach(int requestId) {
        return NightjarJni.isAvailable() && NightjarJni.usbDetach(requestId);
    }

    /** Recent USB forwarding usbfs/URB diagnostics for problem reports, or empty when none. */
    public static String usbDiagnostics() {
        if (!NightjarJni.isAvailable()) return "";
        try {
            String text = NightjarJni.usbDiagnostics();
            return text == null ? "" : text;
        } catch (UnsatisfiedLinkError e) {
            return "";
        }
    }

    /** This stream's attachments as JSON (src/usb.rs's list_json), "[]" without any. */
    public static String usbList() {
        if (!NightjarJni.isAvailable()) return "[]";
        String list = NightjarJni.usbList();
        if (list == null) {
            LimeLog.severe("USB: the attachment list did not reach Java");
            return "[]";
        }
        return list;
    }

    public static boolean sendControllerAudio(int kind, byte[] payload) {
        return NightjarJni.isAvailable() && NightjarJni.sendControllerAudio(kind, payload);
    }

    /**
     * Call before startConnection(): "Client roaming" and "Continue on mobile
     * data" for the next stream.
     */
    public static void requestRoaming(boolean enabled, boolean metered) {
        roamingRequested = enabled;
        roamingMeteredRequested = metered;
    }

    /**
     * Call before startConnection(): the passthrough codecs (AudioPassthrough.CODEC_* bits) the
     * audio route plays, or 0 for Opus.
     */
    public static void requestAudioPassthrough(int codecs) {
        audioPassthroughRequested = codecs;
    }

    /**
     * Call before startConnection(): early record push for the next stream
     * (PyroWaveDecoderRenderer.wantsEarlyRecords).
     */
    public static void requestPyroWaveEarly(boolean requested) {
        pyrowaveEarlyRequested = requested;
    }

    /**
     * Call before startConnection(): "Video data straight to the decoder" for the next stream, which
     * debug.nightjar.codec_direct overrides.
     */
    public static void requestCodecDirect(boolean requested) {
        codecDirectRequested = requested;
    }

    /**
     * Call before startConnection(): "Decoder priority for receiving" for the next stream, which
     * debug.nightjar.decode_priority overrides. Only direct submission uses it.
     */
    public static void requestReceiveDecodePriority(boolean requested) {
        receiveDecodePriorityRequested = requested;
    }

    /**
     * Call before startConnection(): "Group incoming video packets" for the next stream (UDP_GRO
     * on the video socket).
     */
    public static void requestReceiveCoalescing(boolean requested) {
        receiveCoalescingRequested = requested;
    }

    /**
     * Call before startConnection(): Frame Warp for the next stream (docs/frame-warp.md). {@code wanted} is the
     * setting, {@code listed} whether the host's serverinfo lists it, {@code hostTooOld} whether it is unlisted because
     * the PC's streaming app is older than this Nightjar's Frame Warp (the overlay then says so).
     */
    public static void requestFrameWarp(boolean wanted, boolean listed, boolean hostTooOld) {
        frameWarpWanted = wanted;
        frameWarpRequested = wanted && listed;
        frameWarpHostTooOld = !listed && hostTooOld;
    }

    /**
     * Call before startConnection(): "Smooth over lost frames" for the next stream, on and offered by the PC. It is
     * drawn as Frame Warp is, with it or alone, so everything below about Frame Warp's drawing holds for it too.
     */
    public static void requestMotionCover(boolean requested) {
        motionCoverRequested = requested;
    }

    /**
     * Call before startConnection(): "Keep Wi-Fi awake" for the next stream (only true when the
     * user opted in and the route to the PC is Wi-Fi).
     */
    public static void requestWifiKeepAwake(boolean requested) {
        wifiKeepAwakeRequested = requested;
    }

    /**
     * Call before startConnection(): the next stream can play a USB DualSense's speaker. The engine
     * asks only a host that sends it as 0x5602 for it; a Rubylight host has its own controller audio.
     */
    public static void requestControllerSpeaker(boolean requested) {
        controllerSpeakerRequested = requested;
    }

    /**
     * Call before startConnection(): the rate x 100 the screen shows the next stream at, 0 when it
     * shows none. The PC generates no more frames than that with Lossless Scaling.
     */
    public static void tellScreenRate(int rateX100) {
        screenRateX100 = Math.max(0, rateX100);
    }

    /** Call before startConnection(): the button that lets controllers' gyros through ({@code list_gyro_button}). */
    public static void requestGyroButton(String button) {
        gyroButtonRequested = button;
    }

    /** Whether the running stream negotiated Wi-Fi radio keep-awake at launch. */
    public static boolean isWifiKeepAwakeActive() {
        return wifiKeepAwakeRequested && NightjarJni.isAvailable() && NightjarJni.wifiKeepAwakeActive();
    }

    /** Toggles uplink Wi-Fi keep-awake datagrams live for Stream Doctor apply/undo. */
    public static void setWifiKeepAwakeUplink(boolean enabled) {
        if (NightjarJni.isAvailable()) {
            NightjarJni.setWifiKeepAwakeUplink(enabled);
        }
    }

    /**
     * Whether the running stream draws with Frame Warp: asked for, the host announced it, and no
     * renderer declined it. Known from the end of the RTSP handshake, so while the renderers start.
     */
    public static boolean isFrameWarpStream() {
        return (frameWarpRequested || motionCoverRequested) && NightjarJni.isAvailable() &&
                NightjarJni.frameWarpOffered();
    }

    /** The address of frame generation's table for the native renderers (jni/frame_gen_api.h), 0 without the core. */
    public static long frameGenApi() {
        return NightjarJni.isAvailable() ? NightjarJni.frameGenApi() : 0;
    }

    /** The address of the table the native renderers take (jni/frame_warp_api.h), 0 without Frame Warp. */
    public static long frameWarpApi() {
        return isFrameWarpStream() ? NightjarJni.frameWarpApi() : 0;
    }

    /** The decoder queued frame {@code frame} with presentation time {@code ptsUs}; call only on a Frame Warp stream. */
    public static void frameWarpNoteFrame(long ptsUs, int frame) {
        if (NightjarJni.isAvailable()) NightjarJni.frameWarpNoteFrame(ptsUs, frame);
    }

    public static long frameWarpForPts(long ptsUs, float[] out) {
        return NightjarJni.isAvailable() ? NightjarJni.frameWarpForPts(ptsUs, out) : Integer.toUnsignedLong(FRAME_WARP_INACTIVE);
    }

    public static int frameWarpPeekForPts(long ptsUs, float[] out) {
        return NightjarJni.isAvailable() ? NightjarJni.frameWarpPeekForPts(ptsUs, out) : FRAME_WARP_INACTIVE;
    }

    public static long frameWarpInputState() {
        return NightjarJni.isAvailable() ? NightjarJni.frameWarpInputState() : 0L;
    }

    public static int frameWarpMask(int known, int[] size, byte[] cells) {
        return NightjarJni.isAvailable() ? NightjarJni.frameWarpMask(known, size, cells)
                : (known < 0 ? FRAME_WARP_MASK_UNCHANGED : FRAME_WARP_MASK_CLEARED);
    }

    /** The renderer cannot draw Frame Warp for this stream: the host stops its work for it. */
    public static void frameWarpDecline() {
        if ((frameWarpRequested || motionCoverRequested) && NightjarJni.isAvailable()) NightjarJni.frameWarpDecline();
    }

    public static int frameWarpStatus(float[] out) {
        if (!frameWarpWanted) return FRAME_WARP_OFF;
        if (!frameWarpRequested) return frameWarpHostTooOld ? FRAME_WARP_UPDATE_HOST : FRAME_WARP_NOT_OFFERED;
        return NightjarJni.isAvailable() ? NightjarJni.frameWarpStatus(out) : FRAME_WARP_OFF_FOR_STREAM;
    }

    /** Whether the running stream (or the last one) hands PyroWave frames over while they arrive. */
    public static boolean isPyroWaveEarlyStream() {
        return pyrowaveEarlyRequested;
    }

    public static int networkChanged(boolean metered) {
        return NightjarJni.isAvailable() ? NightjarJni.networkChanged(metered) : NETWORK_CARRIES_ON;
    }

    public static void requestHdrFormat(int format) {
        hdrFormatRequested = format;
    }

    public static void requestVideoFec(int percentage) {
        videoFecRequested = Math.max(-2, Math.min(percentage, 100));
    }

    /** The HDR format this stream's ANNOUNCE asked for, 0 for stock (and before the ANNOUNCE). */
    public static int getAnnouncedHdrFormat() {
        if (hdrFormatRequested == 0 || !NightjarJni.isAvailable()) return 0;
        return NightjarJni.getAnnouncedHdrFormat();
    }

    public static void setDecodeQueueBound(int frames) {
        decodeQueueBound = frames;
    }

    public static void stopConnection() {
        if (NightjarJni.isAvailable()) NightjarJni.stopConnection();
    }

    public static void interruptConnection() {
        if (NightjarJni.isAvailable()) NightjarJni.interruptConnection();
    }

    public static void sendMouseMove(short deltaX, short deltaY) {
        if (NightjarJni.isAvailable()) NightjarJni.sendMouseMove(deltaX, deltaY);
    }

    public static void sendMousePosition(short x, short y, short referenceWidth, short referenceHeight) {
        if (NightjarJni.isAvailable()) NightjarJni.sendMousePosition(x, y, referenceWidth, referenceHeight);
    }

    public static void sendMouseMoveAsMousePosition(short deltaX, short deltaY, short referenceWidth, short referenceHeight) {
        if (NightjarJni.isAvailable()) NightjarJni.sendMouseMoveAsMousePosition(deltaX, deltaY, referenceWidth, referenceHeight);
    }

    public static void sendMouseButton(byte buttonEvent, byte mouseButton) {
        if (NightjarJni.isAvailable()) NightjarJni.sendMouseButton(buttonEvent, mouseButton);
    }

    public static void sendMultiControllerInput(short controllerNumber,
                                    short activeGamepadMask, int buttonFlags,
                                    byte leftTrigger, byte rightTrigger,
                                    short leftStickX, short leftStickY,
                                    short rightStickX, short rightStickY) {
        if (NightjarJni.isAvailable()) {
            NightjarJni.sendMultiControllerInput(controllerNumber, activeGamepadMask, buttonFlags, leftTrigger, rightTrigger, leftStickX, leftStickY, rightStickX, rightStickY);
        }
    }

    public static int sendTouchEvent(byte eventType, int pointerId, float x, float y, float pressure,
                                            float contactAreaMajor, float contactAreaMinor, short rotation) {
        return NightjarJni.isAvailable()
                ? NightjarJni.sendTouchEvent(eventType, pointerId, x, y, pressure, contactAreaMajor, contactAreaMinor, rotation)
                : LI_ERR_UNSUPPORTED;
    }

    /** Batched touch samples in sample-major order under one input lock and wake. */
    public static int sendTouchEvents(byte[] events, int[] ids, float[] xs, float[] ys, float[] pressures,
                                      float[] majors, float[] minors, short[] rotations, int count) {
        return NightjarJni.isAvailable()
                ? NightjarJni.sendTouchEvents(events, ids, xs, ys, pressures, majors, minors, rotations, count)
                : LI_ERR_UNSUPPORTED;
    }

    /** How this stream takes a physical touchpad's fingers ("Touchpad gestures on the PC"). */
    public static int touchpadTransport() {
        return NightjarJni.isAvailable() ? NightjarJni.touchpadTransport() : TOUCHPAD_NONE;
    }

    /** One motion event of a physical touchpad; 0, or the input error. */
    public static int touchpadFrame(int device, int[] ids, float[] xs, float[] ys, float[] pressures, int count,
                                    boolean button, short widthMm, short heightMm) {
        return NightjarJni.isAvailable()
                ? NightjarJni.touchpadFrame(device, ids, xs, ys, pressures, count, button, widthMm, heightMm)
                : LI_ERR_UNSUPPORTED;
    }

    /** Lifts the touchpad's fingers on the host. */
    public static int touchpadCancel() {
        return NightjarJni.isAvailable() ? NightjarJni.touchpadCancel() : LI_ERR_UNSUPPORTED;
    }

    public static int sendPenEvent(byte eventType, byte toolType, byte penButtons, float x, float y,
                                          float pressure, float contactAreaMajor, float contactAreaMinor,
                                          short rotation, byte tilt) {
        return NightjarJni.isAvailable()
                ? NightjarJni.sendPenEvent(eventType, toolType, penButtons, x, y, pressure, contactAreaMajor, contactAreaMinor, rotation, tilt)
                : LI_ERR_UNSUPPORTED;
    }

    /** Controller identity (0x55000080): the engine drops it for a host without it. */
    public static int sendControllerIdentityEvent(byte controllerNumber, int vendorId, int productId) {
        return NightjarJni.isAvailable()
                ? NightjarJni.sendControllerIdentityEvent(controllerNumber, vendorId, productId)
                : LI_ERR_UNSUPPORTED;
    }

    /** Physical Steam Controller (2026) firmware attributes (0x5500_0008), sent before LI_CTYPE_STEAM arrival. */
    public static int sendSteamAttributesEvent(byte controllerNumber, byte[] attributesPacket) {
        return (attributesPacket != null && NightjarJni.isAvailable())
                ? NightjarJni.sendSteamAttributesEvent(controllerNumber, attributesPacket)
                : LI_ERR_UNSUPPORTED;
    }

    public static int sendControllerArrivalEvent(byte controllerNumber, short activeGamepadMask, byte type, int supportedButtonFlags, short capabilities) {
        return NightjarJni.isAvailable()
                ? NightjarJni.sendControllerArrivalEvent(controllerNumber, activeGamepadMask, type, supportedButtonFlags, capabilities)
                : LI_ERR_UNSUPPORTED;
    }

    public static int sendControllerTouchEvent(byte controllerNumber, byte eventType, int pointerId, float x, float y, float pressure) {
        return NightjarJni.isAvailable()
                ? NightjarJni.sendControllerTouchEvent(controllerNumber, eventType, pointerId, x, y, pressure)
                : LI_ERR_UNSUPPORTED;
    }

    public static int sendControllerTouchEvent(byte controllerNumber, byte eventType, byte touchpad, int pointerId, float x, float y, float pressure) {
        return NightjarJni.isAvailable()
                ? NightjarJni.sendControllerTouchEvent2(controllerNumber, eventType, touchpad, pointerId, x, y, pressure)
                : LI_ERR_UNSUPPORTED;
    }

    public static int sendControllerMotionEvent(byte controllerNumber, byte motionType, float x, float y, float z) {
        return NightjarJni.isAvailable()
                ? NightjarJni.sendControllerMotionEvent(controllerNumber, motionType, x, y, z)
                : LI_ERR_UNSUPPORTED;
    }

    public static int sendControllerBatteryEvent(byte controllerNumber, byte batteryState, byte batteryPercentage) {
        return NightjarJni.isAvailable()
                ? NightjarJni.sendControllerBatteryEvent(controllerNumber, batteryState, batteryPercentage)
                : LI_ERR_UNSUPPORTED;
    }

    public static void noteInputArrival(byte kind, int ageMs) {
        if (NightjarJni.isAvailable()) NightjarJni.noteInputArrival(kind, ageMs);
    }

    public static void sendKeyboardInput(short keyMap, byte keyDirection, byte modifier, byte flags) {
        if (NightjarJni.isAvailable()) NightjarJni.sendKeyboardInput(keyMap, keyDirection, modifier, flags);
    }

    public static void sendMouseHighResScroll(short scrollAmount) {
        if (NightjarJni.isAvailable()) NightjarJni.sendMouseHighResScroll(scrollAmount);
    }

    public static void sendMouseHighResHScroll(short scrollAmount) {
        if (NightjarJni.isAvailable()) NightjarJni.sendMouseHighResHScroll(scrollAmount);
    }

    public static void sendUtf8Text(byte[] text) {
        if (NightjarJni.isAvailable()) NightjarJni.sendUtf8Text(text);
    }

    public static String getStageName(int stage) {
        return PortFlags.stageName(stage);
    }

    public static int getPendingAudioDuration() {
        return NightjarJni.isAvailable() ? NightjarJni.getPendingAudioDuration() : 0;
    }

    /** The engine's session clock in microseconds, which the Vulkan renderer maps receive times with. */
    public static long sessionNowUs() {
        return NightjarJni.isAvailable() ? NightjarJni.sessionNowUs() : 0L;
    }

    /** The engine's Opus concealer for the AAudio callback, a C function pointer for aaudio_output.c. */
    public static long audioConcealer() {
        return NightjarJni.isAvailable() ? NightjarJni.audioConcealer() : 0L;
    }

    public static int getPendingVideoFrames() {
        return NightjarJni.isAvailable() ? NightjarJni.getPendingVideoFrames() : 0;
    }

    public static int getPortFlagsFromStage(int stage) {
        return PortFlags.fromStage(stage);
    }

    /** Whether this session's host's own disconnect ended the connection, not a silence past the timeout. */
    public static boolean hostSaidGoodbye() {
        return NightjarJni.isAvailable() && NightjarJni.hostSaidGoodbye();
    }

    /** Whether the PC ended this session's stream in a long silence, which is reported as a lost connection. */
    public static boolean hostGaveUp() {
        return NightjarJni.isAvailable() && NightjarJni.hostGaveUp();
    }

    /** The address the running stream connected to (as text, no DNS), or null without one. */
    public static String getHostAddress() {
        return NightjarJni.isAvailable() ? NightjarJni.getHostAddress() : null;
    }

    /** nightjar_core::host_loss::watch_goodbye: probes after the host's goodbye. */
    public static int hostLossWatchGoodbye(long handle, String host, int port, NightjarJni.HostLossCallback callback) {
        return NightjarJni.isAvailable() ? NightjarJni.hostLossWatchGoodbye(handle, host, port, callback) : 2;
    }

    public static boolean hostLossAvailable() {
        return NightjarJni.isAvailable();
    }

    public static long getWireBytesReceived() {
        return NightjarJni.isAvailable() ? NightjarJni.getWireBytesReceived() : 0L;
    }

    public static final int AUDIO_STATS_FIELDS = 5;
    public static final int AUDIO_STAT_CODEC = 0;
    public static final int AUDIO_STAT_CHANNELS = 1;
    public static final int AUDIO_STAT_SAMPLE_RATE = 2;
    public static final int AUDIO_STAT_BIT_DEPTH = 3;
    public static final int AUDIO_STAT_WIRE_BYTES = 4;

    public static final int AUDIO_CODEC_OPUS = 1;
    public static final int AUDIO_CODEC_PCM = 2;
    public static final int AUDIO_CODEC_AC3 = 4;
    public static final int AUDIO_CODEC_EAC3 = 8;

    public static int getPhaseLockLeadUs() {
        return NightjarJni.isAvailable() ? NightjarJni.getPhaseLockLeadUs() : Integer.MIN_VALUE;
    }

    /** Fills {@code out} (length {@link #AUDIO_STATS_FIELDS}) with active audio codec/format/bytes telemetry. */
    public static boolean getAudioStreamStats(long[] out) {
        return out != null && out.length >= AUDIO_STATS_FIELDS
                && NightjarJni.isAvailable() && NightjarJni.getAudioStreamStats(out);
    }

    public static boolean sendDisplayCaps(boolean hdr, float maxNits, float maxAverageNits, float minNits) {
        return NightjarJni.isAvailable() && NightjarJni.sendDisplayCaps(hdr, maxNits, maxAverageNits, minNits);
    }

    public static int sendMicrophonePcm(short[] pcm, int samples) {
        return NightjarJni.isAvailable() ? NightjarJni.sendMicrophonePcm(pcm, samples) : -1;
    }

    /**
     * Also says what a game slower than the stream needs with this frame pacing (Rust's slower_games). leftToPc: this
     * device leaves evening out such a game to the PC.
     */
    public static boolean sendHostTimingRequest(boolean enabled, int framePacing, boolean leftToPc) {
        return NightjarJni.isAvailable() && NightjarJni.sendHostTimingRequest(enabled, framePacing, leftToPc);
    }

    public static boolean sendLinkNoticeRequest(boolean enabled) {
        return NightjarJni.isAvailable() && NightjarJni.sendLinkNoticeRequest(enabled);
    }

    public static boolean sendClockSyncProbe() {
        return NightjarJni.isAvailable() && NightjarJni.sendClockSyncProbe();
    }

    public static boolean tickCaptureClockProbe() {
        return NightjarJni.isAvailable() && NightjarJni.tickCaptureClockProbe();
    }

    public static void recordCaptureLatencySubmit(int frameNumber, long submitTimeNs) {
        if (NightjarJni.isAvailable()) NightjarJni.recordCaptureLatencySubmit(frameNumber, submitTimeNs);
    }

    public static void recordCaptureLatencyDisplay(int frameNumber, long displayTimeNs) {
        if (NightjarJni.isAvailable()) NightjarJni.recordCaptureLatencyDisplay(frameNumber, displayTimeNs);
    }

    public static boolean captureLatencyStats(long[] out) {
        return NightjarJni.isAvailable() && NightjarJni.captureLatencyStats(out);
    }

    public static void presentClockStart(int minIntervalUs, boolean adaptive) {
        if (NightjarJni.isAvailable()) NightjarJni.presentClockStart(minIntervalUs, adaptive);
    }

    public static void presentClockStop() {
        if (NightjarJni.isAvailable()) NightjarJni.presentClockStop();
    }

    public static void presentClockReset() {
        if (NightjarJni.isAvailable()) NightjarJni.presentClockReset();
    }

    public static boolean presentClockSchedule(long hostUs, long readyNs, long[] out) {
        return NightjarJni.isAvailable() && NightjarJni.presentClockSchedule(hostUs, readyNs, out);
    }

    public static boolean presentClockStats(long[] out) {
        return NightjarJni.isAvailable() && NightjarJni.presentClockStats(out);
    }

    public static boolean presentClockOffset(long[] out) {
        return NightjarJni.isAvailable() && NightjarJni.presentClockOffset(out);
    }

    public static void presentClockObserve(long hostUs) {
        if (NightjarJni.isAvailable()) NightjarJni.presentClockObserve(hostUs);
    }

    public static int presentClockContentRate() {
        return NightjarJni.isAvailable() ? NightjarJni.presentClockContentRate() : 0;
    }

    public static boolean sendCursorShapeRequest(boolean enabled) {
        return NightjarJni.isAvailable() && NightjarJni.sendCursorShapeRequest(enabled);
    }

    // Automatic mouse mode's one request for the whole stream: shapes, positions and cursor state
    // (0x5542 version 2, cursorState on the listener), or stop (false). Only call when the PC has
    // HostCapabilities.Feature.AUTOMATIC_MOUSE and hostSupportsControlMessage names 0x5540 and 0x5542.
    // Returns false when the request could not be sent.
    public static boolean sendCursorStateRequest(boolean enabled) {
        return NightjarJni.isAvailable() && NightjarJni.sendCursorStateRequest(enabled);
    }

    public static boolean sendTextInputRequest(boolean enabled) {
        return NightjarJni.isAvailable() && NightjarJni.sendTextInputRequest(enabled);
    }

    public static boolean sendRateChange(int serial, int bitrateKbps, int fpsMillihz) {
        return NightjarJni.isAvailable() && NightjarJni.sendRateChange(serial, bitrateKbps, fpsMillihz);
    }

    /**
     * A foldable's screen in use (0x555E): panel 0 is the one the stream started on, 1 the other, with
     * the size of the picture shown there; {@link #SCREEN_CHANGE_NO_PANEL} takes the request before
     * it back. The PC answers through {@code NvConnectionListener.screenChange}. False when it could
     * not be sent.
     */
    public static boolean sendScreenChange(int sequence, int panel, int width, int height) {
        return NightjarJni.isAvailable() && NightjarJni.sendScreenChange(sequence, panel, width, height);
    }

    public static boolean sendStreamDvr(int requestId, int op, int durationSecs) {
        return NightjarJni.isAvailable() && NightjarJni.sendStreamDvr(requestId, op, durationSecs);
    }

    /** Sends a Couch Party Audio own-mix command (0x554C); continuous slider drags coalesce to 20 Hz. */
    public static boolean sendPartyAudioOwnMix(int revision, int gamePct, int voicePct, int duckingCode,
                                               boolean muted, boolean continuous) {
        return NightjarJni.isAvailable()
                && NightjarJni.sendPartyAudioOwnMix(revision, gamePct, voicePct, duckingCode, muted, continuous);
    }

    /** Sends a Couch Party Audio per-guest slot command (0x554C); continuous slider drags coalesce to 20 Hz. */
    public static boolean sendPartyAudioGuestSlot(int revision, int slotId, boolean mutedForMe,
                                                  int volumePct, int panPct, boolean continuous) {
        return NightjarJni.isAvailable()
                && NightjarJni.sendPartyAudioGuestSlot(revision, slotId, mutedForMe, volumePct, panPct, continuous);
    }

    /** Sends a Couch Party Audio owner-only PC speaker toggle (0x554C). */
    public static boolean sendPartyAudioHostOutput(int revision, boolean couchMirror) {
        return NightjarJni.isAvailable() && NightjarJni.sendPartyAudioHostOutput(revision, couchMirror);
    }

    /** Flushes any trailing coalesced Party Audio slider command immediately (e.g. on slider release or close). */
    public static void flushPartyAudioThrottle() {
        if (NightjarJni.isAvailable()) NightjarJni.flushPartyAudioThrottle();
    }

    public static boolean sendKeyboardLayout(String bcp47Tag) {
        return NightjarJni.isAvailable() && NightjarJni.sendKeyboardLayout(bcp47Tag);
    }

    public static int clipboardSyncStart(String current) {
        return NightjarJni.isAvailable() ? NightjarJni.clipboardSyncStart(current) : CLIPBOARD_SYNC_FAILED;
    }

    public static int clipboardSyncStartWithImages(String current, boolean images) {
        return NightjarJni.isAvailable()
                ? NightjarJni.clipboardSyncStartWithImages(current, images)
                : CLIPBOARD_SYNC_FAILED;
    }

    public static int clipboardSyncLocal(String text) {
        return NightjarJni.isAvailable() ? NightjarJni.clipboardSyncLocal(text) : CLIPBOARD_COPY_FAILED;
    }

    public static int clipboardSyncLocalPng(byte[] png) {
        return NightjarJni.isAvailable() ? NightjarJni.clipboardSyncLocalPng(png) : CLIPBOARD_COPY_FAILED;
    }

    public static int clipboardSyncLocalBlobRef(String id, String mime, long size) {
        return NightjarJni.isAvailable()
                ? NightjarJni.clipboardSyncLocalBlobRef(id, mime, size)
                : CLIPBOARD_COPY_FAILED;
    }

    public static void clipboardSyncRecordHash(long hash) {
        if (NightjarJni.isAvailable()) NightjarJni.clipboardSyncRecordHash(hash);
    }

    public static boolean clipboardSyncIsRecentHash(long hash) {
        return NightjarJni.isAvailable() && NightjarJni.clipboardSyncIsRecentHash(hash);
    }
}
