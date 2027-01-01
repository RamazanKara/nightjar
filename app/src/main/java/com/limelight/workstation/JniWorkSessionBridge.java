/** JNI binding of one live mutual-TLS 1.3 Work session ({@code protocol/android/src/work_session.rs}). */
package com.limelight.workstation;

import android.view.MotionEvent;

import androidx.annotation.NonNull;
import androidx.annotation.Nullable;

import com.limelight.LimeLog;
import com.limelight.nativeapi.HostEndpoint;
import com.limelight.nativeapi.NativeWorkstation;
import com.limelight.nvstream.http.HostCapabilities;
import com.limelight.nvstream.jni.Json;
import com.limelight.nvstream.jni.NightjarJni;

import java.math.BigInteger;
import java.util.ArrayList;
import java.util.Arrays;
import java.util.Collections;
import java.util.HashMap;
import java.util.List;
import java.util.Map;
import java.util.concurrent.atomic.AtomicBoolean;
import java.util.concurrent.atomic.AtomicLong;
import java.util.function.LongSupplier;

/**
 * {@link WorkSessionBridge} backed by the Rust {@code work_session} handle slab. Every session is
 * referenced from Java by its opaque monotonic {@code i64} handle; the attachment token is passed
 * to the native open call only and is never stored, logged or included in {@link #toString()}.
 * Native control replies are JSON envelopes ({@code {"ok": ...}} or {@code {"error": ...}});
 * malformed or refused replies fail closed without claiming a connection. Hot media and input
 * paths (video drain, audio drain, key, pointer, wheel and pen) use primitive/reusable-array JNI
 * signatures to avoid per-call JSON allocation and parsing.
 *
 * <p>Attaching as controller with workspace support makes the native session register its
 * workspace panel; the resulting handle is exposed through {@link #workspaceHandle()} and
 * {@link #setWorkspaceListener(WorkspaceListener)} for {@link WorkspaceBinding}.
 */
public final class JniWorkSessionBridge implements WorkSessionBridge {
    /** Injectable native boundary so JVM tests can exercise every JSON path without libnightjar_core. */
    public interface NativeBridge {
        String open(String address, int httpPort, int httpsPort, int workPort,
                    String serverCertificatePem, String uniqueId,
                    byte[] clientCertificateDer, byte[] clientPrivateKeyPkcs8,
                    String attachmentToken, long generation, String role, String scope,
                    boolean workspacesOffered);

        default String openWithBinding(String address, int httpPort, int httpsPort, int workPort,
                                       String serverCertificatePem, String uniqueId,
                                       byte[] clientCertificateDer,
                                       byte[] clientPrivateKeyPkcs8,
                                       String attachmentToken, long generation, String role,
                                       String scope, boolean workspacesOffered,
                                       String resumeBinding) {
            return open(address, httpPort, httpsPort, workPort, serverCertificatePem, uniqueId,
                    clientCertificateDer, clientPrivateKeyPkcs8, attachmentToken, generation,
                    role, scope, workspacesOffered);
        }

        String close(long handle, String reason);

        String surfaces(long handle);

        String applySnapshot(long handle, String snapshotJson);

        String focusSurface(long handle, long windowId, long incarnation);

        boolean sendKey(long handle, int hidCode, boolean down);

        boolean sendPointer(long handle, long windowId, long incarnation, int viewWidth,
                            int viewHeight, float x, float y, int actionCode, int button);

        String releaseInput(long handle);

        String poll(long handle);

        String controlChannel(long handle, String opJson);

        /**
         * Combined peek/drain for the oldest queued video access unit.
         * Writes metadata into {@code metaOut} (length {@link #VIDEO_META_LEN}) and returns
         * {@link #VIDEO_DRAIN_EMPTY}, {@link #VIDEO_DRAIN_OK}, {@link #VIDEO_DRAIN_NEED_BUFFER},
         * or {@link #VIDEO_DRAIN_ERROR}.
         */
        int drainVideoFrame(long handle, @Nullable byte[] out, long[] metaOut);

        /**
         * Drains the oldest queued 5 ms stereo playback block into {@code out}.
         * Returns {@code 0} when empty, {@code -1} on error/rejection, or
         * {@code (remainingNanos << 16) | sampleCount} when populated.
         */
        long drainAudioBlock(long handle, short[] out);

        String pollClipboard(long handle);

        String copyClipboardText(long handle, String text);

        default String noteLocalClipboardChange(long handle) {
            return null;
        }

        String pollWebAuthn(long handle);

        String respondWebAuthn(long handle, byte[] ceremonyId, byte[] cborResponse);

        String cancelWebAuthn(long handle, byte[] ceremonyId);

        default String setCapabilities(long handle, boolean securityKey, boolean wheelInput,
                                       boolean penInput, boolean clipboardImage,
                                       boolean filesDownload, boolean fileCancel, boolean multiApp,
                                       boolean microphone, boolean desktopPresentation,
                                       boolean windowEnd, boolean tabletGranted) {
            return null;
        }

        default boolean sendWheel(long handle, long windowId, long incarnation,
                                  int x, int y, int dx, int dy) {
            return false;
        }

        default boolean sendPen(long handle, long windowId, long incarnation,
                                int x, int y, int pressure, int tiltX, int tiltY,
                                int buttons, int flags) {
            return false;
        }

        default String releasePen(long handle) {
            return null;
        }

        default String copyClipboardImage(long handle, int width, int height, byte[] rgba) {
            return null;
        }

        default String pollClipboardImage(long handle) {
            return null;
        }

        default String drainClipboardImage(long handle, byte[] out) {
            return null;
        }

        default String pollClipboardFileOffer(long handle) {
            return null;
        }

        default String copyClipboardFiles(long handle, String entriesJson) {
            return null;
        }

        default String beginClipboardFile(long handle, long transferId, String direction,
                                          long share, long source, long version, long destination,
                                          long size, String sha256, String stagingPath,
                                          String name) {
            return null;
        }

        default String prepareClipboardUpload(long handle, long transferId, long share,
                                              long source, long version, long destination,
                                              long size, String sha256, String stagingPath,
                                              String name) {
            return null;
        }

        default String sendMicrophonePcm(long handle, short[] pcm, int samples) {
            return null;
        }

        default String beginDirectFile(long handle, long transferId, String direction,
                                       long share, long source, long version, long destination,
                                       long size, String sha256, long policyRevision,
                                       String stagingPath, String name) {
            return null;
        }

        default String finishDirectFile(long handle, long transferId, byte[] replyBytes) {
            return null;
        }

        default String beginResumeFile(long handle, long transferId) {
            return null;
        }

        default String finishResumeFile(long handle, long transferId, byte[] replyBytes) {
            return null;
        }

        default String cancelFile(long handle, long transferId) {
            return null;
        }

        default String pumpFile(long handle) {
            return null;
        }

        default String pollFileEvent(long handle) {
            return null;
        }

        default int takeDownloadFd(long handle, long transferId) {
            return -1;
        }

        default String reconnect(long handle, int workPort, String attachmentToken,
                                 long generation, String role, String scope) {
            return null;
        }

        default String reconnectWithBinding(long handle, int workPort, String attachmentToken,
                                            long generation, String role, String scope,
                                            String resumeBinding) {
            return reconnect(handle, workPort, attachmentToken, generation, role, scope);
        }

        default String applyPresentationSwitch(long handle, String attachmentToken,
                                               long generation, String role, String scope,
                                               String resumeBinding) {
            return null;
        }

        default String suspend(long handle) {
            return null;
        }
    }

    /** Notified on the calling thread whenever the native workspace panel handle appears or drops. */
    public interface WorkspaceListener {
        void onWorkspaceHandleChanged(long handle);
    }

    static final int VIDEO_META_WINDOW = 0;
    static final int VIDEO_META_INCARNATION = 1;
    static final int VIDEO_META_CODEC = 2;
    static final int VIDEO_META_WIDTH = 3;
    static final int VIDEO_META_HEIGHT = 4;
    static final int VIDEO_META_TIMESTAMP_US = 5;
    static final int VIDEO_META_IDR = 6;
    static final int VIDEO_META_REVISION = 7;
    static final int VIDEO_META_FRAME_NUMBER = 8;
    static final int VIDEO_META_LENGTH = 9;
    static final int VIDEO_META_WINDOW_WIDTH = 10;
    static final int VIDEO_META_WINDOW_HEIGHT = 11;
    static final int VIDEO_META_LEN = 12;
    static final int VIDEO_DRAIN_ERROR = -1;
    static final int VIDEO_DRAIN_EMPTY = 0;
    static final int VIDEO_DRAIN_OK = 1;
    static final int VIDEO_DRAIN_NEED_BUFFER = 2;

    private static final String CLOSE_DISCONNECT = "disconnect";
    private static final String CLOSE_CONNECTION_LOST = "connection_lost";

    private static final NativeBridge NIGHTJAR = new NativeBridge() {
        @Override
        public String open(String address, int httpPort, int httpsPort, int workPort,
                           String serverCertificatePem, String uniqueId,
                           byte[] clientCertificateDer, byte[] clientPrivateKeyPkcs8,
                           String attachmentToken, long generation, String role, String scope,
                           boolean workspacesOffered) {
            return NightjarJni.workSessionOpen(address, httpPort, httpsPort, workPort,
                    serverCertificatePem, uniqueId, clientCertificateDer,
                    clientPrivateKeyPkcs8, attachmentToken, generation, role, scope,
                    workspacesOffered);
        }

        @Override
        public String openWithBinding(String address, int httpPort, int httpsPort, int workPort,
                                      String serverCertificatePem, String uniqueId,
                                      byte[] clientCertificateDer,
                                      byte[] clientPrivateKeyPkcs8,
                                      String attachmentToken, long generation, String role,
                                      String scope, boolean workspacesOffered,
                                      String resumeBinding) {
            return NightjarJni.workSessionOpen(address, httpPort, httpsPort, workPort,
                    serverCertificatePem, uniqueId, clientCertificateDer,
                    clientPrivateKeyPkcs8, attachmentToken, generation, role, scope,
                    workspacesOffered, resumeBinding);
        }

        @Override
        public String close(long handle, String reason) {
            return NightjarJni.workSessionClose(handle, reason);
        }

        @Override
        public String surfaces(long handle) {
            return NightjarJni.workSessionSurfaces(handle);
        }

        @Override
        public String applySnapshot(long handle, String snapshotJson) {
            return NightjarJni.workSessionApplySnapshot(handle, snapshotJson);
        }

        @Override
        public String focusSurface(long handle, long windowId, long incarnation) {
            return NightjarJni.workSessionFocusSurface(handle, windowId, incarnation);
        }

        @Override
        public boolean sendKey(long handle, int hidCode, boolean down) {
            return NightjarJni.workSessionSendKey(handle, hidCode, down);
        }

        @Override
        public boolean sendPointer(long handle, long windowId, long incarnation, int viewWidth,
                                   int viewHeight, float x, float y, int actionCode, int button) {
            return NightjarJni.workSessionSendPointer(handle, windowId, incarnation, viewWidth,
                    viewHeight, x, y, actionCode, button);
        }

        @Override
        public String releaseInput(long handle) {
            return NightjarJni.workSessionReleaseInput(handle);
        }

        @Override
        public String poll(long handle) {
            return NightjarJni.workSessionPoll(handle);
        }

        @Override
        public String controlChannel(long handle, String opJson) {
            return NightjarJni.workSessionControlChannel(handle, opJson);
        }

        @Override
        public int drainVideoFrame(long handle, @Nullable byte[] out, long[] metaOut) {
            return NightjarJni.workSessionDrainVideoFrame(handle, out, metaOut);
        }

        @Override
        public long drainAudioBlock(long handle, short[] out) {
            return NightjarJni.workSessionDrainAudioBlock(handle, out);
        }

        @Override
        public String pollClipboard(long handle) {
            return NightjarJni.workSessionPollClipboard(handle);
        }

        @Override
        public String copyClipboardText(long handle, String text) {
            return NightjarJni.workSessionCopyClipboardText(handle, text);
        }

        @Override
        public String noteLocalClipboardChange(long handle) {
            return NightjarJni.workSessionNoteLocalClipboardChange(handle);
        }

        @Override
        public String pollWebAuthn(long handle) {
            return NightjarJni.workSessionPollWebAuthn(handle);
        }

        @Override
        public String respondWebAuthn(long handle, byte[] ceremonyId, byte[] cborResponse) {
            return NightjarJni.workSessionRespondWebAuthn(handle, ceremonyId, cborResponse);
        }

        @Override
        public String cancelWebAuthn(long handle, byte[] ceremonyId) {
            return NightjarJni.workSessionCancelWebAuthn(handle, ceremonyId);
        }

        @Override
        public String setCapabilities(long handle, boolean securityKey, boolean wheelInput,
                                      boolean penInput, boolean clipboardImage,
                                      boolean filesDownload, boolean fileCancel, boolean multiApp,
                                      boolean microphone, boolean desktopPresentation,
                                      boolean windowEnd, boolean tabletGranted) {
            return NightjarJni.workSessionSetCapabilities(handle, securityKey, wheelInput,
                    penInput, clipboardImage, filesDownload, fileCancel, multiApp, microphone,
                    desktopPresentation, windowEnd, tabletGranted);
        }

        @Override
        public boolean sendWheel(long handle, long windowId, long incarnation,
                                 int x, int y, int dx, int dy) {
            return NightjarJni.workSessionSendWheel(handle, windowId, incarnation, x, y, dx, dy);
        }

        @Override
        public boolean sendPen(long handle, long windowId, long incarnation,
                               int x, int y, int pressure, int tiltX, int tiltY,
                               int buttons, int flags) {
            return NightjarJni.workSessionSendPen(handle, windowId, incarnation, x, y, pressure,
                    tiltX, tiltY, buttons, flags);
        }

        @Override
        public String releasePen(long handle) {
            return NightjarJni.workSessionReleasePen(handle);
        }

        @Override
        public String copyClipboardImage(long handle, int width, int height, byte[] rgba) {
            return NightjarJni.workSessionCopyClipboardImage(handle, width, height, rgba);
        }

        @Override
        public String pollClipboardImage(long handle) {
            return NightjarJni.workSessionPollClipboardImage(handle);
        }

        @Override
        public String drainClipboardImage(long handle, byte[] out) {
            return NightjarJni.workSessionDrainClipboardImage(handle, out);
        }

        @Override
        public String pollClipboardFileOffer(long handle) {
            return NightjarJni.workSessionPollClipboardFileOffer(handle);
        }

        @Override
        public String copyClipboardFiles(long handle, String entriesJson) {
            return NightjarJni.workSessionCopyClipboardFiles(handle, entriesJson);
        }

        @Override
        public String beginClipboardFile(long handle, long transferId, String direction,
                                         long share, long source, long version, long destination,
                                         long size, String sha256, String stagingPath,
                                         String name) {
            return NightjarJni.workSessionBeginClipboardFile(handle, transferId, direction,
                    share, source, version, destination, size, sha256, stagingPath, name);
        }

        @Override
        public String prepareClipboardUpload(long handle, long transferId, long share,
                                             long source, long version, long destination,
                                             long size, String sha256, String stagingPath,
                                             String name) {
            return NightjarJni.workSessionPrepareClipboardUpload(handle, transferId, share,
                    source, version, destination, size, sha256, stagingPath, name);
        }

        @Override
        public String sendMicrophonePcm(long handle, short[] pcm, int samples) {
            return NightjarJni.workSessionSendMicrophonePcm(handle, pcm, samples);
        }

        @Override
        public String beginDirectFile(long handle, long transferId, String direction,
                                      long share, long source, long version, long destination,
                                      long size, String sha256, long policyRevision,
                                      String stagingPath, String name) {
            return NightjarJni.workSessionBeginDirectFile(handle, transferId, direction, share,
                    source, version, destination, size, sha256, policyRevision, stagingPath,
                    name);
        }

        @Override
        public String finishDirectFile(long handle, long transferId, byte[] replyBytes) {
            return NightjarJni.workSessionFinishDirectFile(handle, transferId, replyBytes);
        }

        @Override
        public String beginResumeFile(long handle, long transferId) {
            return NightjarJni.workSessionBeginResumeFile(handle, transferId);
        }

        @Override
        public String finishResumeFile(long handle, long transferId, byte[] replyBytes) {
            return NightjarJni.workSessionFinishResumeFile(handle, transferId, replyBytes);
        }

        @Override
        public String cancelFile(long handle, long transferId) {
            return NightjarJni.workSessionCancelFile(handle, transferId);
        }

        @Override
        public String pumpFile(long handle) {
            return NightjarJni.workSessionPumpFile(handle);
        }

        @Override
        public String pollFileEvent(long handle) {
            return NightjarJni.workSessionPollFileEvent(handle);
        }

        @Override
        public int takeDownloadFd(long handle, long transferId) {
            return NightjarJni.workSessionTakeDownloadFd(handle, transferId);
        }

        @Override
        public String reconnect(long handle, int workPort, String attachmentToken,
                                long generation, String role, String scope) {
            return NightjarJni.workSessionReconnect(handle, workPort, attachmentToken,
                    generation, role, scope);
        }

        @Override
        public String reconnectWithBinding(long handle, int workPort, String attachmentToken,
                                           long generation, String role, String scope,
                                           String resumeBinding) {
            return NightjarJni.workSessionReconnect(handle, workPort, attachmentToken,
                    generation, role, scope, resumeBinding);
        }

        @Override
        public String applyPresentationSwitch(long handle, String attachmentToken,
                                              long generation, String role, String scope,
                                              String resumeBinding) {
            return NightjarJni.workSessionApplyPresentationSwitch(handle, attachmentToken,
                    generation, role, scope, resumeBinding);
        }

        @Override
        public String suspend(long handle) {
            return NightjarJni.workSessionSuspend(handle);
        }
    };

    private final HostEndpoint endpoint;
    private final boolean workspacesOffered;
    private final NativeBridge nativeBridge;
    private static final long INPUT_REFUSED_LOG_INTERVAL_NS = 2_000_000_000L;
    private final AtomicLong lastInputRefusedLogNs = new AtomicLong(Long.MIN_VALUE);
    private final LongSupplier nanoClock;
    private final Object lock = new Object();
    // Drain calls borrow reusable arrays. Lifecycle cleanup takes this after
    // lock. Drains read volatile handle/connected and never take lock.
    private final Object mediaLock = new Object();

    private volatile long handle;
    private volatile long workspaceHandle;
    private volatile boolean connected;
    private volatile WorkspaceListener workspaceListener;
    private PresentationMode presentationMode = PresentationMode.WINDOW;
    private List<Surface> surfaces = Collections.emptyList();
    @Nullable private String lastSurfaceReply;
    private final Map<Long, Long> incarnations = new HashMap<>();
    @Nullable private byte[] videoBuffer;
    // The decoder wipes each consumed frame. Keep the high-water mark too, so a dropped
    // frame or a shorter reuse is still fully erased on the next empty drain.
    private int videoDirtyEnd = Integer.MAX_VALUE;
    private final long[] videoMeta = new long[VIDEO_META_LEN];
    private final short[] audioBuffer = new short[WorkAudioPlayer.MAX_BLOCK_SAMPLES];
    @Nullable private volatile String lastEvent;
    @Nullable private volatile String lastService;
    private volatile long lastPresentationRequest;
    private volatile boolean lastKeyframeRequested;
    private final AtomicBoolean windowFailing = new AtomicBoolean();
    private volatile boolean noWindowOpen;
    private volatile int openWindows;
    private volatile int windowShown;
    @Nullable private volatile String noPicture;
    private volatile boolean inputHeldBack;
    @Nullable private volatile String typingNote;
    private volatile boolean videoLive;
    private volatile boolean videoWorkspace;
    private volatile boolean inputLive;
    private volatile boolean clipboardFilesReadLive;
    private volatile boolean clipboardFilesWriteLive;
    private boolean negotiationInFlight;
    private boolean channelBeginInFlight;
    @Nullable private String channelBeginService;
    private long channelBeginSeq;
    private long activeChannelBeginToken;
    @Nullable private byte[] clipboardImageBuffer;
    private boolean capabilitySecurityKey;
    private boolean capabilityWheelInput;
    private boolean capabilityPenInput;
    private boolean capabilityClipboardImage;
    private boolean capabilityFilesDownload;
    private boolean capabilityFileCancel;
    private boolean capabilityMultiApp;
    private boolean capabilityMicrophone;
    private boolean capabilityDesktopPresentation;
    private boolean capabilityWindowEnd;
    private boolean capabilityTabletGranted;

    /** Uses {@code nightjar_core}'s JNI work-session exports. */
    public JniWorkSessionBridge(@NonNull HostEndpoint endpoint, boolean workspacesOffered) {
        this(endpoint, workspacesOffered, NIGHTJAR, System::nanoTime);
    }

    /** Test/preview constructor with an injectable native boundary. */
    public JniWorkSessionBridge(@NonNull HostEndpoint endpoint, boolean workspacesOffered,
                                @NonNull NativeBridge nativeBridge) {
        this(endpoint, workspacesOffered, nativeBridge, System::nanoTime);
    }

    /** Test/preview constructor with an injectable native boundary and monotonic clock. */
    JniWorkSessionBridge(@NonNull HostEndpoint endpoint, boolean workspacesOffered,
                         @NonNull NativeBridge nativeBridge, @NonNull LongSupplier nanoClock) {
        if (endpoint == null) throw new IllegalArgumentException("endpoint");
        if (nativeBridge == null) throw new IllegalArgumentException("nativeBridge");
        if (nanoClock == null) throw new IllegalArgumentException("nanoClock");
        this.endpoint = endpoint;
        this.workspacesOffered = workspacesOffered;
        this.nativeBridge = nativeBridge;
        this.nanoClock = nanoClock;
    }

    /** True when the host's caps offer {@code workstation.control.v1} and {@code nightjar_core} is loaded. */
    public static boolean isAvailable(@Nullable HostCapabilities caps) {
        return caps != null && caps.has(HostCapabilities.Feature.WORKSTATION_CONTROL)
                && NightjarJni.isAvailable();
    }

    /** Observes workspace panel handle transitions reported by open, poll and surface snapshots. */
    public void setWorkspaceListener(@Nullable WorkspaceListener listener) {
        workspaceListener = listener;
        long current = workspaceHandle;
        if (listener != null && current != 0) listener.onWorkspaceHandleChanged(current);
    }

    /** The native session handle, or 0 when detached. */
    public long sessionHandle() {
        return handle;
    }

    /** The native workspace panel handle for this session, or 0 when none is registered. */
    public long workspaceHandle() {
        return workspaceHandle;
    }

    @Override
    public boolean attach(@NonNull NativeWorkstation.AttachmentTicket ticket,
                          @NonNull byte[] hostCertDer) {
        if (ticket == null || ticket.token == null || ticket.token.isEmpty()) return false;
        if (ticket.workAlpn != null && !NativeWorkstation.WORK_ALPN.equals(ticket.workAlpn)) {
            return false;
        }
        if (ticket.workPort <= 0) return false;
        if (endpoint.address == null || endpoint.serverCertificatePem == null
                || endpoint.clientCertificateDer == null
                || endpoint.clientPrivateKeyPkcs8 == null) {
            return false;
        }
        long retained;
        synchronized (lock) {
            retained = handle;
        }
        if (retained > 0) {
            long notify = -1;
            String reply;
            try {
                reply = nativeBridge.reconnectWithBinding(retained, ticket.workPort,
                        ticket.token, ticket.generation,
                        ticket.role == null ? "control" : ticket.role,
                        ticket.scope == null ? "1" : ticket.scope,
                        nativeResumeBinding(ticket));
            } catch (LinkageError | RuntimeException unavailable) {
                reply = null;
            }
            Json.Obj reattached = okObject(parse(reply));
            if (reattached != null) {
                try {
                    long workspace = reattached.optLong("workspace_handle", 0L);
                    synchronized (lock) {
                        if (handle != retained) return false;
                        connected = true;
                        clearSurfacesLocked();
                        lastEvent = null;
                        lastService = null;
                        lastKeyframeRequested = false;
                        videoLive = false;
                        videoWorkspace = false;
                        inputLive = false;
                        clipboardFilesReadLive = false;
                        clipboardFilesWriteLive = false;
                        negotiationInFlight = false;
                        channelBeginInFlight = false;
                        channelBeginService = null;
                        activeChannelBeginToken = 0L;
                        channelBeginSeq++;
                        if (workspace != workspaceHandle) {
                            workspaceHandle = workspace;
                            notify = workspace;
                        }
                    }
                    applyCapabilities(retained);
                    if (notify >= 0) notifyWorkspace(notify);
                    return true;
                } catch (Json.SyntaxException ignored) {
                    // Fall through to a fresh open when the retained session cannot reconnect.
                }
            }
            // Closed while it reconnected: the user left, so open nothing in its place.
            synchronized (lock) {
                if (handle != retained) return false;
            }
        }
        String reply;
        try {
            reply = nativeBridge.openWithBinding(endpoint.address, endpoint.httpPort,
                    endpoint.httpsPort, ticket.workPort, endpoint.serverCertificatePem,
                    endpoint.uniqueId == null ? "" : endpoint.uniqueId,
                    endpoint.clientCertificateDer, endpoint.clientPrivateKeyPkcs8,
                    ticket.token, ticket.generation,
                    ticket.role == null ? "control" : ticket.role,
                    ticket.scope == null ? "1" : ticket.scope, workspacesOffered,
                    nativeResumeBinding(ticket));
        } catch (LinkageError | RuntimeException unavailable) {
            return false;
        }
        Json.Obj opened = okObject(parse(reply));
        if (opened == null) return false;
        long newHandle;
        long newWorkspace;
        try {
            newHandle = opened.getLong("handle");
            newWorkspace = opened.optLong("workspace_handle", 0L);
        } catch (Json.SyntaxException invalid) {
            return false;
        }
        if (newHandle <= 0) return false;
        long notify = -1;
        synchronized (lock) {
            if (this.handle != 0) closeLocked(CLOSE_DISCONNECT);
            this.handle = newHandle;
            connected = true;
            clearSurfacesLocked();
            lastEvent = null;
            lastService = null;
            lastKeyframeRequested = false;
            videoLive = false;
            videoWorkspace = false;
            inputLive = false;
            clipboardFilesReadLive = false;
            clipboardFilesWriteLive = false;
            negotiationInFlight = false;
            channelBeginInFlight = false;
            channelBeginService = null;
            activeChannelBeginToken = 0L;
            channelBeginSeq++;
            if (newWorkspace != workspaceHandle) {
                workspaceHandle = newWorkspace;
                notify = newWorkspace;
            }
        }
        applyCapabilities(newHandle);
        if (notify >= 0) notifyWorkspace(notify);
        return true;
    }

    /**
     * A bare token lacks the generation, role, scope and Work TLS port carried by the host's
     * ticket, so it cannot open a native session; the controller always passes the full ticket.
     */
    @Override
    public boolean attach(@NonNull String ticket, @NonNull byte[] hostCertDer) {
        return false;
    }

    @Override
    public void detach() {
        boolean notify = false;
        synchronized (lock) {
            if (handle != 0) closeLocked(CLOSE_DISCONNECT);
            connected = false;
            clearSurfacesLocked();
            lastEvent = null;
            lastService = null;
            lastKeyframeRequested = false;
            videoLive = false;
            videoWorkspace = false;
            inputLive = false;
            clipboardFilesReadLive = false;
            clipboardFilesWriteLive = false;
            negotiationInFlight = false;
            channelBeginInFlight = false;
            channelBeginService = null;
            activeChannelBeginToken = 0L;
            channelBeginSeq++;
            if (clipboardImageBuffer != null) {
                Arrays.fill(clipboardImageBuffer, (byte) 0);
                clipboardImageBuffer = null;
            }
            if (workspaceHandle != 0) {
                workspaceHandle = 0;
                notify = true;
            }
        }
        if (notify) notifyWorkspace(0);
    }

    @NonNull
    @Override
    public List<Surface> pollSurfaces() {
        long current = currentHandle();
        if (current == 0) return Collections.emptyList();
        long notify = -1;
        boolean lost = false;
        long observedBeginToken;
        synchronized (lock) {
            observedBeginToken = channelBeginInFlight ? activeChannelBeginToken : 0L;
        }
        try {
            Json.Obj poll = okObject(parse(nativeBridge.poll(current)));
            if (poll != null) {
                String pollEvent = poll.optString("event", "none");
                String pollService = poll.has("service") && !poll.isNull("service")
                        ? poll.optString("service", "") : null;
                lastEvent = pollEvent;
                lastService = pollService;
                lastKeyframeRequested = poll.optBoolean("request_keyframe", false);
                readPictureState(poll);
                Boolean negotiationPending = poll.has("negotiation_pending")
                        && !poll.isNull("negotiation_pending")
                        ? Boolean.valueOf(poll.optBoolean("negotiation_pending", false))
                        : null;
                updateNegotiationStateFromEvent(current, pollEvent, pollService,
                        observedBeginToken, poll.has("video_workspace"),
                        poll.optBoolean("video_workspace", false), negotiationPending);
                if ("connection_lost".equals(pollEvent)) {
                    synchronized (lock) {
                        if (handle == current) {
                            // Keep the native handle alive so resumable files can reattach.
                            connected = false;
                            clearSurfacesLocked();
                            videoLive = false;
                            videoWorkspace = false;
                            inputLive = false;
                            clipboardFilesReadLive = false;
                            clipboardFilesWriteLive = false;
                            negotiationInFlight = false;
                            channelBeginInFlight = false;
                            channelBeginService = null;
                            activeChannelBeginToken = 0L;
                            channelBeginSeq++;
                            if (workspaceHandle != 0) {
                                workspaceHandle = 0;
                                notify = 0;
                            }
                        }
                    }
                    lost = true;
                } else if (poll.has("workspace_handle")) {
                    long nextWorkspace = poll.optLong("workspace_handle", workspaceHandle);
                    synchronized (lock) {
                        if (handle == current && nextWorkspace != workspaceHandle) {
                            lastSurfaceReply = null;
                            workspaceHandle = nextWorkspace;
                            notify = nextWorkspace;
                        }
                    }
                }
            }
        } catch (LinkageError | RuntimeException pollFailed) {
            // A missing tick or crashed poll must not tear down a live session; the surfaces
            // read below still reports whether the handle is closed.
            lastEvent = null;
            lastService = null;
        }
        if (lost) {
            if (notify >= 0) notifyWorkspace(notify);
            return Collections.emptyList();
        }
        if (notify >= 0) notifyWorkspace(notify);
        String reply;
        try {
            reply = nativeBridge.surfaces(current);
        } catch (LinkageError | RuntimeException unavailable) {
            return cachedSurfaces();
        }
        // Compare the entire projection, including focus, incarnations, consent and
        // presentation. Geometry revision alone cannot identify those transitions.
        synchronized (lock) {
            if (handle != current || !connected) return Collections.emptyList();
            if (reply != null && reply.equals(lastSurfaceReply)) return surfaces;
        }
        Json.Obj snapshot = okObject(parse(reply));
        if (snapshot == null) {
            // The native slab only refuses surfaces for an unknown or closed handle.
            long notifyGone = -1;
            synchronized (lock) {
                if (handle == current) {
                    handle = 0;
                    connected = false;
                    clearSurfacesLocked();
                    if (workspaceHandle != 0) {
                        workspaceHandle = 0;
                        notifyGone = 0;
                    }
                }
            }
            if (notifyGone >= 0) notifyWorkspace(notifyGone);
            return Collections.emptyList();
        }
        applySnapshot(current, snapshot, reply);
        return cachedSurfaces();
    }

    @Override
    public void sendKey(int action, int androidKeyCode, int hidCode, int metaState,
                        long eventTimeMs) {
        if (action != INPUT_DOWN && action != INPUT_UP) return;
        int page = (hidCode >>> 16) & 0xFF;
        int usage = hidCode & 0xFF;
        if (usage == 0 || (page != 0 && page != 0x07)) return;
        long current = currentHandle();
        if (current == 0) return;
        try {
            if (!nativeBridge.sendKey(current, usage, action == INPUT_DOWN)) {
                logInputRefused("key");
            }
        } catch (LinkageError | RuntimeException unavailable) {
            // Input is best-effort and never crashes the UI thread.
        }
    }

    @Override
    public void sendPointer(int action, int surfaceId, float x, float y, int buttons,
                            float pressure) {
        sendPointerEvent(action, Integer.toUnsignedLong(surfaceId), 0L, x, y, buttons, false);
    }

    @Override
    public void sendPointer(int action, long surfaceId, long incarnation, float x, float y,
                            int buttons, float pressure) {
        sendPointerEvent(action, surfaceId, incarnation, x, y, buttons, false);
    }

    @Override
    public void sendStylus(int action, int surfaceId, float x, float y, float pressure,
                           float tiltRadians, float orientationRadians, int buttons,
                           boolean eraser) {
        sendPointerEvent(action, Integer.toUnsignedLong(surfaceId), 0L, x, y, buttons, eraser);
    }

    @Override
    public void sendStylus(int action, long surfaceId, long incarnation, float x, float y,
                           float pressure, float tiltRadians, float orientationRadians,
                           int buttons, boolean eraser) {
        sendPointerEvent(action, surfaceId, incarnation, x, y, buttons, eraser);
    }

    @Override
    public void releaseInput() {
        long current = currentHandle();
        if (current == 0) return;
        synchronized (lock) {
            if (handle == current) {
                lastSurfaceReply = null;
                inputLive = false;
                clipboardFilesReadLive = false;
                clipboardFilesWriteLive = false;
            }
        }
        try {
            nativeBridge.releaseInput(current);
        } catch (LinkageError | RuntimeException unavailable) {
            // Releasing input is best-effort; detach also releases on the native side.
        }
    }

    @Override
    public void setCapabilities(boolean securityKey, boolean wheelInput, boolean penInput,
                                boolean clipboardImage, boolean filesDownload, boolean fileCancel, boolean multiApp,
                                boolean microphone, boolean desktopPresentation,
                                boolean windowEnd, boolean tabletGranted) {
        synchronized (lock) {
            capabilitySecurityKey = securityKey;
            capabilityWheelInput = wheelInput;
            capabilityPenInput = penInput;
            capabilityClipboardImage = clipboardImage;
            capabilityFilesDownload = filesDownload;
            capabilityFileCancel = fileCancel;
            capabilityMultiApp = multiApp;
            capabilityMicrophone = microphone;
            capabilityDesktopPresentation = desktopPresentation;
            capabilityWindowEnd = windowEnd;
            capabilityTabletGranted = tabletGranted;
        }
        long retained;
        synchronized (lock) {
            retained = handle;
        }
        if (retained > 0) applyCapabilities(retained);
    }

    private void applyCapabilities(long target) {
        boolean securityKey;
        boolean wheelInput;
        boolean penInput;
        boolean clipboardImage;
        boolean filesDownload;
        boolean fileCancel;
        boolean multiApp;
        boolean microphone;
        boolean desktopPresentation;
        boolean windowEnd;
        boolean tabletGranted;
        synchronized (lock) {
            securityKey = capabilitySecurityKey;
            wheelInput = capabilityWheelInput;
            penInput = capabilityPenInput;
            clipboardImage = capabilityClipboardImage;
            filesDownload = capabilityFilesDownload;
            fileCancel = capabilityFileCancel;
            multiApp = capabilityMultiApp;
            microphone = capabilityMicrophone;
            desktopPresentation = capabilityDesktopPresentation;
            windowEnd = capabilityWindowEnd;
            tabletGranted = capabilityTabletGranted;
        }
        try {
            nativeBridge.setCapabilities(target, securityKey, wheelInput, penInput,
                    clipboardImage, filesDownload, fileCancel, multiApp, microphone, desktopPresentation,
                    windowEnd, tabletGranted);
        } catch (LinkageError | RuntimeException unavailable) {
            // Capability sync is best-effort; the host still enforces its own limits.
        }
    }

    @Override
    public boolean supportsReconnect() {
        return true;
    }

    private static String nativeResumeBinding(@NonNull NativeWorkstation.AttachmentTicket ticket) {
        if (!ticket.resumeBindingPresent) return null;
        String binding = ticket.resumeBinding;
        // A present but non-string field is malformed; pass a shape-invalid marker so the native
        // continuity check fails closed instead of treating it as an omitted legacy field.
        return binding == null ? "invalid" : binding;
    }

    @Override
    public boolean applyConfirmedPresentationSwitch(
            @NonNull NativeWorkstation.AttachmentTicket previousTicket,
            @NonNull NativeWorkstation.AttachmentTicket ticket) {
        if (!WorkHostState.validPresentationTicketTransition(previousTicket, ticket)) {
            return false;
        }
        long current;
        synchronized (lock) {
            current = handle;
            if (current == 0 || !connected) return false;
        }
        String reply;
        try {
            reply = nativeBridge.applyPresentationSwitch(current, ticket.token,
                    ticket.generation, ticket.role, ticket.scope, nativeResumeBinding(ticket));
        } catch (LinkageError | RuntimeException unavailable) {
            return false;
        }
        Json.Obj updated = okObject(parse(reply));
        if (updated == null) return false;
        // The exact matched transition is already validated above; reject a malformed native
        // snapshot rather than silently reporting success for a stale handle.
        try {
            if (updated.optLong("generation", 0L) != ticket.generation
                    || !"control".equals(updated.optString("role", ""))
                    || !"attached".equals(updated.optString("phase", ""))) {
                return false;
            }
        } catch (RuntimeException malformed) {
            return false;
        }
        return true;
    }

    @Override
    public boolean suspendForResume() {
        long current;
        synchronized (lock) {
            current = handle;
            if (current == 0 || !connected) return false;
        }
        Json.Obj reply;
        try {
            reply = okObject(parse(nativeBridge.suspend(current)));
        } catch (LinkageError | RuntimeException unavailable) {
            return false;
        }
        if (reply == null) return false;
        long notify = -1;
        synchronized (lock) {
            if (handle != current || !connected) return false;
            connected = false;
            clearSurfacesLocked();
            lastEvent = null;
            lastService = null;
            lastKeyframeRequested = false;
            videoLive = false;
            videoWorkspace = false;
            inputLive = false;
            clipboardFilesReadLive = false;
            clipboardFilesWriteLive = false;
            negotiationInFlight = false;
            channelBeginInFlight = false;
            channelBeginService = null;
            activeChannelBeginToken = 0L;
            channelBeginSeq++;
            if (workspaceHandle != 0) {
                workspaceHandle = 0;
                notify = 0;
            }
        }
        if (notify >= 0) notifyWorkspace(notify);
        return true;
    }

    @Override
    public void sendWheel(int surfaceId, int x, int y, int dx, int dy) {
        sendWheel(Integer.toUnsignedLong(surfaceId), 0L, x, y, dx, dy);
    }

    @Override
    public void sendWheel(long surfaceId, long incarnation, int x, int y, int dx, int dy) {
        if (dx == 0 && dy == 0) return;
        long current = currentHandle();
        if (current == 0) return;
        long windowId;
        long resolvedInc;
        synchronized (lock) {
            if (!connected || handle != current) return;
            Surface target = resolveSurfaceLocked(surfaceId, incarnation);
            if (target == null) return;
            if (target.width <= 0 || target.height <= 0) return;
            if (x < 0 || y < 0 || x >= target.width || y >= target.height) return;
            Long known = incarnations.get(target.surfaceId);
            if (known == null || known.longValue() == 0L) return;
            if (incarnation != 0L && known.longValue() != incarnation) return;
            windowId = target.surfaceId;
            resolvedInc = known.longValue();
        }
        try {
            if (!nativeBridge.sendWheel(current, windowId, resolvedInc, x, y, dx, dy)) {
                logInputRefused("wheel");
            }
        } catch (LinkageError | RuntimeException unavailable) {
            // Wheel input is best-effort and never crashes the UI thread.
        }
    }

    @Override
    public void sendPen(int action, int surfaceId, float x, float y, float pressure,
                        int tiltX, int tiltY, int buttons, int flags) {
        sendPen(action, Integer.toUnsignedLong(surfaceId), 0L, x, y, pressure, tiltX, tiltY,
                buttons, flags);
    }

    @Override
    public void sendPen(int action, long surfaceId, long incarnation, float x, float y,
                        float pressure, int tiltX, int tiltY, int buttons, int flags) {
        long current = currentHandle();
        if (current == 0) return;
        long windowId;
        long resolvedInc;
        int px;
        int py;
        synchronized (lock) {
            if (!connected || handle != current) return;
            // As with a tap, see sendPointerEvent.
            Surface target = resolveSurfaceLocked(surfaceId, 0L);
            if (target == null || target.width <= 0 || target.height <= 0) return;
            Long known = incarnations.get(target.surfaceId);
            if (known == null || known.longValue() == 0L) return;
            windowId = target.surfaceId;
            resolvedInc = incarnation != 0L ? incarnation : known.longValue();
            px = Math.max(0, Math.min(target.width - 1, Math.round(x)));
            py = Math.max(0, Math.min(target.height - 1, Math.round(y)));
        }
        int p = Math.max(0, Math.min(1024, Math.round(pressure * 1024f)));
        int tx = Math.max(-90, Math.min(90, tiltX));
        int ty = Math.max(-90, Math.min(90, tiltY));
        try {
            if (!nativeBridge.sendPen(current, windowId, resolvedInc, px, py, p, tx, ty,
                    buttons & 0xFF, flags & 0xFF)) {
                logInputRefused("pen");
            }
        } catch (LinkageError | RuntimeException unavailable) {
            // Pen input is best-effort and never crashes the UI thread.
        }
    }

    @Override
    public void releasePen() {
        long current = currentHandle();
        if (current == 0) return;
        try {
            nativeBridge.releasePen(current);
        } catch (LinkageError | RuntimeException unavailable) {
        }
    }

    @Override
    @Nullable
    public ClipboardImage pollClipboardImage() {
        long current = currentHandle();
        if (current == 0) return null;
        boolean attemptedDrain = false;
        int wipeLength = 0;
        try {
            Json.Obj peekRoot = parse(nativeBridge.pollClipboardImage(current));
            if (peekRoot == null || !peekRoot.has("ok")) return null;
            Json.Obj meta = peekRoot.optObject("ok");
            if (meta == null) return null;
            int width = meta.optInt("width", 0);
            int height = meta.optInt("height", 0);
            int length = meta.optInt("length", 0);
            long revision = meta.getUnsignedLong("revision");
            if (width <= 0 || height <= 0 || length <= 0 || length > 32 * 1024 * 1024
                    || revision == 0) return null;
            if ((long) width * height * 4L != length) return null;
            if (clipboardImageBuffer == null || clipboardImageBuffer.length < length) {
                clipboardImageBuffer = new byte[length];
            }
            attemptedDrain = true;
            wipeLength = length;
            Json.Obj drainRoot = parse(nativeBridge.drainClipboardImage(current,
                    clipboardImageBuffer));
            if (drainRoot == null || !drainRoot.has("ok")) return null;
            Json.Obj drained = drainRoot.optObject("ok");
            if (drained == null) return null;
            int got = drained.optInt("length", 0);
            if (got != length) return null;
            byte[] copy = Arrays.copyOf(clipboardImageBuffer, length);
            return new ClipboardImage(revision, width, height, copy);
        } catch (LinkageError | RuntimeException unavailable) {
            return null;
        } finally {
            if (attemptedDrain && clipboardImageBuffer != null) {
                Arrays.fill(clipboardImageBuffer, 0,
                        Math.min(wipeLength, clipboardImageBuffer.length), (byte) 0);
            }
        }
    }

    @Override
    @Nullable
    public ClipboardFileOffer pollClipboardFileOffer() {
        long current = currentHandle();
        if (current == 0) return null;
        try {
            Json.Obj reply = parse(nativeBridge.pollClipboardFileOffer(current));
            if (reply == null || !reply.has("ok")) return null;
            Json.Obj offer = reply.optObject("ok");
            if (offer == null) return null;
            long revision = offer.getUnsignedLong("revision");
            Json.Arr arr = offer.optArray("entries");
            if (revision == 0 || arr == null || arr.length() == 0) return null;
            List<ClipboardFileEntry> entries = new ArrayList<>(arr.length());
            for (int i = 0; i < arr.length(); i++) {
                Json.Obj item = arr.optObject(i);
                if (item == null) continue;
                long share = item.getUnsignedLong("share");
                long source = item.getUnsignedLong("source");
                long version = item.getUnsignedLong("version");
                long size = item.optLong("size", 0L);
                String sha256 = item.optString("sha256", "");
                String name = item.optString("name", "");
                if (share == 0 || source == 0 || version == 0 || size < 0
                        || sha256.length() != 64 || name.isEmpty()) continue;
                entries.add(new ClipboardFileEntry(share, source, version, size, sha256, name));
            }
            return entries.isEmpty() ? null : new ClipboardFileOffer(revision, entries);
        } catch (LinkageError | RuntimeException unavailable) {
            return null;
        }
    }

    @Override
    public boolean copyClipboardFiles(@NonNull List<ClipboardFileEntry> entries) {
        if (entries == null || entries.isEmpty()) return false;
        long current = currentHandle();
        if (current == 0) return false;
        Json.Arr arr = Json.arr();
        for (ClipboardFileEntry entry : entries) {
            if (entry == null || entry.share == 0 || entry.source == 0 || entry.version == 0
                    || entry.size < 0 || entry.sha256.length() != 64 || entry.name.isEmpty()) {
                return false;
            }
            arr.add(Json.obj()
                    .put("share", unsigned(entry.share))
                    .put("source", unsigned(entry.source))
                    .put("version", unsigned(entry.version))
                    .put("size", entry.size)
                    .put("sha256", entry.sha256)
                    .put("name", entry.name));
        }
        try {
            Json.Obj reply = parse(nativeBridge.copyClipboardFiles(current, arr.toString()));
            return isOk(reply);
        } catch (LinkageError | RuntimeException unavailable) {
            return false;
        }
    }

    @Override
    public boolean beginClipboardFile(long transferId, @NonNull String direction, long share,
                                      long source, long version, long destination, long size,
                                      @NonNull String sha256, @NonNull String stagingPath,
                                      @NonNull String name) {
        if (transferId == 0 || direction == null || sha256 == null || stagingPath == null
                || name == null || size < 0) return false;
        long current = currentHandle();
        if (current == 0) return false;
        try {
            Json.Obj reply = parse(nativeBridge.beginClipboardFile(current, transferId,
                    direction, share, source, version, destination, size, sha256,
                    stagingPath, name));
            Json.Obj snapshot = okObject(reply);
            if (snapshot != null) applySnapshot(current, snapshot);
            return isOk(reply);
        } catch (LinkageError | RuntimeException unavailable) {
            return false;
        }
    }

    @Override
    public boolean prepareClipboardUpload(long transferId, long share, long source, long version,
                                          long destination, long size, @NonNull String sha256,
                                          @NonNull String stagingPath, @NonNull String name) {
        if (transferId == 0 || sha256 == null || stagingPath == null || name == null
                || size < 0) return false;
        long current = currentHandle();
        if (current == 0) return false;
        try {
            Json.Obj reply = parse(nativeBridge.prepareClipboardUpload(current, transferId,
                    share, source, version, destination, size, sha256, stagingPath, name));
            Json.Obj snapshot = okObject(reply);
            if (snapshot != null) applySnapshot(current, snapshot);
            return isOk(reply);
        } catch (LinkageError | RuntimeException unavailable) {
            return false;
        }
    }

    @Override
    public boolean copyClipboardImage(int width, int height, @NonNull byte[] rgba) {
        if (rgba == null || width <= 0 || height <= 0
                || (long) width * height * 4L != rgba.length) return false;
        long current = currentHandle();
        if (current == 0) return false;
        try {
            Json.Obj reply = parse(nativeBridge.copyClipboardImage(current, width, height, rgba));
            return isOk(reply);
        } catch (LinkageError | RuntimeException unavailable) {
            return false;
        }
    }

    @Override
    public boolean sendMicrophonePcm(@NonNull short[] pcm) {
        if (pcm == null || pcm.length == 0) return false;
        long current = currentHandle();
        if (current == 0) return false;
        try {
            Json.Obj reply = parse(nativeBridge.sendMicrophonePcm(current, pcm, pcm.length));
            return isOk(reply);
        } catch (LinkageError | RuntimeException unavailable) {
            return false;
        }
    }

    @Override
    public boolean beginDirectFile(long transferId, @NonNull String direction, long share,
                                   long source, long version, long destination, long size,
                                   @NonNull String sha256, long policyRevision,
                                   @NonNull String stagingPath, @NonNull String name) {
        if (transferId == 0 || direction == null || sha256 == null || stagingPath == null
                || name == null || size < 0) return false;
        long current = currentHandle();
        if (current == 0) return false;
        try {
            Json.Obj reply = parse(nativeBridge.beginDirectFile(current, transferId,
                    direction, share, source, version, destination, size, sha256,
                    policyRevision, stagingPath, name));
            Json.Obj snapshot = okObject(reply);
            if (snapshot != null) applySnapshot(current, snapshot);
            return isOk(reply);
        } catch (LinkageError | RuntimeException unavailable) {
            return false;
        }
    }

    @Override
    public boolean beginResumeFile(long transferId) {
        if (transferId == 0) return false;
        long current = currentHandle();
        if (current == 0) return false;
        try {
            Json.Obj reply = parse(nativeBridge.beginResumeFile(current, transferId));
            Json.Obj snapshot = okObject(reply);
            if (snapshot != null) applySnapshot(current, snapshot);
            return isOk(reply);
        } catch (LinkageError | RuntimeException unavailable) {
            return false;
        }
    }

    @Override
    public boolean cancelFile(long transferId) {
        if (transferId == 0) return false;
        long retained;
        synchronized (lock) {
            retained = handle;
        }
        if (retained == 0) return false;
        try {
            Json.Obj reply = parse(nativeBridge.cancelFile(retained, transferId));
            if (!isOk(reply)) return false;
            Json.Obj snapshot = okObject(reply);
            if (snapshot != null) {
                if (snapshot.has("channels_live") && !snapshot.optBoolean("channels_live", true)) {
                    long notify = -1;
                    synchronized (lock) {
                        if (handle == retained) {
                            connected = false;
                            clearSurfacesLocked();
                            videoLive = false;
                            videoWorkspace = false;
                            inputLive = false;
                            clipboardFilesReadLive = false;
                            clipboardFilesWriteLive = false;
                            negotiationInFlight = false;
                            channelBeginInFlight = false;
                            channelBeginService = null;
                            activeChannelBeginToken = 0L;
                            channelBeginSeq++;
                            if (workspaceHandle != 0) {
                                workspaceHandle = 0;
                                notify = 0;
                            }
                        }
                    }
                    if (notify >= 0) notifyWorkspace(notify);
                } else {
                    applySnapshot(retained, snapshot);
                }
            }
            return true;
        } catch (LinkageError | RuntimeException unavailable) {
            return false;
        }
    }

    @Override
    public int takeCommittedDownloadFd(long transferId) {
        if (transferId == 0) return -1;
        long retained;
        synchronized (lock) {
            retained = handle;
        }
        if (retained == 0) return -1;
        try {
            return nativeBridge.takeDownloadFd(retained, transferId);
        } catch (LinkageError | RuntimeException unavailable) {
            return -1;
        }
    }

    @Override
    public boolean requiresCommittedDownloadFd() {
        return true;
    }

    @Override
    @Nullable
    public FileEvent pollFileEvent() {
        long retained;
        synchronized (lock) {
            retained = handle;
        }
        if (retained == 0) return null;
        try {
            Json.Obj reply = parse(nativeBridge.pollFileEvent(retained));
            if (reply == null || !reply.has("ok")) return null;
            Json.Obj item = reply.optObject("ok");
            if (item == null) return null;
            long id = item.getUnsignedLong("id");
            if (id == 0) return null;
            return new FileEvent(id, item.optString("name", ""),
                    item.optString("direction", "download"),
                    item.optString("state", "negotiating"),
                    item.optLong("bytes_done", 0L), item.optLong("total_bytes", 0L),
                    item.has("message") && !item.isNull("message")
                            ? item.optString("message", null) : null);
        } catch (LinkageError | RuntimeException unavailable) {
            return null;
        }
    }

    @Override
    public void setPresentationMode(@NonNull PresentationMode mode) {
        synchronized (lock) {
            presentationMode = mode == null ? PresentationMode.WINDOW : mode;
        }
    }

    /** Current local presentation mode projection (authoritative scope comes from host tickets). */
    @NonNull
    public PresentationMode presentationMode() {
        synchronized (lock) {
            return presentationMode;
        }
    }

    @Override
    public boolean isConnected() {
        return connected && handle != 0;
    }

    /** Applies a host {@code SurfaceSnapshot} JSON update to the native controller. */
    public boolean applySnapshotJson(@NonNull String snapshotJson) {
        long current = currentHandle();
        if (current == 0) return false;
        try {
            Json.Obj snapshot = okObject(parse(nativeBridge.applySnapshot(current, snapshotJson)));
            if (snapshot == null) return false;
            applySnapshot(current, snapshot);
            return true;
        } catch (LinkageError | RuntimeException unavailable) {
            return false;
        }
    }

    /** Routes surface focus through the native controller. */
    @Override
    public boolean focusSurface(long windowId, long incarnation) {
        long current = currentHandle();
        if (current == 0) return false;
        long resolvedInc = incarnation;
        if (resolvedInc == 0) {
            synchronized (lock) {
                Long known = incarnations.get(windowId);
                if (known != null) resolvedInc = known;
            }
        }
        if (windowId == 0 || resolvedInc == 0) return false;
        try {
            Json.Obj snapshot = okObject(
                    parse(nativeBridge.focusSurface(current, windowId, resolvedInc)));
            if (snapshot == null) return false;
            applySnapshot(current, snapshot);
            return true;
        } catch (LinkageError | RuntimeException unavailable) {
            return false;
        }
    }

    @Override
    public boolean confirmVideoPresented(long surfaceId, long incarnation, long revision) {
        if (surfaceId == 0 || incarnation == 0 || revision == 0) return false;
        return controlChannel(Json.obj()
                .put("op", "confirm_video_presented")
                .put("window", unsigned(surfaceId))
                .put("incarnation", unsigned(incarnation))
                .put("revision", unsigned(revision))
                .toString());
    }

    @Override
    public boolean videoSurfaceBlanked(long surfaceId, long incarnation) {
        Json.Obj cmd = Json.obj().put("op", "video_surface_blanked");
        if (surfaceId != 0 && incarnation != 0) {
            cmd.put("window", unsigned(surfaceId)).put("incarnation", unsigned(incarnation));
        }
        return controlChannel(cmd.toString());
    }

    @Override
    public boolean beginInput(long surfaceId, long incarnation) {
        long resolvedInc = incarnation;
        if (resolvedInc == 0) {
            synchronized (lock) {
                Long known = incarnations.get(surfaceId);
                if (known != null) resolvedInc = known;
            }
        }
        if (surfaceId == 0 || resolvedInc == 0) return false;
        return controlChannel(Json.obj()
                .put("op", "begin_input")
                .put("window", unsigned(surfaceId))
                .put("incarnation", unsigned(resolvedInc))
                .toString());
    }

    @Override
    @Nullable
    public String pollTransportEvent() {
        long current = currentHandle();
        if (current == 0) return null;
        long notify = -1;
        String event = null;
        long observedBeginToken;
        synchronized (lock) {
            observedBeginToken = channelBeginInFlight ? activeChannelBeginToken : 0L;
        }
        try {
            Json.Obj poll = okObject(parse(nativeBridge.poll(current)));
            if (poll != null) {
                event = poll.optString("event", "none");
                String pollService = poll.has("service") && !poll.isNull("service")
                        ? poll.optString("service", "") : null;
                lastEvent = event;
                lastService = pollService;
                lastKeyframeRequested = poll.optBoolean("request_keyframe", false);
                readPictureState(poll);
                Boolean negotiationPending = poll.has("negotiation_pending")
                        ? Boolean.valueOf(poll.optBoolean("negotiation_pending", false)) : null;
                updateNegotiationStateFromEvent(current, event, pollService,
                        observedBeginToken, poll.has("video_workspace"),
                        poll.optBoolean("video_workspace", false), negotiationPending);
                if ("connection_lost".equals(event)) {
                    synchronized (lock) {
                        if (handle == current) {
                            connected = false;
                            clearSurfacesLocked();
                            videoLive = false;
                            videoWorkspace = false;
                            inputLive = false;
                            clipboardFilesReadLive = false;
                            clipboardFilesWriteLive = false;
                            negotiationInFlight = false;
                            channelBeginInFlight = false;
                            channelBeginService = null;
                            activeChannelBeginToken = 0L;
                            channelBeginSeq++;
                            if (workspaceHandle != 0) {
                                workspaceHandle = 0;
                                notify = 0;
                            }
                        }
                    }
                } else if (poll.has("workspace_handle")) {
                    long nextWorkspace = poll.optLong("workspace_handle", workspaceHandle);
                    synchronized (lock) {
                        if (handle == current && nextWorkspace != workspaceHandle) {
                            lastSurfaceReply = null;
                            workspaceHandle = nextWorkspace;
                            notify = nextWorkspace;
                        }
                    }
                }
            }
        } catch (LinkageError | RuntimeException pollFailed) {
            lastEvent = null;
            lastService = null;
            return null;
        }
        if (notify >= 0) notifyWorkspace(notify);
        return event;
    }

    @Override
    public boolean lastRequestKeyframe() {
        return lastKeyframeRequested;
    }

    @Override
    public boolean takeWindowFailing() {
        return windowFailing.getAndSet(false);
    }

    @Override
    public boolean isNoWindowOpen() {
        return connected && noWindowOpen;
    }

    @Override
    public int openWindows() {
        return connected ? openWindows : 0;
    }

    @Override
    public int windowShown() {
        return connected ? windowShown : 0;
    }

    @Override
    @Nullable
    public String noPicture() {
        return connected ? noPicture : null;
    }

    @Override
    public boolean isInputHeldBack() {
        return inputHeldBack;
    }

    @Override
    public boolean chooseWindow() {
        if (!WorkSessionBridge.super.chooseWindow()) return false;
        inputHeldBack = false;
        return true;
    }

    @Override
    @Nullable
    public String typingNote() {
        return connected ? typingNote : null;
    }

    @Override public long lastPresentationRequest() {
        return lastPresentationRequest;
    }

    private void readPictureState(@NonNull Json.Obj poll) {
        lastPresentationRequest = poll.optLong("presentation_request", 0L);
        if (poll.optBoolean("window_failing", false)) windowFailing.set(true);
        noWindowOpen = poll.optBoolean("no_window", false);
        openWindows = poll.optInt("windows", 0);
        windowShown = poll.optInt("window_shown", 0);
        noPicture = poll.isNull("no_picture") ? null : poll.optString("no_picture", "");
        inputHeldBack = poll.optBoolean("input_held_back", false);
        typingNote = poll.isNull("typing_note") ? null : poll.optString("typing_note", "");
        Json.Arr lines = poll.optArray("log");
        for (int i = 0; lines != null && i < lines.length(); i++) {
            Json.Obj line = lines.optObject(i);
            if (line == null) continue;
            if (line.optBoolean("warning", false)) LimeLog.warning(line.optString("line"));
            else LimeLog.info(line.optString("line"));
        }
    }

    @Override
    public boolean isVideoLive() {
        return videoLive;
    }

    @Override
    public boolean usesWorkspaceVideo() {
        return workspaceHandle != 0;
    }

    @Override
    public boolean isVideoWorkspace() {
        return videoLive && videoWorkspace;
    }

    @Override
    public boolean isInputLive() {
        return inputLive;
    }

    @Override
    public boolean isClipboardFilesReadLive() {
        return connected && clipboardFilesReadLive;
    }

    @Override
    public boolean isClipboardFilesWriteLive() {
        return connected && clipboardFilesWriteLive;
    }

    @Override
    public boolean isNegotiationInFlight() {
        synchronized (lock) {
            return negotiationInFlight || channelBeginInFlight;
        }
    }

    private void updateNegotiationStateFromEvent(long sessionHandle,
                                                 @Nullable String event,
                                                 @Nullable String service,
                                                 long observedBeginToken,
                                                 boolean hasVideoWorkspace,
                                                 boolean pollVideoWorkspace,
                                                 @Nullable Boolean negotiationPending) {
        synchronized (lock) {
            if (handle != sessionHandle) return;
            if (negotiationPending != null) negotiationInFlight = negotiationPending;
            if (!"none".equals(event) && !"video".equals(event) && !"received".equals(event)) {
                lastSurfaceReply = null;
            }
            if ("video_bound".equals(event)) {
                videoLive = true;
                if (hasVideoWorkspace) {
                    videoWorkspace = pollVideoWorkspace;
                }
            } else if ("video_retrying".equals(event)) {
                videoWorkspace = false;
            } else if (("stopped".equals(event) || "refused".equals(event))
                    && "video".equals(service)) {
                videoLive = false;
                videoWorkspace = false;
            } else if ("video_waiting".equals(event)) {
                // Input ended before the request. It binds again on a window that still shows.
                inputLive = false;
            }
            if (("stopped".equals(event) || "refused".equals(event))
                    && "clipboard".equals(service)) {
                clipboardFilesReadLive = false;
                clipboardFilesWriteLive = false;
            }
            if ("connection_lost".equals(event)) {
                channelBeginInFlight = false;
                channelBeginService = null;
                activeChannelBeginToken = 0L;
                channelBeginSeq++;
                return;
            }
            if (!channelBeginInFlight || channelBeginService == null) {
                return;
            }
            if (observedBeginToken != 0L && activeChannelBeginToken != observedBeginToken) {
                return;
            }
            if (matchesNegotiationCompletion(event, service, channelBeginService,
                    negotiationPending)) {
                channelBeginInFlight = false;
                channelBeginService = null;
                activeChannelBeginToken = 0L;
            }
        }
    }

    private static boolean matchesNegotiationCompletion(@Nullable String event,
                                                        @Nullable String service,
                                                        @NonNull String expectedService,
                                                        @Nullable Boolean negotiationPending) {
        if ("video".equals(expectedService)) {
            if ("video_bound".equals(event) || "video_waiting".equals(event)) {
                return service == null || "video".equals(service);
            }
            if ("refused".equals(event)) {
                return "video".equals(service);
            }
            if ("stopped".equals(event)) {
                return "video".equals(service)
                        && Boolean.FALSE.equals(negotiationPending);
            }
            if ("channel_error".equals(event)) {
                return service == null || "video".equals(service);
            }
            return false;
        }
        if ("bound".equals(event) || "refused".equals(event)) {
            return expectedService.equals(service);
        }
        if ("stopped".equals(event)) {
            return expectedService.equals(service)
                    && Boolean.FALSE.equals(negotiationPending);
        }
        if ("channel_error".equals(event)) {
            return service == null || expectedService.equals(service);
        }
        return false;
    }

    @Nullable
    private static String beginChannelService(@NonNull String opJson) {
        Json.Obj parsed = parse(opJson);
        if (parsed != null) {
            String op = parsed.optString("op", "");
            if ("begin_video".equals(op)) return "video";
            if ("begin_input".equals(op)) return "input";
            if ("begin_clipboard".equals(op)) return "clipboard";
            if ("begin_webauthn".equals(op)) return "webauthn";
            if ("begin_audio".equals(op)) {
                String dir = parsed.optString("direction", "playback");
                return "microphone".equals(dir) ? "microphone" : "playback";
            }
            return null;
        }
        if (opJson.contains("\"begin_video\"")) return "video";
        if (opJson.contains("\"begin_input\"")) return "input";
        if (opJson.contains("\"begin_clipboard\"")) return "clipboard";
        if (opJson.contains("\"begin_webauthn\"")) return "webauthn";
        if (opJson.contains("\"begin_audio\"")) {
            return opJson.contains("\"microphone\"") ? "microphone" : "playback";
        }
        return null;
    }

    /** Sends one typed channel lifecycle command over the live Work session. */
    @Override
    public boolean controlChannel(@NonNull String opJson) {
        return sendCommand(opJson) == ChannelResult.STARTED;
    }

    @Override public ChannelResult beginPresentationVideo(boolean workspace, long request) {
        return sendCommand("{\"op\":\"begin_video\",\"workspace\":" + workspace
                + ",\"presentation_request\":" + request + "}");
    }

    private ChannelResult sendCommand(@NonNull String opJson) {
        long current = currentHandle();
        if (current == 0) return ChannelResult.FAILED;
        String beginService = beginChannelService(opJson);
        long beginToken = 0L;
        if (beginService != null) {
            synchronized (lock) {
                if (handle != current || !connected) return ChannelResult.FAILED;
                beginToken = ++channelBeginSeq;
                activeChannelBeginToken = beginToken;
                channelBeginService = beginService;
                channelBeginInFlight = true;
            }
        }
        boolean ok = false;
        try {
            Json.Obj reply = parse(nativeBridge.controlChannel(current, opJson));
            if (reply != null && "negotiation_pending".equals(reply.optString("error", ""))) {
                return ChannelResult.BUSY;
            }
            Json.Obj snapshot = okObject(reply);
            if (snapshot == null) return ChannelResult.FAILED;
            applySnapshot(current, snapshot);
            ok = true;
            return ChannelResult.STARTED;
        } catch (LinkageError | RuntimeException unavailable) {
            return ChannelResult.FAILED;
        } finally {
            if (beginService != null && !ok) {
                synchronized (lock) {
                    if (activeChannelBeginToken == beginToken) {
                        channelBeginInFlight = false;
                        channelBeginService = null;
                        activeChannelBeginToken = 0L;
                    }
                }
            }
        }
    }

    @Nullable
    private static String videoCodecName(long codecId) {
        if (codecId == 1L) return "h264";
        if (codecId == 2L) return "hevc";
        if (codecId == 3L) return "av1";
        return null;
    }

    @Override
    @Nullable
    public WorkVideoDecoder.Frame pollVideoFrame() {
        synchronized (mediaLock) {
            return drainVideoLocked();
        }
    }

    @Nullable
    private WorkVideoDecoder.Frame drainVideoLocked() {
        long current = currentHandle();
        if (current == 0) return null;
        try {
            int status = nativeBridge.drainVideoFrame(current, videoBuffer, videoMeta);
            if (status == VIDEO_DRAIN_NEED_BUFFER) {
                if (videoBuffer != null) Arrays.fill(videoBuffer, (byte) 0);
                long required = videoMeta[VIDEO_META_LENGTH];
                if (required <= 0L || required > WorkVideoDecoder.MAX_FRAME_BYTES) return null;
                videoBuffer = new byte[(int) required];
                videoDirtyEnd = 0;
                status = nativeBridge.drainVideoFrame(current, videoBuffer, videoMeta);
            }
            if (currentHandle() != current) {
                if (videoBuffer != null) Arrays.fill(videoBuffer, (byte) 0);
                return null;
            }
            if (status != VIDEO_DRAIN_OK) {
                // EMPTY never writes to the array. On an error JNI may already have copied
                // bytes before failing to publish metadata, so erase the full allocation.
                if (videoBuffer != null) {
                    int end = status == VIDEO_DRAIN_EMPTY
                            ? Math.min(videoDirtyEnd, videoBuffer.length) : videoBuffer.length;
                    if (end != 0) Arrays.fill(videoBuffer, 0, end, (byte) 0);
                    videoDirtyEnd = 0;
                }
                return null;
            }
            long rawLength = videoMeta[VIDEO_META_LENGTH];
            if (rawLength <= 0L || rawLength > WorkVideoDecoder.MAX_FRAME_BYTES
                    || videoBuffer == null || rawLength > videoBuffer.length) {
                if (videoBuffer != null) Arrays.fill(videoBuffer, (byte) 0);
                return null;
            }
            int drainedLength = (int) rawLength;
            videoDirtyEnd = Math.max(videoDirtyEnd, drainedLength);
            long window = videoMeta[VIDEO_META_WINDOW];
            long incarnation = videoMeta[VIDEO_META_INCARNATION];
            String codec = videoCodecName(videoMeta[VIDEO_META_CODEC]);
            long rawWidth = videoMeta[VIDEO_META_WIDTH];
            long rawHeight = videoMeta[VIDEO_META_HEIGHT];
            long windowWidth = videoMeta[VIDEO_META_WINDOW_WIDTH];
            long windowHeight = videoMeta[VIDEO_META_WINDOW_HEIGHT];
            if (codec == null || rawWidth <= 0L || rawWidth > Integer.MAX_VALUE
                    || rawHeight <= 0L || rawHeight > Integer.MAX_VALUE
                    || windowWidth <= 0L || windowWidth > Integer.MAX_VALUE
                    || windowHeight <= 0L || windowHeight > Integer.MAX_VALUE) {
                Arrays.fill(videoBuffer, 0, drainedLength, (byte) 0);
                return null;
            }
            int width = (int) rawWidth;
            int height = (int) rawHeight;
            long timestampUs = videoMeta[VIDEO_META_TIMESTAMP_US];
            boolean idr = videoMeta[VIDEO_META_IDR] != 0L;
            long revision = videoMeta[VIDEO_META_REVISION];
            int frameNumber = (int) videoMeta[VIDEO_META_FRAME_NUMBER];
            return new WorkVideoDecoder.Frame(window, incarnation, codec, width, height,
                    (int) windowWidth, (int) windowHeight, timestampUs, idr, revision, frameNumber,
                    videoBuffer, 0, drainedLength);
        } catch (LinkageError | RuntimeException unavailable) {
            if (videoBuffer != null) Arrays.fill(videoBuffer, (byte) 0);
            return null;
        }
    }

    @Override
    @Nullable
    public short[] pollAudioBlock() {
        AudioBlock block = pollAudioBlockWithDeadline();
        return block == null ? null : block.samples;
    }

    @Override
    @Nullable
    public AudioBlock pollAudioBlockWithDeadline() {
        synchronized (mediaLock) {
            return drainAudioLocked();
        }
    }

    @Nullable
    private AudioBlock drainAudioLocked() {
        long current = currentHandle();
        if (current == 0) return null;
        // Measure before the JNI call in the sink's monotonic clock. The native
        // remaining budget is conservative at its drain instant; anchoring it to this earlier
        // timestamp subtracts the JNI/call overhead instead of adding a new 50 ms deadline.
        long javaStart = nanoClock.getAsLong();
        try {
            long packed = nativeBridge.drainAudioBlock(current, audioBuffer);
            if (currentHandle() != current) {
                Arrays.fill(audioBuffer, (short) 0);
                return null;
            }
            if (packed <= 0L) {
                // Successful audio drains are copied and wiped before returning to the sink.
                if (packed < 0L) Arrays.fill(audioBuffer, (short) 0);
                return null;
            }
            int count = (int) (packed & 0xFFFFL);
            long remainingNanos = packed >>> 16;
            if (count <= 0 || count > audioBuffer.length) {
                Arrays.fill(audioBuffer, (short) 0);
                return null;
            }
            if (remainingNanos < 0L
                    || remainingNanos > WorkAudioPlayer.PENDING_DEADLINE_NANOS) {
                Arrays.fill(audioBuffer, (short) 0);
                return null;
            }
            short[] copy = Arrays.copyOf(audioBuffer, count);
            Arrays.fill(audioBuffer, 0, count, (short) 0);
            return new AudioBlock(copy, javaStart + remainingNanos);
        } catch (LinkageError | RuntimeException unavailable) {
            Arrays.fill(audioBuffer, (short) 0);
            return null;
        }
    }

    @Override
    @Nullable
    public ClipboardText pollClipboard() {
        long current = currentHandle();
        if (current == 0) return null;
        try {
            Json.Obj reply = parse(nativeBridge.pollClipboard(current));
            if (reply == null || !reply.has("ok")) return null;
            Json.Obj item = reply.optObject("ok");
            if (item == null) return null;
            long revision = item.getUnsignedLong("revision");
            String text = item.optString("text", "");
            if (revision == 0 || text.isEmpty()) return null;
            return new ClipboardText(revision, text);
        } catch (LinkageError | RuntimeException unavailable) {
            return null;
        }
    }

    @Override
    public boolean copyClipboardText(@NonNull String text) {
        if (text == null || text.isEmpty()) return false;
        long current = currentHandle();
        if (current == 0) return false;
        try {
            Json.Obj reply = parse(nativeBridge.copyClipboardText(current, text));
            return isOk(reply);
        } catch (LinkageError | RuntimeException unavailable) {
            return false;
        }
    }

    @Override
    public long noteLocalClipboardChange() {
        long current = currentHandle();
        if (current == 0) return 0L;
        try {
            Json.Obj reply = parse(nativeBridge.noteLocalClipboardChange(current));
            if (reply == null || !reply.has("ok")) return 0L;
            return reply.getUnsignedLong("ok");
        } catch (LinkageError | RuntimeException unavailable) {
            return 0L;
        }
    }

    @Override
    @Nullable
    public WorkSessionBridge.WebAuthnMessage pollWebAuthn() {
        long current = currentHandle();
        if (current == 0) return null;
        try {
            Json.Obj reply = parse(nativeBridge.pollWebAuthn(current));
            if (reply == null || !reply.has("ok")) return null;
            Json.Obj item = reply.optObject("ok");
            if (item == null) return null;
            String event = item.optString("event", "");
            byte[] ceremonyId = decodeBase64(item.optString("ceremony_id", ""));
            if (ceremonyId == null || ceremonyId.length != 16) return null;
            if ("cancel".equals(event)) {
                return WorkSessionBridge.WebAuthnMessage.cancel(
                        ceremonyId, item.optString("reason", ""));
            }
            if (!"request".equals(event)) return null;
            String rpId = item.optString("rp_id", "");
            int timeoutMs = item.optInt("timeout_ms", 0);
            byte[] cbor = decodeBase64(item.optString("cbor_b64", ""));
            if (rpId.isEmpty() || timeoutMs <= 0 || cbor == null || cbor.length == 0) {
                return null;
            }
            return WorkSessionBridge.WebAuthnMessage.request(
                    ceremonyId, rpId, timeoutMs, cbor);
        } catch (LinkageError | RuntimeException unavailable) {
            return null;
        }
    }

    @Override
    public boolean respondWebAuthn(@NonNull byte[] ceremonyId, @NonNull byte[] cborResponse) {
        if (ceremonyId == null || cborResponse == null) return false;
        long current = currentHandle();
        if (current == 0) return false;
        try {
            Json.Obj reply = parse(nativeBridge.respondWebAuthn(
                    current, ceremonyId, cborResponse));
            return isOk(reply);
        } catch (LinkageError | RuntimeException unavailable) {
            return false;
        }
    }

    @Override
    public boolean cancelWebAuthn(@NonNull byte[] ceremonyId) {
        if (ceremonyId == null) return false;
        long current = currentHandle();
        if (current == 0) return false;
        try {
            Json.Obj reply = parse(nativeBridge.cancelWebAuthn(current, ceremonyId));
            return isOk(reply);
        } catch (LinkageError | RuntimeException unavailable) {
            return false;
        }
    }

    @Nullable
    private static byte[] decodeBase64(@Nullable String text) {
        if (text == null || text.isEmpty()) return null;
        byte[] out = new byte[(text.length() * 3) / 4];
        int acc = 0;
        int bits = 0;
        int written = 0;
        int padding = 0;
        for (int i = 0; i < text.length(); i++) {
            char c = text.charAt(i);
            int value;
            if (c >= 'A' && c <= 'Z') value = c - 'A';
            else if (c >= 'a' && c <= 'z') value = c - 'a' + 26;
            else if (c >= '0' && c <= '9') value = c - '0' + 52;
            else if (c == '+') value = 62;
            else if (c == '/') value = 63;
            else if (c == '=') {
                padding++;
                continue;
            } else if (c == ' ' || c == '\t' || c == '\r' || c == '\n') {
                continue;
            } else {
                return null;
            }
            if (padding > 0) return null;
            acc = (acc << 6) | value;
            bits += 6;
            if (bits >= 8) {
                bits -= 8;
                if (written >= out.length) return null;
                out[written++] = (byte) ((acc >> bits) & 0xFF);
            }
        }
        if (bits >= 6) return null;
        if (written != out.length) return Arrays.copyOf(out, written);
        return out;
    }

    @Override
    @Nullable
    public String lastPollEvent() {
        return lastEvent;
    }

    @Override
    @Nullable
    public String lastPollService() {
        return lastService;
    }

    @Override
    public String toString() {
        return "JniWorkSessionBridge{connected=" + isConnected()
                + ",workspaceHandle=" + workspaceHandle + "}";
    }

    // ------------------------------------------------------------------
    // Native event translation
    // ------------------------------------------------------------------

    private Surface resolveSurfaceLocked(long surfaceId, long requestedIncarnation) {
        for (Surface surface : surfaces) {
            if (surface.surfaceId == surfaceId) {
                if (requestedIncarnation != 0 && surface.incarnation != 0
                        && surface.incarnation != requestedIncarnation) {
                    return null;
                }
                return surface;
            }
        }
        return null;
    }

    private void sendPointerEvent(int action, long surfaceId, long requestedIncarnation,
                                  float x, float y, int buttons, boolean eraser) {
        int actionCode = pointerActionCode(action);
        if (actionCode < 0) return;
        long current;
        long windowId;
        long incarnation;
        int viewWidth;
        int viewHeight;
        synchronized (lock) {
            if (!connected || handle == 0) return;
            current = handle;
            // The picture from before the last list stays on the screen for a moment. Only the native
            // session knows whether a tap on it still fits.
            Surface target = resolveSurfaceLocked(surfaceId, 0L);
            if (target == null || target.width <= 0 || target.height <= 0) return;
            Long known = incarnations.get(target.surfaceId);
            if (known == null) return;
            incarnation = requestedIncarnation != 0 ? requestedIncarnation : known;
            viewWidth = target.width;
            viewHeight = target.height;
            windowId = target.surfaceId;
        }
        int button = eraser ? 2 : pointerButton(actionCode, buttons);
        try {
            if (!nativeBridge.sendPointer(current, windowId, incarnation, viewWidth, viewHeight,
                    x, y, actionCode, button)) {
                logInputRefused("pointer");
            }
        } catch (LinkageError | RuntimeException unavailable) {
            // Pointer input is best-effort and never crashes the UI thread.
        }
    }

    private void logInputRefused(String kind) {
        long now = nanoClock.getAsLong();
        long prev = lastInputRefusedLogNs.get();
        if (prev != Long.MIN_VALUE && now - prev < INPUT_REFUSED_LOG_INTERVAL_NS) {
            return;
        }
        if (lastInputRefusedLogNs.compareAndSet(prev, now)) {
            LimeLog.warning("Work session refused " + kind + " input event");
        }
    }

    /** Maps the shared Java action codes to the native pointer action codes (0 move, 1 down, 2 up). */
    static int pointerActionCode(int action) {
        switch (action) {
            case INPUT_MOVE:
            case INPUT_HOVER_MOVE:
                return 0;
            case INPUT_DOWN:
            case INPUT_BUTTON_PRESS:
                return 1;
            case INPUT_UP:
            case INPUT_CANCEL:
            case INPUT_BUTTON_RELEASE:
                return 2;
            default:
                return -1;
        }
    }

    /** The PC counts the middle button before the right one, Android after it. */
    private static int pointerButton(int actionCode, int buttons) {
        if (actionCode == 0) return 0;
        switch (Integer.lowestOneBit(buttons)) {
            case MotionEvent.BUTTON_TERTIARY:
                return 2;
            case MotionEvent.BUTTON_SECONDARY:
                return 3;
            case MotionEvent.BUTTON_BACK:
                return 4;
            case MotionEvent.BUTTON_FORWARD:
                return 5;
            default:
                return 1;
        }
    }

    // ------------------------------------------------------------------
    // JSON projection and workspace handle plumbing
    // ------------------------------------------------------------------

    private long currentHandle() {
        return connected ? handle : 0;
    }

    private void closeLocked(String reason) {
        long current = handle;
        handle = 0;
        if (current == 0) return;
        try {
            nativeBridge.close(current, reason);
        } catch (LinkageError | RuntimeException unavailable) {
            // The handle is dropped locally even when the native library is gone.
        }
    }

    private void clearSurfacesLocked() {
        // A suspended or lost transport can retain its native handle for file
        // resumption, but must never retain borrowed PCM or video bytes.
        synchronized (mediaLock) {
            if (videoBuffer != null) {
                Arrays.fill(videoBuffer, (byte) 0);
                videoBuffer = null;
                videoDirtyEnd = Integer.MAX_VALUE;
            }
            Arrays.fill(audioBuffer, (short) 0);
        }
        lastSurfaceReply = null;
        surfaces = Collections.emptyList();
        incarnations.clear();
    }

    private void applySnapshot(long current, Json.Obj snapshot) {
        applySnapshot(current, snapshot, null);
    }

    private void applySnapshot(long current, Json.Obj snapshot, @Nullable String reply) {
        Map<Long, Long> parsedIncarnations = new HashMap<>();
        List<Surface> parsedSurfaces = parseSurfaces(snapshot, parsedIncarnations);
        long notify = -1;
        synchronized (lock) {
            if (handle != current || !connected) return;
            lastSurfaceReply = reply;
            surfaces = Collections.unmodifiableList(parsedSurfaces);
            incarnations.clear();
            incarnations.putAll(parsedIncarnations);
            if (snapshot.has("video_live")) {
                videoLive = snapshot.optBoolean("video_live", videoLive);
            }
            if (snapshot.has("video_workspace")) {
                videoWorkspace = snapshot.optBoolean("video_workspace", videoWorkspace);
            } else if (!videoLive) {
                videoWorkspace = false;
            }
            if (snapshot.has("input_live")) {
                inputLive = snapshot.optBoolean("input_live", inputLive);
            }
            if (snapshot.has("clipboard_files_read")) {
                clipboardFilesReadLive = snapshot.optBoolean("clipboard_files_read", false);
            }
            if (snapshot.has("clipboard_files_write")) {
                clipboardFilesWriteLive = snapshot.optBoolean("clipboard_files_write", false);
            }
            if (snapshot.has("pending_video") || snapshot.has("pending_file")) {
                negotiationInFlight = snapshot.optBoolean("pending_video", false)
                        || snapshot.optBoolean("pending_file", false);
            }
            if (snapshot.has("workspace_handle")) {
                long nextWorkspace = snapshot.optLong("workspace_handle", workspaceHandle);
                if (nextWorkspace != workspaceHandle) {
                    workspaceHandle = nextWorkspace;
                    notify = nextWorkspace;
                }
            }
        }
        if (notify >= 0) notifyWorkspace(notify);
    }

    @NonNull
    private List<Surface> cachedSurfaces() {
        synchronized (lock) {
            return surfaces;
        }
    }

    private void notifyWorkspace(long handle) {
        WorkspaceListener listener = workspaceListener;
        if (listener != null) listener.onWorkspaceHandleChanged(handle);
    }

    private static List<Surface> parseSurfaces(Json.Obj snapshot, Map<Long, Long> incarnations) {
        Json.Arr arr = snapshot.optArray("surfaces");
        if (arr == null) return Collections.emptyList();
        List<Surface> parsed = new ArrayList<>(arr.length());
        for (int i = 0; i < arr.length(); i++) {
            Json.Obj item = arr.optObject(i);
            if (item == null) continue;
            long window;
            long incarnation;
            try {
                window = item.getUnsignedLong("window");
                incarnation = item.getUnsignedLong("incarnation");
            } catch (Json.SyntaxException invalid) {
                continue;
            }
            SurfaceKind kind = "monitor".equals(item.optString("kind", "application"))
                    ? SurfaceKind.DISPLAY : SurfaceKind.APPLICATION;
            int width = item.optInt("width", 0);
            int height = item.optInt("height", 0);
            boolean focused = item.optBoolean("focused", false);
            boolean presented = item.optBoolean("presented", false);
            parsed.add(new Surface(window, incarnation, kind,
                    kind == SurfaceKind.APPLICATION ? window : Surface.NO_APP,
                    kind == SurfaceKind.DISPLAY ? window : Surface.NO_DISPLAY,
                    width, height, focused, presented));
            incarnations.put(window, incarnation);
        }
        return parsed;
    }

    private static Number unsigned(long bits) {
        if (bits >= 0) return bits;
        return BigInteger.valueOf(bits & Long.MAX_VALUE).setBit(Long.SIZE - 1);
    }

    @Nullable
    private static Json.Obj parse(@Nullable String reply) {
        if (reply == null) return null;
        try {
            return Json.parseObjectWithUnsignedLongs(reply);
        } catch (RuntimeException invalid) {
            return null;
        }
    }

    private static boolean isOk(@Nullable Json.Obj reply) {
        return reply != null && reply.has("ok") && reply.raw("ok") != null;
    }

    @Nullable
    private static Json.Obj okObject(@Nullable Json.Obj reply) {
        return isOk(reply) ? reply.optObject("ok") : null;
    }
}
