package com.limelight.nvstream.jni;

/**
 * Pure-JDK JNI boundary for {@code nightjar_core} ({@code protocol/android}).
 *
 * <p>Robolectric excludes this single class from {@code SandboxClassLoader} acquisition via
 * {@code NightjarAndroidConfigurer} so {@code System.loadLibrary("nightjar_core")} runs once on
 * the JVM's application classloader and every {@code native} symbol resolves for all sandboxes.
 * Keep this class strictly pure-JDK ({@code java.*} only, zero Android/JSON/app types) and never
 * touch {@code MoonBridge} or {@code RustBridge} during library loading.
 */
public final class NightjarJni {
    private NightjarJni() {}

    static final class Loader {
        private static final int UNCHECKED = 0;
        private static final int AVAILABLE = 1;
        private static final int UNAVAILABLE = 2;
        private volatile int state;
        private String failure;

        boolean isAvailable(Runnable loadLibrary) {
            int current = state;
            if (current != UNCHECKED) {
                return current == AVAILABLE;
            }
            return loadOnce(loadLibrary);
        }

        private synchronized boolean loadOnce(Runnable loadLibrary) {
            int current = state;
            if (current == UNCHECKED) {
                try {
                    loadLibrary.run();
                    current = AVAILABLE;
                } catch (LinkageError e) {
                    failure = "the library did not load (" + e.getMessage() + ")";
                    current = UNAVAILABLE;
                }
                // Volatile publication after the attempt finishes: either cached result is read
                // lock-free from now on, including the failure string.
                state = current;
            }
            return current == AVAILABLE;
        }

        String failure() {
            return state == UNAVAILABLE ? failure : null;
        }
    }

    private static final Loader LOADER = new Loader();
    private static final Runnable LOAD_LIBRARY = () -> System.loadLibrary("nightjar_core");
    private static volatile Throwable unavailableForTest;

    /** Simulates an unavailable {@code nightjar_core} library in JVM tests; always clear in {@code finally}. */
    public static void forceUnavailableForTest(Throwable error) {
        unavailableForTest = error;
    }

    /** Loads {@code nightjar_core} once without touching {@code MoonBridge}; false when missing or forced off. */
    public static boolean isAvailable() {
        if (unavailableForTest != null) {
            return false;
        }
        return LOADER.isAvailable(LOAD_LIBRARY);
    }

    /** Why {@link #isAvailable()} is false, or null while it is true. */
    public static String loadFailure() {
        Throwable forced = unavailableForTest;
        if (forced != null) {
            return "the library did not load (" + forced.getMessage() + ")";
        }
        return LOADER.failure();
    }

    /** Ensures {@code nightjar_core} is loaded, or throws the simulated/real {@link LinkageError}. */
    public static void ensureLoaded() {
        Throwable forced = unavailableForTest;
        if (forced != null) {
            if (forced instanceof Error) {
                throw (Error) forced;
            }
            if (forced instanceof RuntimeException) {
                throw (RuntimeException) forced;
            }
            UnsatisfiedLinkError error = new UnsatisfiedLinkError(forced.getMessage());
            error.initCause(forced);
            throw error;
        }
        if (!isAvailable()) {
            throw new UnsatisfiedLinkError(loadFailure());
        }
    }

    /** Loads {@code nightjar_core} without consulting {@link #forceUnavailableForTest(Throwable)}. */
    public static void ensureLibraryLoaded() {
        if (!LOADER.isAvailable(LOAD_LIBRARY)) {
            throw new UnsatisfiedLinkError(LOADER.failure());
        }
    }

    // --- Stream engine (lib.rs) ---

    public static native boolean rustBridgeInit(String appVersion, Class<?> moonBridgeClass);

    public static native int startConnection(
            String address, String appVersion, String rtspSessionUrl,
            int serverCodecModeSupport, int width, int height, int fps,
            int bitrate, int packetSize, int streamingRemotely,
            int audioConfiguration, int supportedVideoFormats,
            int clientRefreshRateX100, byte[] riAesKey, byte[] riAesIv,
            int videoCapabilities, int colorSpace, int colorRange,
            int hostFeatures, boolean inputOnly, boolean speakersOnly, boolean enableMic,
            boolean hapticsPcm, int pyrowaveLinkMbps, int pyrowavePaceMbps,
            boolean clientWireless, int networkGracePeriodMs, boolean packed444,
            int packed444Modes, boolean remoteMonitor, boolean unbatchedInput,
            boolean networkPriority, boolean roaming, boolean roamingMetered,
            int audioPassthrough, int hdrFormat, int videoFecPercentage,
            boolean pyrowaveEarly, boolean codecDirect,
            boolean receiveDecodePriority, boolean frameWarpRequested,
            boolean receiveCoalescing, int decodeQueueBound,
            boolean wifiKeepAwakeRequested, int screenRateX100, boolean psSpeakerPcm);

    /** {@code list_gyro_button} for the streams started from now on. */
    public static native void setGyroButton(String button);

    public static native void stopConnection();

    public static native void interruptConnection();

    public static native int networkChanged(boolean metered);

    public interface HostLossCallback {
        String gatewayToward();
        boolean isStopped();
        void log(String line);
    }

    public interface RouteWaitCallback {
        long nowMs();
        String probe(String host, int port);
        boolean isCancelled();
        boolean sleep(long ms);
        void logInfo(String line);
        void logWarn(String line);
    }

    public static native boolean hostSaidGoodbye();

    public static native boolean hostGaveUp();

    public static native String getHostAddress();

    public static native long hostLossWatchCreate();

    public static native void hostLossWatchStop(long handle);

    public static native void hostLossWatchDestroy(long handle);

    public static native int hostLossWatchGoodbye(long handle, String host, int port, HostLossCallback callback);

    /** nightjar_core::route::SILENT: what a route check says of a PC that answered before and is silent now. */
    public static final String ROUTE_SILENT = "the PC does not answer";

    public static native String routeProblem(String host, int port);

    public static native void routeStreamStarted(String host, int port, int httpsPort, boolean byPlayer);

    public static native int routeWait(String host, int port, long deadlineMs, RouteWaitCallback callback);

    public static native void sendMouseMove(short deltaX, short deltaY);

    public static native void sendMousePosition(short x, short y, short referenceWidth, short referenceHeight);

    public static native void sendMouseMoveAsMousePosition(
            short deltaX, short deltaY, short referenceWidth, short referenceHeight);

    public static native void sendMouseButton(byte buttonEvent, byte mouseButton);

    public static native void sendMultiControllerInput(
            short controllerNumber, short activeGamepadMask, int buttonFlags,
            byte leftTrigger, byte rightTrigger,
            short leftStickX, short leftStickY, short rightStickX, short rightStickY);

    public static native int sendTouchEvent(
            byte eventType, int pointerId, float x, float y, float pressure,
            float contactAreaMajor, float contactAreaMinor, short rotation);

    public static native int sendTouchEvents(
            byte[] events, int[] ids, float[] xs, float[] ys, float[] pressures,
            float[] majors, float[] minors, short[] rotations, int count);

    public static native int sendPenEvent(
            byte eventType, byte toolType, byte penButtons, float x, float y,
            float pressure, float contactAreaMajor, float contactAreaMinor,
            short rotation, byte tilt);

    public static native int sendControllerIdentityEvent(byte controllerNumber, int vendorId, int productId);

    public static native int sendSteamAttributesEvent(byte controllerNumber, byte[] attributesPacket);

    public static native int touchpadTransport();

    public static native int touchpadFrame(
            int device, int[] ids, float[] xs, float[] ys, float[] pressures, int count,
            boolean button, short widthMm, short heightMm);

    public static native int touchpadCancel();

    public static native int sendControllerArrivalEvent(
            byte controllerNumber, short activeGamepadMask, byte type,
            int supportedButtonFlags, short capabilities);

    public static native int sendControllerTouchEvent(
            byte controllerNumber, byte eventType, int pointerId,
            float x, float y, float pressure);

    public static native int sendControllerTouchEvent2(
            byte controllerNumber, byte eventType, byte touchpad, int pointerId,
            float x, float y, float pressure);

    public static native int sendControllerMotionEvent(
            byte controllerNumber, byte motionType, float x, float y, float z);

    public static native int sendControllerBatteryEvent(
            byte controllerNumber, byte batteryState, byte batteryPercentage);

    /** Input Android handed over late: its kind (InputArrival) and age, for the log. */
    public static native void noteInputArrival(byte kind, int ageMs);

    public static native void sendKeyboardInput(short keyMap, byte keyDirection, byte modifier, byte flags);

    public static native void sendMouseHighResScroll(short scrollAmount);

    public static native void sendMouseHighResHScroll(short scrollAmount);

    public static native void sendUtf8Text(byte[] text);

    public static native boolean sendServerCommand(byte[] payload);

    public static native int getPendingAudioDuration();

    public static native int testClientConnectivity(String testServerHostName, int referencePort, int testFlags);

    public static native long audioConcealer();

    /** Mute in background: the stream's sound plays as silence while {@code muted}. */
    public static native void setBackgroundAudioMuted(boolean muted);

    public static native int getPendingVideoFrames();

    public static native long getDecoderDrops();

    public static native long getEstimatedRttInfo();

    public static native long getWireBytesReceived();

    public static native long getVideoReceiveBufferInfo();

    public static native boolean reportFrameSlack(long slackNs, long periodNs);

    public static native void flushPhaseLockReport();

    public static native void resetPhaseLock();

    public static native void releasePhaseLock();

    public static native int getPhaseLockLeadUs();

    public static native boolean getAudioStreamStats(long[] out);

    public static native long sessionNowUs();

    public static native boolean hostSupportsControlMessage(int messageType);

    public static native boolean frameWarpOffered();

    public static native void frameWarpDisplay(float refreshHz, int rotation);

    public static native boolean wifiKeepAwakeActive();

    public static native void setWifiKeepAwakeUplink(boolean enabled);

    public static native long frameGenApi();

    public static native long frameWarpApi();

    public static native void frameWarpNoteFrame(long ptsUs, int frame);

    public static native long frameWarpForPts(long ptsUs, float[] out);

    public static native int frameWarpPeekForPts(long ptsUs, float[] out);

    public static native long frameWarpInputState();

    public static native int frameWarpMask(int known, int[] size, byte[] cells);

    public static native void frameWarpDecline();

    public static native int frameWarpStatus(float[] out);

    public static native boolean sendDisplayCaps(boolean hdr, float maxNits, float maxAverageNits, float minNits);

    public static native int getMicrophoneState();

    public static native int getHostPacked444Modes();
    public static native int getHostDolby();

    public static native int getAnnouncedHdrFormat();

    public static native int sendMicrophonePcm(short[] pcm, int samples);

    public static native boolean requestReconfigure(int width, int height, int fpsMillihz);

    public static native boolean sendHostTimingRequest(boolean enabled, int framePacing, boolean leftToPc);

    public static native boolean sendLinkNoticeRequest(boolean enabled);

    public static native boolean sendClockSyncProbe();

    public static native boolean tickCaptureClockProbe();

    public static native void recordCaptureLatencySubmit(int frameNumber, long submitTimeNs);

    public static native void recordCaptureLatencyDisplay(int frameNumber, long displayTimeNs);

    public static native boolean captureLatencyStats(long[] out);

    public static native void presentClockStart(int minIntervalUs, boolean adaptive);

    public static native void presentClockStop();

    public static native void presentClockReset();

    public static native boolean presentClockSchedule(long hostUs, long readyNs, long[] out);

    public static native boolean presentClockStats(long[] out);

    public static native boolean presentClockOffset(long[] out);

    public static native boolean presentClockScheduleOnGrid(
            long hostUs, long readyNs, long anchorNs, long intervalNs,
            long leadNs, long slackNs, long[] out);

    public static native void presentClockObserve(long hostUs);

    public static native int presentClockContentRate();

    public static native boolean sendCursorShapeRequest(boolean enabled);

    public static native boolean sendCursorStateRequest(boolean enabled);

    public static native boolean sendControllerAudio(int kind, byte[] payload);

    public static native boolean sendTextInputRequest(boolean enabled);

    public static native boolean sendRateChange(int serial, int bitrateKbps, int fpsMillihz);

    public static native boolean sendScreenChange(int sequence, int panel, int width, int height);

    public static native boolean sendStreamDvr(int requestId, int op, int durationSecs);

    public static native boolean sendPartyAudioOwnMix(
            int revision, int gamePct, int voicePct, int duckingCode, boolean muted, boolean continuous);

    public static native boolean sendPartyAudioGuestSlot(
            int revision, int slotId, boolean mutedForMe, int volumePct, int panPct, boolean continuous);

    public static native boolean sendPartyAudioHostOutput(int revision, boolean couchMirror);

    public static native void flushPartyAudioThrottle();

    public static native boolean sendKeyboardLayout(String bcp47Tag);

    public static native int clipboardSyncStart(String current);

    public static native int clipboardSyncStartWithImages(String current, boolean images);

    public static native int clipboardSyncLocal(String text);

    public static native int clipboardSyncLocalPng(byte[] png);

    public static native int clipboardSyncLocalBlobRef(String id, String mime, long size);

    public static native void clipboardSyncRecordHash(long hash);

    public static native boolean clipboardSyncIsRecentHash(long hash);

    public static native int usbAttach(
            int fd, String path, String name, String address, int httpPort,
            int httpsPort, String serverCertificatePem, String uniqueId,
            byte[] clientCertificateDer, byte[] clientPrivateKeyPkcs8, long ahead);

    public static native void usbStartAhead(long ahead);

    public static native void usbEndAhead(long ahead);

    public static native int usbResume(int requestId, int fd, String path);

    public static native boolean usbDetach(int requestId);

    public static native String usbList();

    public static native String usbDiagnostics();

    // --- Native API (native_api.rs) ---

    public static native void nativeApiSetSecondScreen(boolean secondScreen);

    public static native String nativeApiRequest(
            String op, String address, int httpPort, int httpsPort,
            String serverCertificatePem, String uniqueId,
            byte[] clientCertificateDer, byte[] clientPrivateKeyPkcs8,
            String argument);

    public static native String nativeApiWorkstationAgentStatus(
            String address, int httpPort, int httpsPort,
            String serverCertificatePem, String uniqueId,
            byte[] clientCertificateDer, byte[] clientPrivateKeyPkcs8);

    public static native String nativeApiWorkstationAgentAction(
            String address, int httpPort, int httpsPort,
            String serverCertificatePem, String uniqueId,
            byte[] clientCertificateDer, byte[] clientPrivateKeyPkcs8,
            String action);

    public static native long workstationSessionCreate();

    public static native boolean workstationSessionCancel(long requestId);

    public static native String workstationSessionRun(
            long requestId, String address, int httpPort, int httpsPort,
            String serverCertificatePem, String uniqueId,
            byte[] clientCertificateDer, byte[] clientPrivateKeyPkcs8,
            String argument);

    public static native long dvrDownloadCreate();

    public static native boolean dvrDownloadCancel(long transferId);

    public static native String dvrDownloadRun(
            long transferId, String address, int httpPort, int httpsPort,
            String serverCertificatePem, String uniqueId,
            byte[] clientCertificateDer, byte[] clientPrivateKeyPkcs8,
            String clipId, String destPath, Object progressListener);

    public static native String hubSyncPolicy(String op, String argument);

    // --- File transfer (files.rs) ---

    public static native long fileTransferCreate();

    public static native void fileTransferDestroy(long handle);

    public static native long fileTransferQueueUpload(long handle, String localName, long size);

    public static native long fileTransferQueueDownload(long handle, String name, String localName, long size);

    public static native boolean fileTransferCancel(long handle, long id);

    public static native void fileTransferCancelAll(long handle);

    public static native boolean fileTransferRetry(long handle, long id);

    public static native void fileTransferClearFinished(long handle);

    public static native String fileTransferSnapshot(long handle);

    public static native String fileTransferStartNext(long handle);

    public static native String fileTransferList(
            String address, int httpPort, int httpsPort, String serverCertificatePem,
            String uniqueId, byte[] clientCertificateDer, byte[] clientPrivateKeyPkcs8);

    public static native String fileTransferRun(
            long handle, long id, String address, int httpPort, int httpsPort,
            String serverCertificatePem, String uniqueId, byte[] clientCertificateDer,
            byte[] clientPrivateKeyPkcs8, int fd, Object progress);

    // --- Echo canceller (echo.rs) ---

    public static native long echoCreate();

    public static native void echoReference(long handle, short[] pcm, int length, int channels, int outputMs);

    public static native boolean echoProcess(long handle, short[] pcm, int samples);

    public static native void echoRestart(long handle);

    public static native int[] echoStats(long handle);

    public static native void echoDestroy(long handle);

    // --- Work sessions (work_session.rs) ---

    public static String workSessionOpen(
            String address, int httpPort, int httpsPort, int workPort,
            String serverCertificatePem, String uniqueId,
            byte[] clientCertificateDer, byte[] clientPrivateKeyPkcs8,
            String attachmentToken, long generation, String role, String scope,
            boolean workspacesOffered) {
        return workSessionOpen(address, httpPort, httpsPort, workPort,
                serverCertificatePem, uniqueId, clientCertificateDer, clientPrivateKeyPkcs8,
                attachmentToken, generation, role, scope, workspacesOffered, null);
    }

    public static String workSessionOpen(
            String address, int httpPort, int httpsPort, int workPort,
            String serverCertificatePem, String uniqueId,
            byte[] clientCertificateDer, byte[] clientPrivateKeyPkcs8,
            String attachmentToken, long generation, String role, String scope,
            boolean workspacesOffered, String resumeBinding) {
        ensureLibraryLoaded();
        return nativeWorkSessionOpenWithBinding(address, httpPort, httpsPort, workPort,
                serverCertificatePem, uniqueId, clientCertificateDer, clientPrivateKeyPkcs8,
                attachmentToken, generation, role, scope, workspacesOffered, resumeBinding);
    }

    public static String workSessionClose(long handle, String reason) {
        ensureLibraryLoaded();
        return nativeWorkSessionClose(handle, reason);
    }

    public static String workSessionSurfaces(long handle) {
        ensureLibraryLoaded();
        return nativeWorkSessionSurfaces(handle);
    }

    public static String workSessionApplySnapshot(long handle, String snapshotJson) {
        ensureLibraryLoaded();
        return nativeWorkSessionApplySnapshot(handle, snapshotJson);
    }

    public static String workSessionFocusSurface(long handle, long windowId, long incarnation) {
        ensureLibraryLoaded();
        return nativeWorkSessionFocusSurface(handle, windowId, incarnation);
    }

    public static boolean workSessionSendKey(long handle, int hidCode, boolean down) {
        ensureLibraryLoaded();
        return nativeWorkSessionSendKey(handle, hidCode, down);
    }

    public static boolean workSessionSendPointer(
            long handle, long windowId, long incarnation, int viewWidth, int viewHeight,
            float x, float y, int actionCode, int button) {
        ensureLibraryLoaded();
        return nativeWorkSessionSendPointer(handle, windowId, incarnation, viewWidth, viewHeight,
                x, y, actionCode, button);
    }

    public static String workSessionReleaseInput(long handle) {
        ensureLibraryLoaded();
        return nativeWorkSessionReleaseInput(handle);
    }

    public static String workSessionPoll(long handle) {
        ensureLibraryLoaded();
        return nativeWorkSessionPoll(handle);
    }

    public static String workSessionControlChannel(long handle, String opJson) {
        ensureLibraryLoaded();
        return nativeWorkSessionControlChannel(handle, opJson);
    }

    public static int workSessionDrainVideoFrame(long handle, byte[] out, long[] metaOut) {
        ensureLibraryLoaded();
        return nativeWorkSessionDrainVideoFrame(handle, out, metaOut);
    }

    public static long workSessionDrainAudioBlock(long handle, short[] out) {
        ensureLibraryLoaded();
        return nativeWorkSessionDrainAudioBlock(handle, out);
    }

    public static String workSessionPollClipboard(long handle) {
        ensureLibraryLoaded();
        return nativeWorkSessionPollClipboard(handle);
    }

    public static String workSessionCopyClipboardText(long handle, String text) {
        ensureLibraryLoaded();
        return nativeWorkSessionCopyClipboardText(handle, text);
    }

    /**
     * Fences older queued inbound clipboard text/images after an explicit local copy that is
     * not exported to the host; returns the new local clipboard revision.
     */
    public static String workSessionNoteLocalClipboardChange(long handle) {
        ensureLibraryLoaded();
        return nativeWorkSessionNoteLocalClipboardChange(handle);
    }

    public static String workSessionSetCapabilities(
            long handle, boolean securityKey, boolean wheelInput, boolean penInput,
            boolean clipboardImage, boolean filesDownload, boolean fileCancel, boolean multiApp,
            boolean microphone, boolean desktopPresentation, boolean windowEnd,
            boolean tabletGranted) {
        ensureLibraryLoaded();
        return nativeWorkSessionSetCapabilities(handle, securityKey, wheelInput, penInput,
                clipboardImage, filesDownload, fileCancel, multiApp, microphone, desktopPresentation,
                windowEnd, tabletGranted);
    }

    public static boolean workSessionSendWheel(long handle, long windowId, long incarnation,
                                               int x, int y, int dx, int dy) {
        ensureLibraryLoaded();
        return nativeWorkSessionSendWheel(handle, windowId, incarnation, x, y, dx, dy);
    }

    public static boolean workSessionSendPen(long handle, long windowId, long incarnation,
                                             int x, int y, int pressure,
                                             int tiltX, int tiltY, int buttons, int flags) {
        ensureLibraryLoaded();
        return nativeWorkSessionSendPen(handle, windowId, incarnation, x, y, pressure, tiltX,
                tiltY, buttons, flags);
    }

    public static String workSessionReleasePen(long handle) {
        ensureLibraryLoaded();
        return nativeWorkSessionReleasePen(handle);
    }

    public static String workSessionCopyClipboardImage(long handle, int width, int height,
                                                       byte[] rgba) {
        ensureLibraryLoaded();
        return nativeWorkSessionCopyClipboardImage(handle, width, height, rgba);
    }

    public static String workSessionPollClipboardImage(long handle) {
        ensureLibraryLoaded();
        return nativeWorkSessionPollClipboardImage(handle);
    }

    public static String workSessionDrainClipboardImage(long handle, byte[] out) {
        ensureLibraryLoaded();
        return nativeWorkSessionDrainClipboardImage(handle, out);
    }

    public static String workSessionSendMicrophonePcm(long handle, short[] pcm, int samples) {
        ensureLibraryLoaded();
        return nativeWorkSessionSendMicrophonePcm(handle, pcm, samples);
    }

    public static String workSessionBeginDirectFile(
            long handle, long transferId, String direction, long share, long source,
            long version, long destination, long size, String sha256, long policyRevision,
            String stagingPath, String name) {
        ensureLibraryLoaded();
        return nativeWorkSessionBeginDirectFile(handle, transferId, direction, share, source,
                version, destination, size, sha256, policyRevision, stagingPath, name);
    }

    public static String workSessionFinishDirectFile(long handle, long transferId,
                                                     byte[] replyBytes) {
        ensureLibraryLoaded();
        return nativeWorkSessionFinishDirectFile(handle, transferId, replyBytes);
    }

    public static String workSessionBeginResumeFile(long handle, long transferId) {
        ensureLibraryLoaded();
        return nativeWorkSessionBeginResumeFile(handle, transferId);
    }

    public static String workSessionFinishResumeFile(long handle, long transferId,
                                                     byte[] replyBytes) {
        ensureLibraryLoaded();
        return nativeWorkSessionFinishResumeFile(handle, transferId, replyBytes);
    }

    public static String workSessionCancelFile(long handle, long transferId) {
        ensureLibraryLoaded();
        return nativeWorkSessionCancelFile(handle, transferId);
    }

    public static String workSessionPumpFile(long handle) {
        ensureLibraryLoaded();
        return nativeWorkSessionPumpFile(handle);
    }

    public static String workSessionPollFileEvent(long handle) {
        ensureLibraryLoaded();
        return nativeWorkSessionPollFileEvent(handle);
    }

    public static int workSessionTakeDownloadFd(long handle, long transferId) {
        ensureLibraryLoaded();
        return nativeWorkSessionTakeDownloadFd(handle, transferId);
    }

    public static String workSessionReconnect(long handle, int workPort, String attachmentToken,
                                              long generation, String role, String scope) {
        return workSessionReconnect(handle, workPort, attachmentToken, generation, role, scope,
                null);
    }

    public static String workSessionReconnect(long handle, int workPort, String attachmentToken,
                                              long generation, String role, String scope,
                                              String resumeBinding) {
        ensureLibraryLoaded();
        return nativeWorkSessionReconnectWithBinding(handle, workPort, attachmentToken, generation,
                role, scope, resumeBinding);
    }

    public static String workSessionSuspend(long handle) {
        ensureLibraryLoaded();
        return nativeWorkSessionSuspend(handle);
    }

    /**
     * Applies one matched host-confirmed Apps/Desktop presentation switch to the live native
     * session, updating its scope, rotated resume binding and attachment token in place.
     */
    public static String workSessionApplyPresentationSwitch(
            long handle, String attachmentToken, long generation, String role, String scope,
            String resumeBinding) {
        ensureLibraryLoaded();
        return nativeWorkSessionApplyPresentationSwitch(handle, attachmentToken, generation, role,
                scope, resumeBinding);
    }

    public static String workSessionPollWebAuthn(long handle) {
        ensureLibraryLoaded();
        return nativeWorkSessionPollWebAuthn(handle);
    }

    public static String workSessionRespondWebAuthn(long handle, byte[] ceremonyId,
                                                   byte[] cborResponse) {
        ensureLibraryLoaded();
        return nativeWorkSessionRespondWebAuthn(handle, ceremonyId, cborResponse);
    }

    public static String workSessionCancelWebAuthn(long handle, byte[] ceremonyId) {
        ensureLibraryLoaded();
        return nativeWorkSessionCancelWebAuthn(handle, ceremonyId);
    }

    public static String workSessionPollClipboardFileOffer(long handle) {
        ensureLibraryLoaded();
        return nativeWorkSessionPollClipboardFileOffer(handle);
    }

    public static String workSessionCopyClipboardFiles(long handle, String entriesJson) {
        ensureLibraryLoaded();
        return nativeWorkSessionCopyClipboardFiles(handle, entriesJson);
    }

    public static String workSessionBeginClipboardFile(
            long handle, long transferId, String direction, long share, long source,
            long version, long destination, long size, String sha256,
            String stagingPath, String name) {
        ensureLibraryLoaded();
        return nativeWorkSessionBeginClipboardFile(handle, transferId, direction, share, source,
                version, destination, size, sha256, stagingPath, name);
    }

    public static String workSessionPrepareClipboardUpload(
            long handle, long transferId, long share, long source, long version,
            long destination, long size, String sha256, String stagingPath, String name) {
        ensureLibraryLoaded();
        return nativeWorkSessionPrepareClipboardUpload(handle, transferId, share, source,
                version, destination, size, sha256, stagingPath, name);
    }

    private static native String nativeWorkSessionOpenWithBinding(
            String address, int httpPort, int httpsPort, int workPort,
            String serverCertificatePem, String uniqueId,
            byte[] clientCertificateDer, byte[] clientPrivateKeyPkcs8,
            String attachmentToken, long generation, String role, String scope,
            boolean workspacesOffered, String resumeBinding);

    private static native String nativeWorkSessionClose(long handle, String reason);

    private static native String nativeWorkSessionSuspend(long handle);

    private static native String nativeWorkSessionSurfaces(long handle);

    private static native String nativeWorkSessionApplySnapshot(long handle, String snapshotJson);

    private static native String nativeWorkSessionFocusSurface(
            long handle, long windowId, long incarnation);

    private static native boolean nativeWorkSessionSendKey(long handle, int hidCode, boolean down);

    private static native boolean nativeWorkSessionSendPointer(
            long handle, long windowId, long incarnation, int viewWidth, int viewHeight,
            float x, float y, int actionCode, int button);

    private static native String nativeWorkSessionReleaseInput(long handle);

    private static native String nativeWorkSessionPoll(long handle);

    private static native String nativeWorkSessionControlChannel(long handle, String opJson);

    private static native int nativeWorkSessionDrainVideoFrame(
            long handle, byte[] out, long[] metaOut);

    private static native long nativeWorkSessionDrainAudioBlock(long handle, short[] out);

    private static native String nativeWorkSessionPollClipboard(long handle);

    private static native String nativeWorkSessionCopyClipboardText(long handle, String text);

    private static native String nativeWorkSessionNoteLocalClipboardChange(long handle);

    private static native String nativeWorkSessionSetCapabilities(
            long handle, boolean securityKey, boolean wheelInput, boolean penInput,
            boolean clipboardImage, boolean filesDownload, boolean fileCancel, boolean multiApp,
            boolean microphone, boolean desktopPresentation, boolean windowEnd,
            boolean tabletGranted);

    private static native boolean nativeWorkSessionSendWheel(
            long handle, long windowId, long incarnation, int x, int y, int dx, int dy);

    private static native boolean nativeWorkSessionSendPen(
            long handle, long windowId, long incarnation, int x, int y, int pressure, int tiltX,
            int tiltY, int buttons, int flags);

    private static native String nativeWorkSessionReleasePen(long handle);

    private static native String nativeWorkSessionCopyClipboardImage(
            long handle, int width, int height, byte[] rgba);

    private static native String nativeWorkSessionPollClipboardImage(long handle);

    private static native String nativeWorkSessionDrainClipboardImage(long handle, byte[] out);

    private static native String nativeWorkSessionPollClipboardFileOffer(long handle);

    private static native String nativeWorkSessionCopyClipboardFiles(
            long handle, String entriesJson);

    private static native String nativeWorkSessionBeginClipboardFile(
            long handle, long transferId, String direction, long share, long source,
            long version, long destination, long size, String sha256,
            String stagingPath, String name);

    private static native String nativeWorkSessionPrepareClipboardUpload(
            long handle, long transferId, long share, long source, long version,
            long destination, long size, String sha256, String stagingPath, String name);

    private static native String nativeWorkSessionSendMicrophonePcm(
            long handle, short[] pcm, int samples);

    private static native String nativeWorkSessionBeginDirectFile(
            long handle, long transferId, String direction, long share, long source,
            long version, long destination, long size, String sha256, long policyRevision,
            String stagingPath, String name);

    private static native String nativeWorkSessionFinishDirectFile(
            long handle, long transferId, byte[] replyBytes);

    private static native String nativeWorkSessionBeginResumeFile(
            long handle, long transferId);

    private static native String nativeWorkSessionFinishResumeFile(
            long handle, long transferId, byte[] replyBytes);

    private static native String nativeWorkSessionCancelFile(long handle, long transferId);

    private static native String nativeWorkSessionPumpFile(long handle);

    private static native String nativeWorkSessionPollFileEvent(long handle);

    private static native int nativeWorkSessionTakeDownloadFd(long handle, long transferId);

    private static native String nativeWorkSessionReconnectWithBinding(
            long handle, int workPort, String attachmentToken, long generation, String role,
            String scope, String resumeBinding);

    private static native String nativeWorkSessionApplyPresentationSwitch(
            long handle, String attachmentToken, long generation, String role, String scope,
            String resumeBinding);

    private static native String nativeWorkSessionPollWebAuthn(long handle);

    private static native String nativeWorkSessionRespondWebAuthn(
            long handle, byte[] ceremonyId, byte[] cborResponse);

    private static native String nativeWorkSessionCancelWebAuthn(long handle, byte[] ceremonyId);

    // --- Policy / core JSON models ---

    public static String streamMenuCall(String request) {
        ensureLoaded();
        return nativeStreamMenuCall(request);
    }

    public static String simpleProfileCall(String request) {
        ensureLoaded();
        return nativeSimpleProfileCall(request);
    }

    public static String collectionGroupsCall(String request) {
        ensureLoaded();
        return nativeCollectionGroupsCall(request);
    }

    public static String libraryOrderCall(String request) {
        ensureLoaded();
        return nativeLibraryOrderCall(request);
    }

    public static String sharpColorCall(String request) {
        ensureLoaded();
        return nativeSharpColorCall(request);
    }

    public static String internetPlayCall(String request) {
        ensureLoaded();
        return nativeInternetPlayCall(request);
    }

    /** Selects the Work page for this PC. Falls back to Games if the policy is unavailable. */
    public static boolean openWorkHome(boolean workAvailable, boolean lastWork) {
        if (!isAvailable()) return false;
        try {
            return nativeOpenWorkHome(workAvailable, lastWork);
        } catch (UnsatisfiedLinkError ignored) {
            // An older native library may load without the home policy.
            return false;
        }
    }

    private static native boolean nativeOpenWorkHome(boolean workAvailable, boolean lastWork);

    /** Returns only the current workspace panel, or null when the controller has gone away. */
    public static String workspacePanel(long handle, String input) {
        if (handle <= 0) return null;
        ensureLoaded();
        return nativeWorkspacePanel(handle, input);
    }

    private static native String nativeWorkspacePanel(long handle, String input);

    public static String openPlayCall(String request) {
        ensureLoaded();
        return nativeOpenPlayCall(request);
    }

    // --- Away wake relay (wake_relay.rs) ---

    /** Each step of a wake from away, as {@code {"stage", "relay", ...}} JSON, on the requesting thread. */
    public interface WakeRelayListener {
        void progress(String json);
    }

    /** A new wake request's id, for {@link #wakeRelayCancel}; {@link #wakeRelayRequest} with it ends it. */
    public static long wakeRelayCreate() {
        ensureLoaded();
        return nativeWakeRelayCreate();
    }

    public static void wakeRelayCancel(long id) {
        ensureLoaded();
        nativeWakeRelayCancel(id);
    }

    /**
     * Asks the bundle's relays in turn to wake the PC; blocks a minute or more, so never on the main thread.
     * Returns {@code {"outcome", "relays", "retry_after"}} JSON.
     */
    public static String wakeRelayRequest(long id, String bundle, WakeRelayListener listener) {
        ensureLoaded();
        return nativeWakeRelayRequest(id, bundle, listener);
    }

    private static native long nativeWakeRelayCreate();

    private static native void nativeWakeRelayCancel(long id);

    private static native String nativeWakeRelayRequest(long id, String bundle, WakeRelayListener listener);

    /** Opens the TV wake-relay worker on the app's private files directory; 0 on failure. */
    public static long wakeRelayHostOpen(String filesDir, String deviceName) {
        ensureLoaded();
        return nativeWakeRelayHostOpen(filesDir, deviceName);
    }

    /** Starts, stops or pauses the TV wake-relay worker. False when it cannot serve yet: nothing is paired. */
    public static boolean wakeRelayHostSync(long handle, boolean enabled, boolean streaming) {
        if (handle <= 0) return false;
        ensureLoaded();
        return nativeWakeRelayHostSync(handle, enabled, streaming);
    }

    /** The worker's JSON status, without secrets. */
    public static String wakeRelayHostStatus(long handle) {
        if (handle <= 0) return "{}";
        ensureLoaded();
        return nativeWakeRelayHostStatus(handle);
    }

    public static void wakeRelayHostStop(long handle) {
        if (handle <= 0) return;
        ensureLoaded();
        nativeWakeRelayHostStop(handle);
    }

    private static native long nativeWakeRelayHostOpen(String filesDir, String deviceName);

    private static native boolean nativeWakeRelayHostSync(long handle, boolean enabled, boolean streaming);

    private static native String nativeWakeRelayHostStatus(long handle);

    private static native void nativeWakeRelayHostStop(long handle);

    public static String gameInfoCall(String request) {
        ensureLoaded();
        return nativeGameInfoCall(request);
    }

    private static native String nativeStreamMenuCall(String request);

    private static native String nativeSimpleProfileCall(String request);

    private static native String nativeCollectionGroupsCall(String request);

    private static native String nativeLibraryOrderCall(String request);

    private static native String nativeSharpColorCall(String request);

    private static native String nativeInternetPlayCall(String request);

    // Membership edits return an empty string on success or an error to show locally.
    public static native String privateNetworksInit(String root, String device, boolean tailscale, boolean zerotier);
    public static native void privateNetworksEnabled(boolean enabled);
    public static native String privateNetworksSetRoutes(String id, boolean routes);
    public static native String privateNetworksConfigure(String provider, String network, boolean routes);
    public static native String privateNetworksRemove(String id);
    public static native String privateNetworksLogin(String id);
    public static native String privateNetworksStatus();

    private static native String nativeOpenPlayCall(String request);

    private static native String nativeGameInfoCall(String request);

    public static String capabilitiesCall(String request) {
        ensureLibraryLoaded();
        return nativeCapabilitiesCall(request);
    }

    public static String uriCall(String request) {
        ensureLibraryLoaded();
        return nativeUriCall(request);
    }

    public static String gamesOutsideCall(String request) {
        ensureLibraryLoaded();
        return nativeGamesOutsideCall(request);
    }

    public static String hdrCalibrationCall(String request) {
        ensureLibraryLoaded();
        return nativeHdrCalibrationCall(request);
    }

    public static String colorLutCall(String request) {
        ensureLibraryLoaded();
        return nativeColorLutCall(request);
    }

    public static byte[] colorLutCompileCube(byte[] cubeBytes, String[] metaOut) {
        ensureLibraryLoaded();
        return nativeColorLutCompileCube(cubeBytes, metaOut);
    }

    public static byte[] colorLutDecodeNjlut(byte[] njlutBytes, float[] headerOut) {
        ensureLibraryLoaded();
        return nativeColorLutDecodeNjlut(njlutBytes, headerOut);
    }

    private static native String nativeCapabilitiesCall(String request);

    private static native String nativeUriCall(String request);

    private static native String nativeGamesOutsideCall(String request);

    private static native String nativeHdrCalibrationCall(String request);

    private static native String nativeColorLutCall(String request);

    private static native byte[] nativeColorLutCompileCube(byte[] cubeBytes, String[] metaOut);

    private static native byte[] nativeColorLutDecodeNjlut(byte[] njlutBytes, float[] headerOut);
}
