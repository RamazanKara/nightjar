/** Lifecycle and projection controller for one Nightjar Work session on Android. */
package com.limelight.workstation;

import android.app.Activity;
import android.content.Context;
import android.net.Uri;
import android.os.Handler;
import android.os.Looper;
import android.os.ParcelFileDescriptor;
import android.widget.Toast;

import androidx.annotation.NonNull;
import androidx.annotation.Nullable;

import com.limelight.R;
import com.limelight.nativeapi.NativeApiClient;
import com.limelight.nativeapi.NativeApiException;
import com.limelight.nativeapi.NativeWorkstation;
import com.limelight.nativeapi.NativeWorkstationAgent;
import com.limelight.nvstream.http.HostCapabilities;
import com.limelight.nvstream.jni.Json;
import com.limelight.preferences.PreferenceConfiguration;

import java.io.File;
import java.lang.ref.WeakReference;
import java.nio.charset.StandardCharsets;
import java.security.MessageDigest;
import java.util.ArrayList;
import java.util.Collections;
import java.util.HashMap;
import java.util.LinkedHashMap;
import java.util.List;
import java.util.Map;
import java.util.Objects;
import java.util.Set;
import java.util.WeakHashMap;
import java.util.concurrent.CopyOnWriteArrayList;
import java.util.concurrent.Executor;
import java.util.concurrent.ExecutorService;
import java.util.concurrent.Executors;
import java.util.concurrent.LinkedBlockingQueue;
import java.util.concurrent.RejectedExecutionException;
import java.util.concurrent.ScheduledExecutorService;
import java.util.concurrent.ScheduledFuture;
import java.util.concurrent.ThreadPoolExecutor;
import java.util.concurrent.TimeUnit;
import java.util.concurrent.atomic.AtomicBoolean;
import java.util.concurrent.atomic.AtomicInteger;
import java.util.concurrent.atomic.AtomicLong;
import java.util.function.BooleanSupplier;
import java.util.function.LongSupplier;
import java.util.function.Supplier;

/**
 * Owns the explicit Work destination lifecycle: it projects {@link NativeWorkstation.Status}
 * into a {@link WorkHostState} only when the host advertises {@code workstation.control.v1},
 * forwards explicit user intents with monotonic request ids and structured refusal feedback,
 * attaches the {@link WorkSessionBridge} on a {@link NativeWorkstation.SessionReply} ticket, and
 * releases input immediately on disconnect, revocation, focus loss or transport error. Restoring
 * or refreshing the destination only reads status; it never starts a session or a stream and
 * never falls back to GameStream.
 */
public final class WorkSessionController implements WorkHostState.Listener, WorkInputRouter.Listener {
    /** UI callbacks used by the controller to keep the Work destination truthful. */
    public interface Host {
        /** Binds or clears the live Work state on the destination view. */
        void bindWorkState(@Nullable WorkHostState state);

        /** The currently bound toolbar, when the destination view is attached. */
        @Nullable default WorkToolbar toolbar() { return null; }

        /** The currently bound window/display switcher, when attached. */
        @Nullable default WorkWindowSwitcher windowSwitcher() { return null; }

        /** The primary-display Work video/input surface host, when attached. */
        @Nullable default WorkSurfaceHost primarySurfaceHost() { return null; }

        /** Context used for freeform-window launches; null in headless tests. */
        @Nullable default Context context() { return null; }

        /** Plain-language PC name shown in the security-key confirmation banner. */
        @Nullable default String hostName() { return null; }

        /** A typed refusal from {@code POST /workstation/session}. */
        default void onWorkRefusal(@NonNull String action, @NonNull NativeWorkstation.Refused refusal) { }

        /** A transport or host error from a workstation route. */
        default void onWorkError(@NonNull String action, @NonNull NativeApiException error) { }

        /** Live host AI agent HUD status or remote supervision feedback update. */
        default void onWorkAgentStatusChanged(@Nullable NativeWorkstationAgent.Status status,
                                              @Nullable String feedbackMessage,
                                              boolean feedbackError) { }
    }

    /** Observer notified when live host AI agent status or supervision action feedback changes. */
    public interface AgentStatusListener {
        void onAgentStatusChanged(@Nullable NativeWorkstationAgent.Status status,
                                  @Nullable String feedbackMessage,
                                  boolean feedbackError);
    }

    private static final Map<WorkHostState, WeakReference<WorkSessionController>> ACTIVE_BY_STATE =
            Collections.synchronizedMap(new WeakHashMap<>());

    /** Returns the live controller owning {@code state}, or null when none is bound. */
    @Nullable
    public static WorkSessionController forState(@Nullable WorkHostState state) {
        if (state == null) return null;
        WeakReference<WorkSessionController> ref = ACTIVE_BY_STATE.get(state);
        return ref == null ? null : ref.get();
    }

    private static final long LOSS_ASK_AGAIN_MS = 2_000L;
    private static final long LOSS_ASK_AGAIN_MOST_MS = 10_000L;
    private static final long UI_POLL_INTERVAL_NS = TimeUnit.MILLISECONDS.toNanos(250L);
    private static final long AGENT_POLL_INTERVAL_NS = TimeUnit.MILLISECONDS.toNanos(1500L);
    private static final long AGENT_SAFETY_SHUTDOWN_TIMEOUT_MS = 5_000L;
    private static final long AGENT_TAKEOVER_SHUTDOWN_TIMEOUT_MS = 20_000L;
    private static final long AGENT_SAFETY_IDLE_KEEPALIVE_SECONDS = 30L;
    private static final int MAX_EVENTS_PER_POLL = 32;
    private static final int MAX_VIDEO_FRAMES_PER_POLL = 8;
    private static final int MAX_AUDIO_BLOCKS_PER_POLL = 32;
    private static final int MAX_CLIPBOARD_STOP_REBIND_ATTEMPTS = 3;

    private final NativeApiClient client;
    private final WorkHostState state;
    private final CopyOnWriteArrayList<AgentStatusListener> agentListeners =
            new CopyOnWriteArrayList<>();
    private final AtomicLong agentSeq = new AtomicLong(0L);
    private volatile long agentMinSeq;
    private volatile boolean explicitWorkstationAgentSet;
    private volatile boolean workstationAgentOffered;
    private final AtomicLong activeAgentPollSeq = new AtomicLong(0L);
    private final AtomicInteger activeAgentActions = new AtomicInteger(0);
    private volatile boolean agentControlAllowed;
    private final AtomicLong agentAuthGeneration = new AtomicLong(0L);
    private volatile LongSupplier externalAuthEpoch = () -> 0L;
    private final WorkWindowSearch windowSearch = new WorkWindowSearch();
    /** Tests set their own. */
    LongSupplier clockNs = System::nanoTime;
    /**
     * Before this version a list of programs that can't be read ends Work on the PC, and it can't be
     * read while a program shows a dialog, a menu or a tool tip.
     */
    private static final String LISTS_SAFELY = "8.1.1";
    private volatile Supplier<String> hostVersion = () -> null;
    private volatile BooleanSupplier externalAuthAllowed = () -> true;
    private final AtomicBoolean agentSafetyReaperStarted = new AtomicBoolean(false);
    private volatile long agentSafetyShutdownTimeoutMs = AGENT_SAFETY_SHUTDOWN_TIMEOUT_MS;
    private volatile long agentTakeoverShutdownTimeoutMs = AGENT_TAKEOVER_SHUTDOWN_TIMEOUT_MS;
    private volatile long lastAgentPollNs;
    @Nullable private volatile NativeWorkstationAgent.Status latestAgentStatus;
    @Nullable private volatile String latestAgentFeedback;
    private volatile boolean latestAgentFeedbackError;
    private final WorkSessionBridge bridge;
    private final WorkInputRouter inputRouter;
    private final WorkVideoDecoder videoDecoder;
    private final WorkAudioPlayer audioPlayer;
    private final WorkClipboardBridge clipboardBridge;
    /** The connection was lost, and what came from Work stays until resuming it is over. */
    private boolean clipboardKeptToResume;
    private final WorkWebAuthnBridge webAuthnBridge;
    private final Host host;
    @Nullable private final byte[] hostCertDer;
    @Nullable private final WorkPresentation presentation;
    private final boolean autoPoll;
    private final boolean ownsWorker;
    private final boolean ownsAgentSafetyWorker;
    private final Executor mainExecutor;
    @Nullable private final ScheduledExecutorService transportExecutor;
    private final Object pollLock = new Object();
    private final WorkPollLoop polls;
    private final WorkPollState pollState = new WorkPollState();
    private long lastUiPollNs; // Only the transport worker schedules these checks.
    @Nullable private ScheduledFuture<?> agentPollFuture;

    private boolean projected;
    private volatile boolean paused;
    private volatile boolean released;
    private boolean releasedByFocusLoss;
    private boolean manualInputReleased;
    private boolean handlingFocusLoss;
    private boolean focusRegainedWhilePaused;
    private boolean refreshStatusAfterTransitions;
    @Nullable private volatile String attachedTicket;
    @Nullable private volatile String attachingTicket;
    @Nullable private String suppressedTicket;
    private long attachedRevision;
    @Nullable private String attachedPhase;
    @Nullable private String pendingAction = "";
    @Nullable private NativeWorkstation.Refused reportedRefusal;
    @Nullable private WorkSessionBridge.PresentationMode presentationMode =
            WorkSessionBridge.PresentationMode.WINDOW;
    private long presentationSequence;
    @Nullable private PresentationSwitch pendingSwitch;
    private volatile List<WorkSessionBridge.Surface> surfaces = Collections.emptyList();
    @Nullable private WorkSurfaceHost boundPrimarySurface;
    @Nullable private volatile PictureTarget presented;
    private boolean videoRequested;
    private boolean videoBound;
    private volatile boolean videoHostStopped;
    private boolean inputRequested;
    @Nullable private WorkHostState.AttachmentIdentity pendingInputRestore;
    private boolean playbackRequested;
    private boolean clipboardRequested;
    private boolean lastClipboardRead;
    private boolean lastClipboardWrite;
    private boolean lastClipboardFilesRead;
    private boolean lastClipboardFilesWrite;
    private boolean lastGrantedPlayback;
    private boolean lastGrantedClipboardRead;
    private boolean lastGrantedClipboardWrite;
    private boolean lastGrantedClipboardFilesRead;
    private boolean lastGrantedClipboardFilesWrite;
    private volatile boolean playbackHostStopped;
    private boolean clipboardHostStopped;
    private int clipboardStopRebindAttempts;
    /** Main-thread local copy epoch captured by drain callbacks; any newer explicit copy invalidates them. */
    private volatile long localClipboardFence;
    private boolean webAuthnRequested;
    private boolean lastGrantedWebAuthn;
    private boolean webAuthnHostStopped;
    private final Executor worker;
    private final Executor agentSafetyWorker;
    private final Executor agentTakeoverWorker;
    @Nullable private final Context appContext;
    @Nullable private WorkMicrophoneCapture microphoneCapture;
    private volatile long boundMicGeneration;
    private boolean microphoneRequested;
    private volatile boolean microphoneBound;
    private boolean lastGrantedMicrophone;
    private boolean microphoneHostStopped;
    private final AtomicLong nextTransferId = new AtomicLong(1);
    private final Map<Long, PendingDownload> pendingDownloads = new HashMap<>();
    private final Map<Long, PendingUpload> pendingUploads = new HashMap<>();
    private static final int MAX_CANCELLED_TRANSFER_IDS = 64;
    private final Object transferCancelLock = new Object();
    private final LinkedHashMap<Long, Boolean> cancelledTransferIds =
            new LinkedHashMap<Long, Boolean>(16, 0.75f, false) {
                @Override protected boolean removeEldestEntry(Map.Entry<Long, Boolean> eldest) {
                    return size() > MAX_CANCELLED_TRANSFER_IDS;
                }
            };
    @Nullable private PendingClipboardFileOp pendingClipboardFileOp;
    private boolean flushingClipboardFileOp;

    private boolean isTransferCancelledOrCancelling(long transferId) {
        synchronized (transferCancelLock) {
            return cancelledTransferIds.containsKey(transferId);
        }
    }

    private void rememberCancelledTransfer(long transferId) {
        synchronized (transferCancelLock) {
            cancelledTransferIds.put(transferId, Boolean.TRUE);
        }
    }

    private boolean cancelNativeTransfer(long transferId) {
        rememberCancelledTransfer(transferId);
        try {
            return bridge.cancelFile(transferId);
        } catch (RuntimeException failure) {
            return false;
        }
    }

    private boolean workerFileAllowed(long transferId,
                                      @Nullable WorkHostState.AttachmentIdentity identity,
                                      boolean upload, boolean clipboard) {
        if (isTransferCancelledOrCancelling(transferId)) return false;
        if (released || identity == null || !bridge.isConnected()
                || !state.matchesAttachment(identity)) return false;
        return upload ? (clipboard ? state.canSendClipboardFiles() : state.canWriteFiles())
                : (clipboard ? state.canAcceptClipboardFiles() : state.canReadFiles());
    }

    private void discardPendingUpload(long transferId, @NonNull File fallback) {
        PendingUpload removed = pendingUploads.remove(transferId);
        WorkFileStore.deleteQuietly(removed != null ? removed.staging : fallback);
    }

    private static final class PendingClipboardFileOp {
        final WorkHostState.AttachmentIdentity identity;
        final boolean isUpload;
        @Nullable final WorkHostState.FileOffer offer;
        @Nullable final Uri targetUri;
        @Nullable final String name;
        final long size;
        @Nullable final String sha256;
        @Nullable final String stagingPath;

        private PendingClipboardFileOp(@NonNull WorkHostState.AttachmentIdentity identity,
                                       boolean isUpload,
                                       @Nullable WorkHostState.FileOffer offer,
                                       @Nullable Uri targetUri,
                                       @Nullable String name,
                                       long size,
                                       @Nullable String sha256,
                                       @Nullable String stagingPath) {
            this.identity = identity;
            this.isUpload = isUpload;
            this.offer = offer;
            this.targetUri = targetUri;
            this.name = name;
            this.size = size;
            this.sha256 = sha256;
            this.stagingPath = stagingPath;
        }

        static PendingClipboardFileOp download(@NonNull WorkHostState.AttachmentIdentity identity,
                                               @NonNull WorkHostState.FileOffer offer,
                                               @NonNull Uri targetUri) {
            return new PendingClipboardFileOp(identity, false, offer, targetUri, null, 0L, null,
                    null);
        }

        static PendingClipboardFileOp upload(@NonNull WorkHostState.AttachmentIdentity identity,
                                             @NonNull String name, long size,
                                             @NonNull String sha256,
                                             @NonNull String stagingPath) {
            return new PendingClipboardFileOp(identity, true, null, null, name, size, sha256,
                    stagingPath);
        }
    }

    /**
     * Private continuity baseline for one paused transfer. It binds the paused staging to an
     * exact host/pairing, role, scope, generation, ticket token, optional resume binding and
     * authorized grant snapshot. Never logged or shown.
     */
    private static final class TransferOrigin {
        final long instanceId;
        final String hostFingerprint;
        final long generation;
        final String role;
        final String scope;
        final boolean bindingPresent;
        final boolean bindingValid;
        @Nullable final String binding;
        final String tokenFingerprint;
        final boolean control;
        final boolean filesRead;
        final boolean filesWrite;
        final boolean clipboardRead;
        final boolean clipboardWrite;

        TransferOrigin(long instanceId, String hostFingerprint, long generation, String role,
                       String scope, boolean bindingPresent, boolean bindingValid,
                       @Nullable String binding, String tokenFingerprint,
                       WorkHostState.Grants grants) {
            this.instanceId = instanceId;
            this.hostFingerprint = hostFingerprint;
            this.generation = generation;
            this.role = role;
            this.scope = scope;
            this.bindingPresent = bindingPresent;
            this.bindingValid = bindingValid;
            this.binding = binding;
            this.tokenFingerprint = tokenFingerprint;
            this.control = grants.control;
            this.filesRead = grants.filesRead;
            this.filesWrite = grants.filesWrite;
            this.clipboardRead = grants.clipboardRead;
            this.clipboardWrite = grants.clipboardWrite;
        }
    }

    private static final class PendingDownload {
        final WorkHostState.AttachmentIdentity identity;
        final TransferOrigin origin;
        final String name;
        final File staging;
        final Uri targetUri;
        final long expectedSize;
        final boolean resumable;
        final boolean clipboard;

        PendingDownload(WorkHostState.AttachmentIdentity identity, TransferOrigin origin,
                        String name, File staging, Uri targetUri, long expectedSize,
                        boolean resumable, boolean clipboard) {
            this.identity = identity;
            this.origin = origin;
            this.name = name;
            this.staging = staging;
            this.targetUri = targetUri;
            this.expectedSize = expectedSize;
            this.resumable = resumable;
            this.clipboard = clipboard;
        }

        PendingDownload markResumable() {
            return resumable ? this : new PendingDownload(identity, origin, name, staging,
                    targetUri, expectedSize, true, clipboard);
        }

        PendingDownload reboundTo(@NonNull WorkHostState.AttachmentIdentity nextIdentity,
                                  @NonNull TransferOrigin nextOrigin) {
            return new PendingDownload(nextIdentity, nextOrigin, name, staging, targetUri,
                    expectedSize, false, clipboard);
        }
    }

    private static final class PendingUpload {
        final WorkHostState.AttachmentIdentity identity;
        final TransferOrigin origin;
        final File staging;
        final boolean clipboard;

        PendingUpload(WorkHostState.AttachmentIdentity identity, TransferOrigin origin,
                      File staging, boolean clipboard) {
            this.identity = identity;
            this.origin = origin;
            this.staging = staging;
            this.clipboard = clipboard;
        }

        PendingUpload reboundTo(@NonNull WorkHostState.AttachmentIdentity nextIdentity,
                                @NonNull TransferOrigin nextOrigin) {
            return new PendingUpload(nextIdentity, nextOrigin, staging, clipboard);
        }
    }

    private final WorkSurfaceHost.Listener primarySurfaceListener =
            new WorkSurfaceHost.Listener() {
                @Override
                public void onSurfaceAvailable(@NonNull android.view.Surface surface) {
                    presented = null;
                    videoDecoder.setSurface(0L, surface);
                }

                @Override
                public void onSurfaceDestroyed() {
                    videoDecoder.removeSurface(0L);
                    WorkSurfaceHost current = boundPrimarySurface;
                    if (current != null) current.setBlanked(true);
                }
            };

    /** Uses daemon workers (with a dedicated agent safety executor) and delivers UI callbacks on main. */
    public WorkSessionController(@NonNull NativeApiClient client,
                                 @NonNull WorkSessionBridge bridge,
                                 @Nullable byte[] hostCertDer,
                                 @NonNull Host host) {
        this(client, bridge, hostCertDer, host, defaultWorker(), defaultAgentSafetyWorker("nightjar-work-agent-safety"),
                mainThreadExecutor(), true, true, true, null, null, null, null);
    }

    /** Test/preview constructor with explicit executors. */
    public WorkSessionController(@NonNull NativeApiClient client,
                                 @NonNull WorkSessionBridge bridge,
                                 @Nullable byte[] hostCertDer,
                                 @NonNull Host host,
                                 @NonNull Executor worker,
                                 @NonNull Executor main) {
        this(client, bridge, hostCertDer, host, worker, worker, main, false, false, false,
                null, null, null, null);
    }

    /** Test constructor with separate ordinary session worker and agent safety worker. */
    WorkSessionController(@NonNull NativeApiClient client,
                          @NonNull WorkSessionBridge bridge,
                          @Nullable byte[] hostCertDer,
                          @NonNull Host host,
                          @NonNull Executor worker,
                          @NonNull Executor agentSafetyWorker,
                          @NonNull Executor main,
                          boolean ownsWorker,
                          boolean ownsAgentSafetyWorker) {
        this(client, bridge, hostCertDer, host, worker, agentSafetyWorker, main,
                false, ownsWorker, ownsAgentSafetyWorker, null, null, null, null);
    }

    /** Test/preview constructor with explicit media seams and no automatic poll timer. */
    WorkSessionController(@NonNull NativeApiClient client,
                          @NonNull WorkSessionBridge bridge,
                          @Nullable byte[] hostCertDer,
                          @NonNull Host host,
                          @NonNull Executor worker,
                          @NonNull Executor main,
                          @Nullable WorkVideoDecoder videoDecoder,
                          @Nullable WorkAudioPlayer audioPlayer,
                          @Nullable WorkClipboardBridge clipboardBridge) {
        this(client, bridge, hostCertDer, host, worker, worker, main, false, false, false,
                videoDecoder, audioPlayer, clipboardBridge, null);
    }

    /** Test/preview constructor with an injectable WebAuthn bridge seam. */
    WorkSessionController(@NonNull NativeApiClient client,
                          @NonNull WorkSessionBridge bridge,
                          @Nullable byte[] hostCertDer,
                          @NonNull Host host,
                          @NonNull Executor worker,
                          @NonNull Executor main,
                          @Nullable WorkVideoDecoder videoDecoder,
                          @Nullable WorkAudioPlayer audioPlayer,
                          @Nullable WorkClipboardBridge clipboardBridge,
                          @Nullable WorkWebAuthnBridge webAuthnBridge) {
        this(client, bridge, hostCertDer, host, worker, worker, main, false, false, false,
                videoDecoder, audioPlayer, clipboardBridge, webAuthnBridge);
    }

    private WorkSessionController(@NonNull NativeApiClient client,
                                  @NonNull WorkSessionBridge bridge,
                                  @Nullable byte[] hostCertDer,
                                  @NonNull Host host,
                                  @NonNull Executor worker,
                                  @NonNull Executor agentSafetyWorker,
                                  @NonNull Executor main,
                                  boolean autoPoll,
                                  boolean ownsWorker,
                                  boolean ownsAgentSafetyWorker,
                                  @Nullable WorkVideoDecoder videoDecoder,
                                  @Nullable WorkAudioPlayer audioPlayer,
                                  @Nullable WorkClipboardBridge clipboardBridge,
                                  @Nullable WorkWebAuthnBridge webAuthnBridge) {
        if (client == null) throw new IllegalArgumentException("client");
        if (bridge == null) throw new IllegalArgumentException("bridge");
        if (host == null) throw new IllegalArgumentException("host");
        if (worker == null) throw new IllegalArgumentException("worker");
        if (agentSafetyWorker == null) throw new IllegalArgumentException("agentSafetyWorker");
        if (main == null) throw new IllegalArgumentException("main");
        this.client = client;
        this.bridge = bridge;
        this.host = host;
        this.ownsWorker = ownsWorker;
        this.ownsAgentSafetyWorker = ownsAgentSafetyWorker;
        this.hostCertDer = hostCertDer;
        this.worker = worker;
        this.agentSafetyWorker = agentSafetyWorker;
        // Explicit preview/test executors retain caller-controlled scheduling.
        this.agentTakeoverWorker = ownsAgentSafetyWorker
                ? defaultAgentSafetyWorker("nightjar-work-agent-takeover") : agentSafetyWorker;
        this.mainExecutor = main;
        Context context = host.context();
        this.appContext = context == null ? null
                : (context.getApplicationContext() == null ? context
                        : context.getApplicationContext());
        this.state = new WorkHostState(client, worker, main);
        ACTIVE_BY_STATE.put(this.state, new WeakReference<>(this));
        this.state.setLocalClipboardCopyHandler(this::noteLocalBrowserCodeCopied);
        if (this.appContext != null) {
            this.state.loadVideoChoices(this.appContext);
            final Context textContext = this.appContext;
            this.state.setTextProvider((key, args) -> {
                int id = textContext.getResources().getIdentifier(
                        key, "string", textContext.getPackageName());
                if (id != 0) {
                    try {
                        return args.length == 0
                                ? textContext.getString(id)
                                : textContext.getString(id, args);
                    } catch (RuntimeException ignored) {
                    }
                }
                return null;
            });
        }
        this.videoDecoder = videoDecoder != null ? videoDecoder
                : new WorkVideoDecoder(this::requestKeyframe);
        this.videoDecoder.setPresentationListener(new WorkVideoDecoder.FramePresentationListener() {
            @Override
            public boolean onFrameRendered(long window, long incarnation, long revision,
                                           int width, int height,
                                           int frameWidth, int frameHeight) {
                return WorkSessionController.this.onVideoFrameRendered(window, incarnation,
                        revision, width, height, frameWidth, frameHeight);
            }

            @Override
            public void onPresentationBlanked(long window) {
                WorkSessionController.this.onVideoSurfaceBlanked(window);
            }

            @Override
            public void onWindowChanging(long window) {
                WorkSessionController.this.blankSurface(window, true);
            }
        });
        this.audioPlayer = audioPlayer != null ? audioPlayer : new WorkAudioPlayer();
        this.clipboardBridge = clipboardBridge != null ? clipboardBridge
                : new WorkClipboardBridge(context, null);
        this.clipboardBridge.setListener(new WorkClipboardBridge.Listener() {
            @Override public void onLocalClipboardText(@NonNull String text) {
                sendLocalClipboardText(text);
            }

            @Override public void onLocalClipboardImage(
                    @NonNull WorkClipboardBridge.Image image) {
                sendLocalClipboardImage(image);
            }
        });
        this.webAuthnBridge = webAuthnBridge != null ? webAuthnBridge
                : new WorkWebAuthnBridge(bridge, new WorkWebAuthnBridge.Authenticator() {
                    // Asked for each time: the session outlives an activity that is recreated.
                    @Override public void perform(@NonNull WorkWebAuthnBridge.Request request,
                                                  @NonNull Callback callback) {
                        new WorkWebAuthnBridge.AndroidAuthenticator(host.context())
                                .perform(request, callback);
                    }

                    @Override public void cancel() {
                        WorkWebAuthnPlatformAuthenticator.cancel();
                    }
                }, host.hostName());
        this.state.setWebAuthnBridge(this.webAuthnBridge);
        this.microphoneCapture = appContext == null ? null
                : new WorkMicrophoneCapture(appContext, this::sendMicrophoneBlock);
        this.state.setPresentationTransitionHandler(this::beginPresentationTransition);
        this.state.setFileTransferHandler(new WorkHostState.FileTransferHandler() {
            @Override public void startDownload(long shareId,
                                                  @NonNull NativeWorkstation.FileEntrySummary entry,
                                                  long policyRevision,
                                                  @Nullable Uri targetUri) {
                WorkSessionController.this.startDownload(shareId, entry, policyRevision,
                        targetUri);
            }

            @Override public void startUpload(
                    @NonNull NativeWorkstation.PreparedUpload upload, @NonNull String name,
                    long size, @NonNull String sha256, @NonNull String stagingPath) {
                WorkSessionController.this.startUpload(upload, name, size, sha256, stagingPath);
            }

            @Override public boolean startClipboardFileDownload(
                    @NonNull WorkHostState.FileOffer offer, @Nullable Uri targetUri) {
                return WorkSessionController.this.startClipboardFileDownload(offer, targetUri);
            }

            @Override public boolean startClipboardFileUpload(
                    @NonNull String name, long size, @NonNull String sha256,
                    @NonNull String stagingPath) {
                return WorkSessionController.this.startClipboardFileUpload(name, size, sha256,
                        stagingPath);
            }

            @Override public void resumeTransfer(long transferId) {
                WorkSessionController.this.resumeFileTransfer(transferId);
            }

            @Override public void cancelTransfer(long transferId) {
                WorkSessionController.this.cancelFileTransfer(transferId);
            }
        });
        this.inputRouter = new WorkInputRouter(bridge, this);
        inputRouter.setDesktopTouch(() -> state.presentationKind() == WorkHostState.PresentationKind.FULL_DESKTOP);
        inputRouter.onDesktopPress(this::desktopPressed);
        syncShortcutModeFromPreferences();
        this.presentation = context instanceof Activity
                ? new WorkPresentation((Activity) context) : null;
        if (presentation != null) {
            presentation.setInputRouter(inputRouter);
            presentation.setSurfaceListener(new WorkPresentation.SurfaceListener() {
                @Override
                public void onSurfaceAvailable(@NonNull WorkHostState.Display display,
                                               @NonNull android.view.Surface surface) {
                    presented = null;
                    WorkSessionController.this.videoDecoder.setSurface(display.id, surface);
                }

                @Override
                public void onSurfaceDestroyed(@NonNull WorkHostState.Display display) {
                    WorkSessionController.this.videoDecoder.removeSurface(display.id);
                    presentation.setBlanked(display.id, true);
                }
            });
        }
        Looper looper = autoPoll ? Looper.getMainLooper() : null;
        this.autoPoll = autoPoll && looper != null;
        this.refreshStatusAfterTransitions = this.autoPoll;
        this.transportExecutor = this.autoPoll ? defaultTransportExecutor() : null;
        polls = this.autoPoll ? new WorkPollLoop(
                (task, ms) -> transportExecutor.schedule(task, ms, TimeUnit.MILLISECONDS), this::pollTickOffMain) : null;
        if (polls != null) inputRouter.onInputSent(polls::input);
        this.state.addListener(this);
    }

    private static ScheduledExecutorService defaultTransportExecutor() {
        return Executors.newSingleThreadScheduledExecutor(runnable -> {
            Thread thread = new Thread(runnable, "nightjar-work-transport");
            thread.setDaemon(true);
            return thread;
        });
    }

    private static Executor defaultWorker() {
        return Executors.newSingleThreadExecutor(runnable -> {
            Thread thread = new Thread(runnable, "nightjar-work-session");
            thread.setDaemon(true);
            return thread;
        });
    }

    /** Separate serial lanes keep emergency takeover independent of slow agent actions. */
    private static ExecutorService defaultAgentSafetyWorker(String name) {
        ThreadPoolExecutor executor = new ThreadPoolExecutor(
                1,
                1,
                AGENT_SAFETY_IDLE_KEEPALIVE_SECONDS,
                TimeUnit.SECONDS,
                new LinkedBlockingQueue<>(),
                runnable -> {
                    Thread thread = new Thread(runnable, name);
                    thread.setDaemon(true);
                    return thread;
                });
        executor.allowCoreThreadTimeOut(true);
        return executor;
    }

    private static Executor mainThreadExecutor() {
        Looper looper = Looper.getMainLooper();
        if (looper == null) return Runnable::run;
        Handler handler = new Handler(looper);
        return handler::post;
    }

    public WorkHostState state() {
        return state;
    }

    /** Alias for {@link #state()}. */
    public WorkHostState hostState() {
        return state;
    }

    public WorkSessionBridge bridge() {
        return bridge;
    }

    /** True while the native TLS Work transport is attached. */
    public boolean isConnected() {
        return bridge.isConnected();
    }

    public WorkInputRouter inputRouter() {
        return inputRouter;
    }

    public WorkVideoDecoder videoDecoder() {
        return videoDecoder;
    }

    public WorkAudioPlayer audioPlayer() {
        return audioPlayer;
    }

    public WorkClipboardBridge clipboardBridge() {
        return clipboardBridge;
    }

    public WorkWebAuthnBridge webAuthnBridge() {
        return webAuthnBridge;
    }

    @Nullable
    public WorkPresentation presentation() {
        return presentation;
    }

    /** Testable seam around {@link ParcelFileDescriptor#adoptFd(int)} for JVM unit tests. */
    interface FdAdopter {
        @Nullable ParcelFileDescriptor adopt(int rawFd);
    }

    private FdAdopter fdAdopter = ParcelFileDescriptor::adoptFd;

    void setFdAdopterForTest(@NonNull FdAdopter adopter) {
        this.fdAdopter = adopter;
    }

    /** Runs a step on the main thread after a delay. */
    interface Later {
        void run(@NonNull Runnable step, long delayMs);
    }

    private Later later = this::runLater;
    private boolean askingAgain;
    private int askedAgain;

    void setLaterForTest(@NonNull Later later) {
        this.later = later;
    }

    private void runLater(@NonNull Runnable step, long delayMs) {
        if (transportExecutor == null || transportExecutor.isShutdown()) return;
        try {
            transportExecutor.schedule(() -> runOnMain(step), delayMs, TimeUnit.MILLISECONDS);
        } catch (RejectedExecutionException closing) {
            // Work is being closed, so nobody waits for the answer.
        }
    }

    /**
     * The network is away, or the PC hasn't noticed the lost connection yet: ask, less and less
     * often, until its status says what became of Work. Each answer and each failure leads here
     * again. A question before that would only make the answer on its way worthless, so none is
     * asked while another one is open, whoever asked it.
     */
    private void askAgainAfterLoss() {
        if (!state.isLossOpen() && !state.isPcEnding()) {
            askedAgain = 0;
            return;
        }
        if (askingAgain || released) return;
        askingAgain = true;
        long delayMs = Math.min(LOSS_ASK_AGAIN_MS << Math.min(askedAgain, 8), LOSS_ASK_AGAIN_MOST_MS);
        later.run(() -> {
            askingAgain = false;
            // In the background nothing is asked; coming back asks anyway.
            if (released || paused || state.isStatusAsked()
                    || !state.isLossOpen() && !state.isPcEnding()) return;
            askedAgain++;
            state.refreshStatus();
        }, delayMs);
    }

    /** Whether Work is attached or offers to resume. */
    public boolean isKept() {
        return state.hasAttachment() || state.hasRetainedResumeState();
    }

    /** Test seam to toggle post-transition authenticated status refreshes deterministically. */
    void setRefreshStatusAfterTransitionsForTest(boolean enabled) {
        refreshStatusAfterTransitions = enabled;
    }

    /** Test seam to bound graceful safety-executor drain timeout deterministically. */
    void setAgentShutdownTimeoutsForTest(long safetyMs, long takeoverMs) {
        agentSafetyShutdownTimeoutMs = Math.max(1L, safetyMs);
        agentTakeoverShutdownTimeoutMs = Math.max(1L, takeoverMs);
    }

    private void syncShortcutModeFromPreferences() {
        Context ctx = appContext;
        if (ctx == null) return;
        try {
            PreferenceConfiguration prefs = PreferenceConfiguration.readPreferences(ctx);
            if (prefs != null) {
                inputRouter.setShortcutMode(prefs.workShortcutMode);
                inputRouter.setRightAltAsMeta(prefs.rightAltAsMeta);
            }
        } catch (RuntimeException ignored) {
            // Headless or mock contexts without SharedPreferences keep the default Smart mode.
        }
    }

    /** Brings an input back that the PC refused or ended, when the user focuses or taps the surface. */
    public void onUserSurfaceInteraction() {
        if (released || paused || manualInputReleased || state.isInputReleased()) return;
        if (bridge.isConnected() && bridge.isInputHeldBack()) {
            bridge.chooseWindow();
            syncLiveMediaGrants();
        }
    }

    /** Binds or swaps the primary-display {@link WorkSurfaceHost} for video rendering and input. */
    public void bindPrimarySurfaceHost(@Nullable WorkSurfaceHost surfaceHost) {
        if (boundPrimarySurface == surfaceHost) return;
        if (boundPrimarySurface != null) {
            boundPrimarySurface.setListener(null);
            boundPrimarySurface.setInputRouter(null);
            boundPrimarySurface.setUserInteractionListener(null, null);
            boundPrimarySurface.setBlanked(true);
            videoDecoder.removeSurface(0L);
        }
        boundPrimarySurface = surfaceHost;
        if (surfaceHost == null) return;
        surfaceHost.setInputRouter(inputRouter);
        surfaceHost.setUserInteractionListener(this::onUserSurfaceInteraction, this::requestLocalInput);
        surfaceHost.setBlanked(true);
        // Even a steady frame must uncover this new host. setListener also reports any live surface.
        presented = null;
        surfaceHost.setListener(primarySurfaceListener);
    }

    private static final class PresentationSwitch {
        final WorkHostState.AttachmentIdentity identity;
        final WorkHostState.PresentationKind target;
        long request; // Zero until the transport accepts this bind.
        boolean workspace;

        PresentationSwitch(WorkHostState.AttachmentIdentity identity, WorkHostState.PresentationKind target) {
            this.identity = identity;
            this.target = target;
        }
    }

    private record PictureTarget(WorkHostState.AttachmentIdentity owner, long window, long incarnation,
                                 int width, int height, int frameWidth, int frameHeight) { }

    // A desktop ticket selects what the PC captures. Discovery before joining Work can
    // offer desktop capture without a saved-workspace catalog. That uses standard video.
    private boolean workspaceVideo(WorkHostState.PresentationKind target) {
        return target == WorkHostState.PresentationKind.FULL_DESKTOP && bridge.usesWorkspaceVideo();
    }

    @NonNull
    private WorkHostState.PresentationTransitionHandler.Outcome beginPresentationTransition(
            @NonNull WorkHostState.AttachmentIdentity identity,
            @NonNull WorkHostState.PresentationKind target) {
        pendingSwitch = new PresentationSwitch(identity, target);
        if (!tryPresentationVideo(pendingSwitch)) {
            pendingSwitch = null;
            return WorkHostState.PresentationTransitionHandler.Outcome.FAILED;
        }
        return WorkHostState.PresentationTransitionHandler.Outcome.PENDING;
    }

    /** Give the switch the next free request slot, even while the old video still plays. */
    private boolean tryPresentationVideo(PresentationSwitch change) {
        if (released || paused || !bridge.isConnected() || !state.matchesAttachment(change.identity)) return false;
        if (change.target == WorkHostState.PresentationKind.FULL_DESKTOP
                && (!state.supportsDesktopPresentation() || !state.grants().control)) return false;
        if (bridge.isNegotiationInFlight()) return true;
        boolean workspace = workspaceVideo(change.target);
        long request = ++presentationSequence;
        WorkSessionBridge.ChannelResult result = bridge.beginPresentationVideo(workspace, request);
        if (result == WorkSessionBridge.ChannelResult.BUSY) return true;
        if (result != WorkSessionBridge.ChannelResult.STARTED) return false;
        change.request = request;
        change.workspace = workspace;
        videoDecoder.clear();
        videoRequested = true;
        videoBound = false;
        videoHostStopped = false;
        return true;
    }

    private void resolvePendingPresentationOnVideoBound(PresentationSwitch change, boolean workspace) {
        pendingSwitch = null;
        if (released || !state.matchesAttachment(change.identity)) return;
        // A kind 5 reply is valid only when we requested kind 5. A fallback from kind 6
        // still fails closed, even if the registration changed before the UI ran.
        if (!bridge.isVideoLive() || workspace != change.workspace) {
            state.failPresentationTransition(change.identity,
                    str("ws_err_full_desktop_refused", "Couldn’t switch views. Try again."));
            return;
        }
        state.completePresentationTransition(change.identity, change.target);
        // Every switch advances the PC's revision, which the next switch must quote.
        if (refreshStatusAfterTransitions) state.refreshStatus();
    }

    private void failPendingPresentationOnInterruption() {
        PresentationSwitch change = pendingSwitch;
        pendingSwitch = null;
        if (change != null) {
            state.failPresentationTransition(change.identity,
                    str("ws_err_full_desktop_refused", "Couldn’t switch views. Try again."));
        }
    }

    private boolean onVideoFrameRendered(long window, long incarnation, long revision,
                                         int width, int height, int frameWidth, int frameHeight) {
        if (!bridge.isConnected() || released || paused) return false;
        final WorkHostState.AttachmentIdentity identity = state.currentAttachmentIdentity();
        if (identity == null) return false;
        if (!bridge.confirmVideoPresented(window, incarnation, revision)) {
            return false;
        }
        // Every frame still needs proof from the native session. Only a new target needs a UI pass.
        PictureTarget last = presented;
        boolean firstPicture = last == null || last.owner != identity || last.window != window
                || last.incarnation != incarnation;
        if (!firstPicture && last.width == width && last.height == height
                && last.frameWidth == frameWidth && last.frameHeight == frameHeight) return true;
        PictureTarget target = new PictureTarget(identity, window, incarnation, width, height,
                frameWidth, frameHeight);
        presented = target;
        runOnMain(() -> {
            if (released || paused || !bridge.isConnected()
                    || !state.matchesAttachment(identity) || presented != target) {
                return;
            }
            // A status read before the feed starts cannot name its negotiated limits.
            if (firstPicture && refreshStatusAfterTransitions && !state.isStatusAsked()) state.refreshStatus();
            WorkSurfaceHost primary = boundPrimarySurface;
            if (primary != null && (primary.surfaceId() == 0L || primary.surfaceId() == window
                    || !hasExternalDisplay(window))) {
                primary.setFrameSize(frameWidth, frameHeight);
                primary.setSurfaceTarget(window, incarnation, width, height);
                primary.setBlanked(false);
            }
            if (presentation != null) {
                presentation.setPicture(window, incarnation, width, height,
                        frameWidth, frameHeight);
                presentation.setBlanked(window, false);
            }
            syncLiveMediaGrants();
        });
        return true;
    }

    private void onVideoSurfaceBlanked(long window) {
        blankSurface(window, false);
    }

    /** {@code soon}: the first picture of another window is about to take the place. */
    private void blankSurface(long window, boolean soon) {
        PictureTarget last = presented;
        boolean current = last != null && (window == 0L || window == last.window);
        long inc = current ? last.incarnation : 0L;
        if (current) presented = null;
        inputRequested = false;
        if (bridge.isConnected()) {
            bridge.videoSurfaceBlanked(window, inc);
        }
        runOnMain(() -> {
            WorkSurfaceHost primary = boundPrimarySurface;
            if (primary != null && (window == 0L || primary.surfaceId() == 0L
                    || primary.surfaceId() == window)) {
                if (soon) {
                    primary.setBlankedSoon();
                } else {
                    primary.setBlanked(true);
                    primary.setSurfaceTarget(0L, 0L, 0, 0);
                }
            }
            if (!soon && (window == 0L || inputRouter.surfaceId() == window)) {
                inputRouter.setSurface(0L, 0L, 0, 0);
            }
            if (presentation != null) {
                if (window == 0L) presentation.setBlanked(true);
                else presentation.setBlanked(window, true);
            }
        });
    }

    private boolean hasExternalDisplay(long displayId) {
        if (presentation == null || displayId == 0L) return false;
        for (WorkHostState.Display d : state.displays()) {
            if (d.id == displayId && !d.primary) return true;
        }
        return false;
    }

    public boolean isProjected() {
        return projected;
    }

    @Nullable
    public String attachedTicketToken() {
        return attachedTicket;
    }

    @NonNull
    public List<WorkSessionBridge.Surface> surfaces() {
        return surfaces;
    }

    public void setPresentationMode(@NonNull WorkSessionBridge.PresentationMode mode) {
        presentationMode = mode == null ? WorkSessionBridge.PresentationMode.WINDOW : mode;
        if (bridge.isConnected()) bridge.setPresentationMode(presentationMode);
    }

    // ------------------------------------------------------------------
    // Capability gate and read-only projection
    // ------------------------------------------------------------------

    /**
     * Refreshes the destination when the host advertises {@code workstation.control.v1}. When
     * not advertised, or when status refuses with 403/unavailable, the destination stays on the
     * unbound placeholder. Only status is read; nothing is started automatically.
     */
    public void refresh(boolean workstationControlAdvertised) {
        if (!workstationControlAdvertised) {
            agentAuthGeneration.incrementAndGet();
            disableProjection();
            return;
        }
        if (!projected) {
            projected = true;
            if (presentation != null) presentation.start();
            host.bindWorkState(state);
            bindPrimarySurfaceHost(host.primarySurfaceHost());
        }
        bindToolbarAgentHandlers();
        state.refreshStatus();
        if (isWorkstationAgentOffered()) {
            refreshAgentStatus();
            startAgentPollLoop();
        } else {
            agentAuthGeneration.incrementAndGet();
            stopAgentPollLoop();
            clearAgentStatus();
        }
    }

    /**
     * Refreshes the destination with explicit capability flags for {@code workstation.control.v1}
     * and {@code workstation_agent}.
     */
    public void refresh(boolean workstationControlAdvertised, boolean workstationAgentAdvertised) {
        this.explicitWorkstationAgentSet = true;
        this.workstationAgentOffered = workstationAgentAdvertised;
        if (!workstationControlAdvertised || !workstationAgentAdvertised) {
            agentAuthGeneration.incrementAndGet();
        }
        refresh(workstationControlAdvertised);
    }

    /** Explicitly sets whether the host advertises {@code Feature.WORKSTATION_AGENT}. */
    public void setWorkstationAgentAdvertised(boolean advertised) {
        boolean wasOffered = isWorkstationAgentOffered();
        this.explicitWorkstationAgentSet = true;
        this.workstationAgentOffered = advertised;
        if (!advertised) {
            agentAuthGeneration.incrementAndGet();
            stopAgentPollLoop();
            clearAgentStatus();
        } else if (projected && !paused && !released) {
            if (!wasOffered) {
                refreshAgentStatus();
            }
            startAgentPollLoop();
        }
    }

    /** True when the host advertises {@code workstation_agent} (explicitly or via cached capabilities). */
    public boolean isWorkstationAgentOffered() {
        if (explicitWorkstationAgentSet) return workstationAgentOffered;
        return NativeWorkstationAgent.hostUuidOffers(client.hostEndpoint().hostUuid);
    }

    public boolean canControlAgent() {
        return agentControlAllowed
                && isWorkstationAgentOffered()
                && externalAuthAllowed.getAsBoolean()
                && !released;
    }

    /**
     * Supplies a monotonic external authorization revocation epoch (for example,
     * {@link com.limelight.nativeapi.KnownCapabilities#agentAuthEpoch(String)}) captured at
     * enqueue time and re-verified on the worker lane before dispatching an agent action.
     */
    public void setAgentAuthEpochSupplier(@Nullable LongSupplier supplier) {
        this.externalAuthEpoch = supplier == null ? () -> 0L : supplier;
    }

    /**
     * Supplies a synchronous external authorization check (for example,
     * {@link com.limelight.nativeapi.KnownCapabilities#agentControlAllowed(String)}) verified
     * alongside the monotonic epoch before queuing or dispatching an agent action.
     */
    public void setAgentAuthAllowedSupplier(@Nullable BooleanSupplier supplier) {
        this.externalAuthAllowed = supplier == null ? () -> true : supplier;
    }

    /** Reads the PC's Rubylight version, null while it is unknown. */
    public void setHostVersionSupplier(@NonNull Supplier<String> supplier) {
        hostVersion = supplier;
    }

    /** Viewers keep the status banner. The toolbar HUD includes an unconditional takeover chip. */
    public void setAgentControlAllowed(boolean allowed) {
        boolean changed = agentControlAllowed != allowed;
        agentControlAllowed = allowed;
        if (!allowed) {
            agentAuthGeneration.incrementAndGet();
        }
        if (!changed || latestAgentStatus == null) return;
        state.setAgentHud(allowed ? projectAgentHud(latestAgentStatus) : WorkHostState.AgentHudInfo.INACTIVE);
        WorkToolbar toolbar = host.toolbar();
        if (toolbar != null) toolbar.render();
        notifyAgentStatus(latestAgentStatus, latestAgentFeedback, latestAgentFeedbackError);
    }

    @Nullable
    public NativeWorkstationAgent.Status agentStatus() {
        return latestAgentStatus;
    }

    @Nullable
    public String agentFeedback() {
        return latestAgentFeedback;
    }

    public void addAgentStatusListener(@NonNull AgentStatusListener listener) {
        if (listener == null) return;
        agentListeners.addIfAbsent(listener);
        listener.onAgentStatusChanged(latestAgentStatus, latestAgentFeedback, latestAgentFeedbackError);
    }

    public void removeAgentStatusListener(@NonNull AgentStatusListener listener) {
        if (listener == null) return;
        agentListeners.remove(listener);
    }

    /** Polls {@code GET /api/native/v1/workstation/agent} off the UI thread when capability-gated. */
    public void refreshAgentStatus() {
        if (released || !isWorkstationAgentOffered()) {
            clearAgentStatus();
            return;
        }
        if (activeAgentActions.get() > 0) return;
        final long seq = agentSeq.incrementAndGet();
        if (!activeAgentPollSeq.compareAndSet(0L, seq)) return;
        lastAgentPollNs = System.nanoTime();
        try {
            worker.execute(() -> {
                NativeWorkstationAgent.Status fetched = null;
                try {
                    fetched = client.workstationAgentStatus();
                } catch (NativeApiException | RuntimeException ignored) {
                    // Transient poll failures preserve the last confirmed HUD without spamming errors.
                }
                final NativeWorkstationAgent.Status result = fetched;
                runOnMain(() -> {
                    activeAgentPollSeq.compareAndSet(seq, 0L);
                    if (released || seq < agentMinSeq || !isWorkstationAgentOffered()) return;
                    if (result != null) {
                        applyAuthoritativeAgentStatus(result, null, false);
                    }
                });
            });
        } catch (RejectedExecutionException ignored) {
            activeAgentPollSeq.compareAndSet(seq, 0L);
        }
    }

    /** Approves a pending host AI agent session request. */
    public void requestAgentApprove() {
        dispatchAgentAction(NativeWorkstationAgent.Action.APPROVE);
    }

    /** Denies a pending or active host AI agent session, releasing local input immediately. */
    public void requestAgentDeny() {
        dispatchAgentAction(NativeWorkstationAgent.Action.DENY);
    }

    /** Pauses the host AI agent, releasing local input immediately. */
    public void requestAgentPause() {
        dispatchAgentAction(NativeWorkstationAgent.Action.PAUSE);
    }

    /** Immediately takes over from the host AI agent (kill switch + immediate local input release). */
    public void requestAgentTakeOver() {
        dispatchAgentAction(NativeWorkstationAgent.Action.TAKEOVER);
    }

    /** Resets the host AI agent kill switch back to idle. */
    public void requestAgentReset() {
        dispatchAgentAction(NativeWorkstationAgent.Action.RESET);
    }

    private static boolean isAgentSafetyAction(@NonNull NativeWorkstationAgent.Action action) {
        return action == NativeWorkstationAgent.Action.PAUSE
                || action == NativeWorkstationAgent.Action.TAKEOVER
                || action == NativeWorkstationAgent.Action.DENY;
    }

    /**
     * Releases local input immediately (for pause/takeover/deny) and dispatches authenticated
     * {@code POST /api/native/v1/workstation/agent} when the host advertises {@code workstation_agent}.
     * On older hosts without the capability, falls back cleanly to local-only input release.
     */
    public void dispatchAgentAction(@NonNull NativeWorkstationAgent.Action action) {
        if (action == null) return;
        final boolean safetyAction = isAgentSafetyAction(action);
        if (safetyAction) {
            pendingInputRestore = null;
            state.releaseLocalInput();
            inputRouter.releaseHeldInput();
        }
        final long expectedGen = agentAuthGeneration.get();
        final long expectedExternalEpoch = externalAuthEpoch.getAsLong();
        if (!canControlAgent()) {
            WorkToolbar toolbar = host.toolbar();
            if (toolbar != null) toolbar.render();
            return;
        }
        final String boundRequestId;
        if (action == NativeWorkstationAgent.Action.APPROVE) {
            NativeWorkstationAgent.Status snapshot = latestAgentStatus;
            String candidate = (snapshot != null && snapshot.awaitingApproval)
                    ? snapshot.pendingRequestId
                    : null;
            if (candidate == null || candidate.trim().isEmpty()) {
                String message = "Approval request is no longer pending.";
                latestAgentFeedback = message;
                latestAgentFeedbackError = true;
                notifyAgentStatus(latestAgentStatus, message, true);
                WorkToolbar toolbar = host.toolbar();
                if (toolbar != null) toolbar.render();
                return;
            }
            boundRequestId = candidate.trim();
        } else {
            boundRequestId = null;
        }
        final long seq = agentSeq.incrementAndGet();
        agentMinSeq = seq;
        activeAgentActions.incrementAndGet();
        lastAgentPollNs = System.nanoTime();
        Executor lane = action == NativeWorkstationAgent.Action.TAKEOVER
                ? agentTakeoverWorker : agentSafetyWorker;
        try {
            lane.execute(() -> {
                if ((released && !safetyAction)
                        || !agentControlAllowed
                        || !isWorkstationAgentOffered()
                        || !externalAuthAllowed.getAsBoolean()
                        || agentAuthGeneration.get() != expectedGen
                        || externalAuthEpoch.getAsLong() != expectedExternalEpoch) {
                    activeAgentActions.decrementAndGet();
                    return;
                }
                NativeWorkstationAgent.Status updated = null;
                NativeApiException failure = null;
                try {
                    updated = client.workstationAgentAction(action, boundRequestId);
                } catch (NativeApiException e) {
                    failure = e;
                } catch (RuntimeException e) {
                    failure = new NativeApiException(NativeApiException.Kind.MALFORMED,
                            e.getMessage() == null ? "Agent control failed" : e.getMessage());
                }
                final NativeWorkstationAgent.Status finalStatus = updated;
                final NativeApiException finalFailure = failure;
                runOnMain(() -> {
                    activeAgentActions.decrementAndGet();
                    if (released || seq < agentMinSeq || !isWorkstationAgentOffered()) return;
                    if (finalStatus != null) {
                        applyAuthoritativeAgentStatus(finalStatus, null, false);
                    } else if (finalFailure != null) {
                        if (!agentControlAllowed
                                || !externalAuthAllowed.getAsBoolean()
                                || agentAuthGeneration.get() != expectedGen
                                || externalAuthEpoch.getAsLong() != expectedExternalEpoch) {
                            return;
                        }
                        String message = finalFailure.getMessage() == null
                                ? "Agent control failed."
                                : finalFailure.getMessage();
                        latestAgentFeedback = message;
                        latestAgentFeedbackError = true;
                        notifyAgentStatus(latestAgentStatus, message, true);
                        host.onWorkError("workstation agent", finalFailure);
                    }
                });
            });
        } catch (RejectedExecutionException ignored) {
            activeAgentActions.decrementAndGet();
        }
    }

    private void maybePollAgentStatus() {
        if (released || paused || !projected || !isWorkstationAgentOffered()) return;
        if (activeAgentPollSeq.get() != 0L || activeAgentActions.get() > 0) return;
        long now = System.nanoTime();
        if (lastAgentPollNs != 0L && (now - lastAgentPollNs) < AGENT_POLL_INTERVAL_NS) return;
        refreshAgentStatus();
    }

    private void startAgentPollLoop() {
        if (!autoPoll || transportExecutor == null || released || paused
                || !projected || !isWorkstationAgentOffered()) {
            return;
        }
        synchronized (pollLock) {
            if (agentPollFuture != null && !agentPollFuture.isCancelled()) return;
            if (transportExecutor.isShutdown()) return;
            try {
                agentPollFuture = transportExecutor.scheduleWithFixedDelay(
                        () -> runOnMain(this::maybePollAgentStatus),
                        AGENT_POLL_INTERVAL_NS, AGENT_POLL_INTERVAL_NS, TimeUnit.NANOSECONDS);
            } catch (RejectedExecutionException ignored) {
                agentPollFuture = null;
            }
        }
    }

    private void stopAgentPollLoop() {
        synchronized (pollLock) {
            if (agentPollFuture != null) {
                agentPollFuture.cancel(false);
                agentPollFuture = null;
            }
        }
    }

    boolean isAgentPolling() {
        synchronized (pollLock) {
            return agentPollFuture != null && !agentPollFuture.isCancelled();
        }
    }

    private void bindToolbarAgentHandlers() {
        WorkToolbar toolbar = host.toolbar();
        if (toolbar != null) {
            toolbar.setAgentControlHandlers(this::requestAgentTakeOver, this::requestAgentPause);
        }
    }

    private void applyAuthoritativeAgentStatus(@NonNull NativeWorkstationAgent.Status status,
                                               @Nullable String feedback,
                                               boolean feedbackError) {
        latestAgentStatus = status;
        latestAgentFeedback = feedback;
        latestAgentFeedbackError = feedbackError;
        state.setAgentHud(agentControlAllowed ? projectAgentHud(status) : WorkHostState.AgentHudInfo.INACTIVE);
        bindToolbarAgentHandlers();
        WorkToolbar toolbar = host.toolbar();
        if (toolbar != null) toolbar.render();
        notifyAgentStatus(status, feedback, feedbackError);
    }

    private void clearAgentStatus() {
        agentMinSeq = agentSeq.incrementAndGet();
        activeAgentPollSeq.set(0L);
        boolean hadAny = latestAgentStatus != null || latestAgentFeedback != null;
        latestAgentStatus = null;
        latestAgentFeedback = null;
        latestAgentFeedbackError = false;
        state.setAgentHud(WorkHostState.AgentHudInfo.INACTIVE);
        if (hadAny) {
            notifyAgentStatus(null, null, false);
        }
    }

    private void notifyAgentStatus(@Nullable NativeWorkstationAgent.Status status,
                                   @Nullable String feedback,
                                   boolean feedbackError) {
        host.onWorkAgentStatusChanged(status, feedback, feedbackError);
        for (AgentStatusListener listener : agentListeners) {
            listener.onAgentStatusChanged(status, feedback, feedbackError);
        }
    }

    /** Projects wire {@link NativeWorkstationAgent.Status} onto {@link WorkHostState.AgentHudInfo}. */
    @NonNull
    public static WorkHostState.AgentHudInfo projectAgentHud(
            @Nullable NativeWorkstationAgent.Status status) {
        if (status == null || !status.available) {
            return WorkHostState.AgentHudInfo.INACTIVE;
        }
        boolean isActive = status.state == NativeWorkstationAgent.State.ACTIVE || status.active;
        boolean isPaused = status.state == NativeWorkstationAgent.State.PAUSED || status.paused;
        if (!isActive && !isPaused) {
            return WorkHostState.AgentHudInfo.INACTIVE;
        }
        List<WorkHostState.AgentActionItem> items = new ArrayList<>(status.auditTail.size());
        for (NativeWorkstationAgent.AuditRow row : status.auditTail) {
            items.add(new WorkHostState.AgentActionItem(
                    row.timestampMs, row.tool, row.summary, row.outcome));
        }
        return new WorkHostState.AgentHudInfo(isActive, isPaused,
                status.panicHotkeyRegistered ? status.panicHotkey : "", items);
    }

    public void applyStatusJson(@NonNull Json.Obj status) {
        state.applyStatusJson(status);
    }

    public void applyDisplaysJson(@NonNull Json.Obj displays) {
        state.applyDisplaysJson(displays);
    }

    public void applyAppsJson(@NonNull Json.Obj apps) {
        state.applyAppsJson(apps);
    }

    public void applyViewersJson(@NonNull Json.Obj viewers) {
        state.applyViewersJson(viewers);
    }

    public void applyManageJson(@NonNull Json.Obj manage) {
        state.applyManageJson(manage);
    }

    public void applyBrowserJson(@NonNull Json.Obj browser) {
        state.applyBrowserJson(browser);
    }

    // ------------------------------------------------------------------
    // Explicit session intents
    // ------------------------------------------------------------------

    public void start() {
        act("start", state::start);
    }

    public void resume() {
        act("resume", state::resume);
    }

    public void watch() {
        act("watch", state::watch);
    }

    public void handoff() {
        act("handoff", state::handoff);
    }

    public void disconnect() {
        act("disconnect", state::disconnect);
    }

    public void restart(boolean confirmRestart) {
        act("restart", () -> state.restart(confirmRestart));
    }

    public void end(boolean confirmEnd) {
        act("end", () -> state.end(confirmEnd));
    }

    // ------------------------------------------------------------------
    // Viewers, displays, apps, manage and browser intents
    // ------------------------------------------------------------------

    public void refreshViewers() {
        act("viewers", state::refreshViewers);
    }

    public void inviteViewer(@NonNull String device) {
        act("invite viewer", () -> state.inviteViewer(device));
    }

    public void removeViewer(long visit) {
        act("remove viewer", () -> state.removeViewer(visit));
    }

    public void refreshDisplays() {
        act("displays", state::refreshDisplays);
    }

    public void applyDisplays(@NonNull List<WorkHostState.Display> displays) {
        act("apply displays", () -> state.applyDisplays(displays));
    }

    public void matchClientDisplay(int width, int height, int refreshMillihz, boolean hdr) {
        act("match display", () -> state.matchClientDisplay(width, height, refreshMillihz, hdr));
    }

    public void refreshApps() {
        act("apps", state::refreshApps);
    }

    public void launchApp(long appId) {
        act("launch app", () -> state.launchApp(appId));
    }

    /** Starts a program of the list, or answers in the window bar if it runs already. */
    public void openApp(long appId) {
        act("launch app", () -> showOrStartAgain(appId, true));
    }

    public void closeAppWindow(long appId) {
        act("close window", () -> state.closeAppWindow(appId));
    }

    public void transferApp(long appId, long presentationId) {
        act("transfer app", () -> state.transferApp(appId, presentationId));
    }

    public void refreshManage() {
        act("manage", state::refreshManage);
    }

    public void refreshPeripherals() {
        act("peripherals", state::refreshPeripherals);
    }

    public void terminateProcess(int pid, long createdUnixMs) {
        act("terminate process", () -> state.terminateProcess(pid, createdUnixMs));
    }

    public void attachPeripheral(long peripheralId) {
        act("peripheral", () -> state.attachPeripheral(peripheralId));
    }

    public void detachPeripheral(long peripheralId) {
        act("peripheral", () -> state.detachPeripheral(peripheralId));
    }

    /** Opens the integrated terminal only when the caller's live terminal grant allows it. */
    public void openTerminal() {
        if (!state.grants().terminal) {
            NativeApiException denied = new NativeApiException(
                    NativeApiException.Kind.INVALID_ARGUMENT,
                    "“Integrated terminal” must be on for this device to use the terminal.");
            host.onWorkError("terminal", denied);
            return;
        }
        act("terminal", state::openTerminal);
    }

    public void issueBrowserGrant(int seconds) {
        act("browser grant", () -> state.issueBrowserGrant(seconds));
    }

    public void revokeBrowserGrant(@NonNull String token) {
        act("browser grant", () -> state.revokeBrowserGrant(token));
    }

    /**
     * Fences already-queued inbound Work clipboard text/images after an explicit local browser
     * invitation copy succeeded for the exact live attachment. Does not export the invitation
     * token, read the clipboard, or touch explicit clipboard file offers.
     */
    void noteLocalBrowserCodeCopied(@NonNull WorkHostState.AttachmentIdentity identity) {
        if (released || identity == null) return;
        if (!state.matchesAttachment(identity) || !state.hasLiveControlAttachment()) return;
        localClipboardFence = localClipboardFence + 1;
        long fenceRevision;
        try {
            fenceRevision = bridge.noteLocalClipboardChange();
        } catch (RuntimeException failure) {
            fenceRevision = 0L;
        }
        if (fenceRevision != 0L) {
            clipboardBridge.noteLocalClipboardChange(fenceRevision);
        }
    }

    public void setPeripheralClassEnabled(@NonNull String peripheralClass, boolean enabled) {
        act("peripheral", () -> state.setPeripheralClassEnabled(peripheralClass, enabled));
    }

    // ------------------------------------------------------------------
    // Local presentation state and file consent intents
    // ------------------------------------------------------------------

    public void togglePinned(long appId) {
        act("pin", () -> state.togglePinned(appId));
    }

    public void setQualityMode(@NonNull WorkHostState.QualityMode mode) {
        act("quality", () -> state.setQualityMode(mode));
    }

    public void setResourceProfile(@NonNull WorkHostState.ResourceProfile profile) {
        act("profile", () -> state.setResourceProfile(profile));
    }

    public void setCustomLimits(int cpuPercent, int bandwidthKbps, int frameRateHz,
                                int gpuPercent) {
        act("limits", () -> state.setCustomLimits(cpuPercent, bandwidthKbps, frameRateHz,
                gpuPercent));
    }

    public void setClipboardReadEnabled(boolean on) {
        act("clipboard read", () -> state.setClipboardReadEnabled(on));
    }

    public void setClipboardWriteEnabled(boolean on) {
        act("clipboard write", () -> state.setClipboardWriteEnabled(on));
    }

    public void setNotificationsEnabled(boolean on) {
        act("notifications", () -> state.setNotificationsEnabled(on));
    }

    public void setRecording(boolean recording) {
        act("recording", () -> state.setRecording(recording));
    }

    public boolean acceptFileOffer(@NonNull String offerId, boolean consent) {
        if (!requireControl("file offer")) return false;
        suppressedTicket = null;
        pendingAction = "file offer";
        return state.acceptFileOffer(offerId, consent);
    }

    public boolean resumeTransfer(@NonNull String transferId, boolean freshConsent) {
        if (!requireControl("file transfer")) return false;
        suppressedTicket = null;
        pendingAction = "file transfer";
        return state.resumeTransfer(transferId, freshConsent);
    }

    public void cancelTransfer(@NonNull String transferId) {
        act("file transfer", () -> state.cancelTransfer(transferId));
    }

    // ------------------------------------------------------------------
    // Input and surface helpers
    // ------------------------------------------------------------------

    /** Clears held input and releases the remote side when the Activity loses focus. */
    public void onFocusLost() {
        focusRegainedWhilePaused = false;
        if (!manualInputReleased) {
            releasedByFocusLoss = true;
        }
        handlingFocusLoss = true;
        try {
            inputRouter.onFocusLost();
        } finally {
            handlingFocusLoss = false;
        }
        webAuthnBridge.onFocusLost();
    }

    /** Restores focus-loss-released input and flushes any consented clipboard-file SAF transfer. */
    public void onFocusGained() {
        if (released) return;
        if (paused) {
            focusRegainedWhilePaused = true;
            return;
        }
        focusRegainedWhilePaused = false;
        if (!manualInputReleased && releasedByFocusLoss) {
            if (state.isInputReleased()) {
                takeInput();
            } else {
                releasedByFocusLoss = false;
            }
        } else {
            onUserSurfaceInteraction();
        }
        maybeFlushPendingClipboardFileOp();
    }

    /** Immediately releases every held remote key/button and marks local input released. */
    public void releaseLocalInput() {
        manualInputReleased = true;
        releasedByFocusLoss = false;
        focusRegainedWhilePaused = false;
        inputRouter.releaseAll();
    }

    /** Opening the toolbar menu can itself cause a temporary focus loss. */
    void toggleLocalInput() {
        if (manualInputReleased) requestLocalInput();
        else releaseLocalInput();
    }

    /** Tap, toolbar and shortcut all wait for the PC to grant input before changing the UI. */
    @Override public void requestLocalInput() {
        if (released || paused || !manualInputReleased || !bridge.isConnected()
                || !state.isInputReleased() || !state.hasLiveControlAttachment()) return;
        if (bridge.isInputHeldBack() && !bridge.chooseWindow()) return;
        pendingInputRestore = state.currentAttachmentIdentity();
        syncLiveMediaGrants();
    }

    /** Resumes the local router and the other granted services. */
    public void takeInput() {
        pendingInputRestore = null;
        manualInputReleased = false;
        releasedByFocusLoss = false;
        focusRegainedWhilePaused = false;
        videoHostStopped = false;
        inputRequested = false;
        if (bridge.isConnected() && bridge.isInputHeldBack()) bridge.chooseWindow();
        playbackRequested = false;
        clipboardRequested = false;
        lastClipboardRead = false;
        lastClipboardWrite = false;
        lastClipboardFilesRead = false;
        lastClipboardFilesWrite = false;
        playbackHostStopped = false;
        clipboardHostStopped = false;
        clipboardStopRebindAttempts = 0;
        microphoneRequested = false;
        microphoneBound = false;
        lastGrantedMicrophone = false;
        microphoneHostStopped = false;
        stopMicrophoneCapture();
        if (state.isInputReleased()) {
            // The state change restores the router and negotiates the granted channels once.
            state.takeLocalInput();
        } else {
            inputRouter.takeInput();
            if (bridge.isConnected() && !paused) syncLiveMediaGrants();
        }
    }

    /** True while the Activity is paused (for example while an external SAF picker is open). */
    public boolean isPaused() {
        return paused;
    }

    /** Requests a fresh IDR from the host and decoder on decode errors or surface changes. */
    public void requestKeyframe() {
        if (!bridge.isConnected() || !state.hasAttachment()) return;
        bridge.controlChannel("{\"op\":\"request_keyframe\"}");
    }

    /** Blanks video, stops playback and clipboard sync, and stops polling on Activity pause. */
    public void onPause() {
        paused = true;
        stopPollLoop();
        stopAgentPollLoop();
        failPendingPresentationOnInterruption();
        inputRouter.releaseHeldInput();
        webAuthnBridge.onBackground();
        // A file picker, a permission dialog or a new form of the screen. Leaving Work releases it.
        stopLiveMedia();
        if (boundPrimarySurface != null) boundPrimarySurface.setBlanked(true);
        if (presentation != null) {
            presentation.setBlanked(true);
            presentation.stop();
        }
    }

    /** The activity {@link Host#context} named was recreated while this session was paused; {@link #onResume} follows. */
    public void onHostRecreated() {
        Context context = host.context();
        if (presentation != null && context instanceof Activity) {
            presentation.moveTo((Activity) context);
        }
    }

    /** Restarts presentation and the media poll loop without starting a new session. */
    public void onResume() {
        if (released) return;
        paused = false;
        syncShortcutModeFromPreferences();
        if (projected && presentation != null) {
            presentation.start();
            presentation.updateVirtualDisplays(state.hasAttachment()
                    ? state.displays() : Collections.emptyList());
        }
        if (projected && host.primarySurfaceHost() != null) {
            bindPrimarySurfaceHost(host.primarySurfaceHost());
        }
        if (pendingClipboardFileOp != null && !state.matchesAttachment(pendingClipboardFileOp.identity)) {
            clearPendingClipboardFileOp();
        }
        boolean shouldAutoRestore = !manualInputReleased && releasedByFocusLoss
                && (focusRegainedWhilePaused || pendingClipboardFileOp != null);
        focusRegainedWhilePaused = false;
        if (shouldAutoRestore) {
            if (state.isInputReleased()) {
                takeInput();
            } else {
                releasedByFocusLoss = false;
            }
        }
        if (bridge.isConnected() && attachedTicket != null) {
            syncLiveMediaGrants();
            maybeFlushPendingClipboardFileOp();
            startPollLoop();
        } else if (projected && refreshStatusAfterTransitions) {
            state.refreshStatus();
        }
        if (projected && isWorkstationAgentOffered()) {
            refreshAgentStatus();
            startAgentPollLoop();
        }
    }

    /**
     * Refreshes the published surfaces and drains queued video frames, audio blocks and remote
     * clipboard updates into the live media components.
     */
    @NonNull
    public List<WorkSessionBridge.Surface> pollSurfaces() {
        if (!bridge.isConnected()) {
            surfaces = Collections.emptyList();
            if (attachedTicket != null) {
                handleTransportLoss();
                return surfaces;
            }
            drainFileEvents();
            return surfaces;
        }
        List<WorkSessionBridge.Surface> polled = bridge.pollSurfaces();
        if (!bridge.isConnected()) {
            surfaces = Collections.emptyList();
            if (attachedTicket != null) {
                handleTransportLoss();
                return surfaces;
            }
            drainFileEvents();
            return surfaces;
        }
        surfaces = polled == null ? Collections.<WorkSessionBridge.Surface>emptyList()
                : Collections.unmodifiableList(polled);
        syncExternalSurfaceIncarnations(surfaces);
        drainPollEvents();
        if (!bridge.isConnected()) {
            if (attachedTicket != null) handleTransportLoss();
            return Collections.emptyList();
        }
        if (!paused && !released) {
            syncLiveMediaGrants();
            maybeFlushPendingClipboardFileOp();
            if (webAuthnRequested) {
                try {
                    webAuthnBridge.poll();
                } catch (RuntimeException ignored) {
                    // A failing poll never crashes the Work UI loop.
                }
            }
            drainLiveMedia();
        }
        drainFileEvents();
        return surfaces;
    }

    private void syncExternalSurfaceIncarnations(@NonNull List<WorkSessionBridge.Surface> list) {
        if (presentation == null) return;
        for (WorkSessionBridge.Surface s : list) {
            if (s.isDisplay() && s.incarnation != 0) {
                presentation.setSurfaceIncarnation(s.displayId, s.incarnation);
            }
        }
    }

    private void handleTransportLoss() {
        handleTransportLoss(Collections.emptyList());
    }

    private void handleTransportLoss(@NonNull List<WorkSessionBridge.FileEvent> preDrained) {
        surfaces = Collections.emptyList();
        pendingSwitch = null;
        manualInputReleased = false;
        releasedByFocusLoss = false;
        focusRegainedWhilePaused = false;
        if (bridge.supportsReconnect()) stopLiveMediaToResume();
        else clearLiveMediaOnLoss();
        inputRouter.releaseHeldInput();
        if (bridge.supportsReconnect()) {
            stopPollLoop();
            attachedTicket = null;
            attachingTicket = null;
            attachedPhase = null;
            state.markTransportLost();
            for (WorkSessionBridge.FileEvent ev : preDrained) {
                handleFileEvent(ev);
            }
            drainFileEvents();
            surfaceRefreshAfterDetach();
            if (refreshStatusAfterTransitions) state.refreshStatus();
            return;
        }
        state.revokeAttachment();
        detachSession();
        for (WorkSessionBridge.FileEvent ev : preDrained) {
            handleFileEvent(ev);
        }
        surfaceRefreshAfterDetach();
        if (refreshStatusAfterTransitions) state.refreshStatus();
    }

    private java.util.ArrayList<WorkSessionBridge.FileEvent> drainFileEventsToList() {
        java.util.ArrayList<WorkSessionBridge.FileEvent> drained = new java.util.ArrayList<>();
        for (int i = 0; i < 64; i++) {
            WorkSessionBridge.FileEvent ev;
            try {
                ev = bridge.pollFileEvent();
            } catch (RuntimeException failure) {
                break;
            }
            if (ev == null) break;
            drained.add(ev);
        }
        return drained;
    }

    private void drainFileEvents() {
        for (WorkSessionBridge.FileEvent event : drainFileEventsToList()) {
            handleFileEvent(event);
        }
    }

    private void handleFileEvent(@NonNull WorkSessionBridge.FileEvent event) {
        if ("done".equals(event.state) && "download".equals(event.direction)) {
            PendingDownload download = pendingDownloads.remove(event.id);
            if (download == null) {
                // Late/post-cancel/post-detach native download "done" with no pending SAF target:
                // close any committed native fd and never fall through to claim "done" unverified.
                int orphanFd = bridge.takeCommittedDownloadFd(event.id);
                if (orphanFd >= 0) {
                    WorkFileStore.closeQuietly(fdAdopter.adopt(orphanFd));
                }
                return;
            }
            final boolean clipboardDownload = download.clipboard;
            if (released || download.resumable || !state.matchesAttachment(download.identity)
                    || !downloadAllowed(clipboardDownload)
                    || state.isTransferCancelled(event.id)) {
                // A stale or unconsented "done" must never auto-publish retained staging.
                int staleFd = bridge.takeCommittedDownloadFd(event.id);
                if (staleFd >= 0) {
                    WorkFileStore.closeQuietly(fdAdopter.adopt(staleFd));
                }
                WorkFileStore.deleteQuietly(download.staging);
                state.completeTransferPublication(event.id, false, true,
                        str("ws_err_download_aborted",
                                "Download was cancelled before saving."));
                return;
            }
            // Keep the download in a non-terminal "finishing" state until SAF publication and
            // destination verification succeed; never claim "done" prematurely.
            state.applyFileEvent(new WorkSessionBridge.FileEvent(
                    event.id, event.name, event.direction, "finishing",
                    event.bytesDone, event.totalBytes, null), clipboardDownload);
            {
                int rawFd = bridge.takeCommittedDownloadFd(event.id);
                ParcelFileDescriptor adopted = rawFd >= 0 ? fdAdopter.adopt(rawFd) : null;
                if (released || !state.matchesAttachment(download.identity)
                        || !downloadAllowed(clipboardDownload)
                        || state.isTransferCancelled(event.id)) {
                    WorkFileStore.closeQuietly(adopted);
                    WorkFileStore.deleteQuietly(download.staging);
                    state.completeTransferPublication(event.id, false, true,
                            str("ws_err_download_aborted",
                                    "Download was cancelled before saving."));
                    return;
                }
                if (bridge.requiresCommittedDownloadFd() && adopted == null) {
                    WorkFileStore.deleteQuietly(download.staging);
                    state.completeTransferPublication(event.id, false, false,
                            str("ws_err_download_fd_unavailable",
                                    "Verified native download handle was unavailable."));
                } else if (download.targetUri == null
                        || !WorkFileStore.isAuthorizedSafUri(download.targetUri)) {
                    WorkFileStore.closeQuietly(adopted);
                    WorkFileStore.deleteQuietly(download.staging);
                    state.completeTransferPublication(event.id, false, false,
                            str("ws_err_download_destination_unauthorized",
                                    "No authorized destination was selected for the downloaded file."));
                } else {
                    Uri target = download.targetUri;
                    File staging = download.staging;
                    long expectedSize = download.expectedSize;
                    WorkHostState.AttachmentIdentity identity = download.identity;
                    Context context = appContext;
                    ParcelFileDescriptor sourcePfd = adopted;
                    try {
                        worker.execute(() -> {
                            if (released || !state.matchesAttachment(identity)
                                    || !downloadAllowed(clipboardDownload)
                                    || state.isTransferCancelled(event.id)) {
                                WorkFileStore.closeQuietly(sourcePfd);
                                WorkFileStore.deleteQuietly(staging);
                                runOnMain(() -> state.completeTransferPublication(event.id,
                                        false, true,
                                        str("ws_err_download_aborted",
                                                "Download was cancelled before saving.")));
                                return;
                            }
                            boolean saved;
                            try {
                                if (context == null) {
                                    WorkFileStore.closeQuietly(sourcePfd);
                                    saved = false;
                                } else if (sourcePfd != null) {
                                    saved = WorkFileStore.publishDownloadFromFd(
                                            context, sourcePfd, target, expectedSize);
                                } else {
                                    saved = WorkFileStore.publishDownload(
                                            context, staging, target, expectedSize);
                                }
                            } finally {
                                WorkFileStore.deleteQuietly(staging);
                            }
                            runOnMain(() -> {
                                if (released || !state.matchesAttachment(identity)
                                        || !downloadAllowed(clipboardDownload)
                                        || state.isTransferCancelled(event.id)) {
                                    state.completeTransferPublication(event.id, false, true,
                                            str("ws_err_download_aborted",
                                                    "Download was cancelled before saving."));
                                    return;
                                }
                                state.completeTransferPublication(event.id, saved, false,
                                        saved ? null
                                                : str("ws_err_download_save_failed",
                                                        "Could not save the downloaded file."));
                            });
                        });
                    } catch (RejectedExecutionException rejected) {
                        WorkFileStore.closeQuietly(sourcePfd);
                        WorkFileStore.deleteQuietly(staging);
                        state.completeTransferPublication(event.id, false, false,
                                str("ws_err_download_save_failed",
                                        "Could not save the downloaded file."));
                    }
                }
            }
            return;
        }
        if ("resumable".equals(event.state)) {
            PendingDownload pausedDownload = pendingDownloads.get(event.id);
            boolean clipboard = false;
            if (pausedDownload != null) {
                pendingDownloads.put(event.id, pausedDownload.markResumable());
                clipboard = pausedDownload.clipboard;
            } else {
                PendingUpload upload = pendingUploads.get(event.id);
                clipboard = upload != null && upload.clipboard;
            }
            state.applyFileEvent(event, clipboard);
            return;
        }
        boolean clipboard = false;
        if ("done".equals(event.state)) {
            PendingUpload upload = pendingUploads.remove(event.id);
            if (upload != null) {
                clipboard = upload.clipboard;
                WorkFileStore.deleteQuietly(upload.staging);
            }
        } else if ("failed".equals(event.state) || "cancelled".equals(event.state)) {
            PendingDownload download = pendingDownloads.remove(event.id);
            if (download != null) {
                clipboard = download.clipboard;
                WorkFileStore.deleteQuietly(download.staging);
            }
            PendingUpload upload = pendingUploads.remove(event.id);
            if (upload != null) {
                clipboard = clipboard || upload.clipboard;
                WorkFileStore.deleteQuietly(upload.staging);
            }
        } else {
            PendingDownload download = pendingDownloads.get(event.id);
            if (download != null) clipboard = download.clipboard;
            PendingUpload upload = pendingUploads.get(event.id);
            if (upload != null) clipboard = clipboard || upload.clipboard;
        }
        if ("failed".equals(event.state) && "upload".equals(event.direction)
                && "upload_publication_failed".equals(event.message)) {
            state.applyFileEvent(new WorkSessionBridge.FileEvent(event.id, event.name,
                    event.direction, event.state, event.bytesDone, event.totalBytes,
                    str("ws_err_upload_publication_failed",
                            "The PC couldn’t save this file.")),
                    clipboard);
            return;
        }
        state.applyFileEvent(event, clipboard);
    }

    private void runOnMain(@NonNull Runnable action) {
        if (!autoPoll) {
            mainExecutor.execute(action);
            return;
        }
        Looper looper = Looper.getMainLooper();
        if (looper == null || Looper.myLooper() == looper) action.run();
        else mainExecutor.execute(action);
    }

    // ------------------------------------------------------------------
    // Shared-folder & clipboard file transfers (RWBN kind 11 / kind 7 / kind 8)
    // ------------------------------------------------------------------

    private String controlUnavailableMessage() {
        return str("ws_err_control_unavailable",
                "This PC can’t offer second desktop control right now.");
    }

    private String transferDeniedMessage(boolean upload, boolean clipboard) {
        if (!state.hasLiveControlAttachment()) return controlUnavailableMessage();
        if (clipboard) {
            if (upload) {
                if (!state.grants().canClipboardWrite()) {
                    return str("ws_err_clipboard_write_denied",
                            "“Write clipboard” is off for this device on the PC.");
                }
                return str("ws_err_files_write_denied",
                        "“Write files” is off for this device on the PC.");
            }
            if (!state.grants().canClipboardRead()) {
                return str("ws_err_clipboard_read_denied",
                        "“Read clipboard” is off for this device on the PC.");
            }
            return str("ws_err_files_read_denied",
                    "“Read files” is off for this device on the PC.");
        }
        return upload
                ? str("ws_err_files_write_denied",
                        "“Write files” is off for this device on the PC.")
                : str("ws_err_files_read_denied",
                        "“Read files” is off for this device on the PC.");
    }

    private boolean downloadAllowed(boolean clipboard) {
        return clipboard ? state.canAcceptClipboardFiles() : state.canReadFiles();
    }

    private boolean uploadAllowed(boolean clipboard) {
        return clipboard ? state.canSendClipboardFiles() : state.canWriteFiles();
    }

    private boolean resumeAllowed(boolean download, boolean clipboard) {
        if (!state.hasLiveControlAttachment()) return false;
        if (download) return downloadAllowed(clipboard);
        return uploadAllowed(clipboard);
    }

    private TransferOrigin captureOrigin(@NonNull WorkHostState.AttachmentIdentity identity) {
        return captureOrigin(identity, state.lastTicket());
    }

    private TransferOrigin captureOrigin(@NonNull WorkHostState.AttachmentIdentity identity,
                                         @Nullable NativeWorkstation.AttachmentTicket ticket) {
        WorkHostState.Grants grants = state.grants();
        boolean present = ticket != null && ticket.resumeBindingPresent;
        boolean valid = ticket != null && ticket.resumeBindingValid;
        String binding = valid ? ticket.resumeBinding : null;
        String tokenFingerprint = ticket != null && ticket.token != null
                && !ticket.token.isEmpty() ? fingerprintText(ticket.token) : "";
        return new TransferOrigin(identity.instanceId, state.hostPairingFingerprint(),
                identity.generation, identity.role, identity.scope, present, valid, binding,
                tokenFingerprint, grants);
    }

    /**
     * Rebinds every pending transfer and staged clipboard operation from the previous live
     * attachment identity to the confirmed replacement scope/binding without deleting staging.
     */
    private void rebindPendingStateForConfirmedSwitch(
            @NonNull WorkHostState.AttachmentIdentity previousIdentity,
            @NonNull WorkHostState.AttachmentIdentity updatedIdentity,
            @NonNull NativeWorkstation.AttachmentTicket ticket) {
        TransferOrigin nextOrigin = captureOrigin(updatedIdentity, ticket);
        for (Map.Entry<Long, PendingDownload> entry : pendingDownloads.entrySet()) {
            PendingDownload download = entry.getValue();
            if (!download.identity.equals(previousIdentity)) continue;
            entry.setValue(new PendingDownload(updatedIdentity, nextOrigin, download.name,
                    download.staging, download.targetUri, download.expectedSize,
                    download.resumable, download.clipboard));
        }
        for (Map.Entry<Long, PendingUpload> entry : pendingUploads.entrySet()) {
            PendingUpload upload = entry.getValue();
            if (!upload.identity.equals(previousIdentity)) continue;
            entry.setValue(upload.reboundTo(updatedIdentity, nextOrigin));
        }
        PendingClipboardFileOp clipboardOp = pendingClipboardFileOp;
        if (clipboardOp != null && clipboardOp.identity.equals(previousIdentity)) {
            pendingClipboardFileOp = new PendingClipboardFileOp(updatedIdentity,
                    clipboardOp.isUpload, clipboardOp.offer, clipboardOp.targetUri,
                    clipboardOp.name, clipboardOp.size, clipboardOp.sha256,
                    clipboardOp.stagingPath);
        }
    }

    private boolean originMatchesNewAttachment(@Nullable TransferOrigin origin,
                                              @NonNull WorkHostState.AttachmentIdentity current,
                                              @Nullable NativeWorkstation.AttachmentTicket ticket,
                                              boolean requireNewTicket) {
        if (origin == null || ticket == null || ticket.token == null || ticket.token.isEmpty()) {
            return false;
        }
        if (origin.instanceId != current.instanceId) return false;
        String hostFingerprint = state.hostPairingFingerprint();
        if (hostFingerprint.isEmpty() || !hostFingerprint.equals(origin.hostFingerprint)) {
            return false;
        }
        if (!"control".equals(origin.role) || !"control".equals(current.role)
                || !"control".equals(ticket.role)) return false;
        if (!origin.scope.equals(current.scope) || !origin.scope.equals(ticket.scope)) {
            return false;
        }
        if (ticket.generation != current.generation || ticket.generation == 0) return false;
        if (requireNewTicket) {
            if (!WorkHostState.continuationGeneration(origin.generation, current.generation)) {
                return false;
            }
        } else if (origin.generation != current.generation) {
            return false;
        }
        String tokenFingerprint = fingerprintText(ticket.token);
        if (tokenFingerprint.isEmpty()) return false;
        if (requireNewTicket) {
            if (tokenFingerprint.equals(origin.tokenFingerprint)) return false;
        } else if (!tokenFingerprint.equals(origin.tokenFingerprint)) {
            return false;
        }
        if (origin.bindingPresent != ticket.resumeBindingPresent) return false;
        if (origin.bindingPresent) {
            if (!origin.bindingValid || !ticket.resumeBindingValid
                    || !Objects.equals(origin.binding, ticket.resumeBinding)) {
                return false;
            }
        } else if (ticket.generation != origin.generation) {
            return false;
        }
        return grantsMatchOrigin(origin, state.grants());
    }

    private static boolean grantsMatchOrigin(TransferOrigin origin, WorkHostState.Grants current) {
        return origin.control == current.control
                && "control".equals(current.role)
                && origin.filesRead == current.filesRead
                && origin.filesWrite == current.filesWrite
                && origin.clipboardRead == current.clipboardRead
                && origin.clipboardWrite == current.clipboardWrite;
    }

    private static String fingerprintText(@NonNull String value) {
        try {
            byte[] digest = MessageDigest.getInstance("SHA-256")
                    .digest(value.getBytes(StandardCharsets.UTF_8));
            final char[] digits = "0123456789abcdef".toCharArray();
            char[] out = new char[digest.length * 2];
            for (int i = 0; i < digest.length; i++) {
                int b = digest[i] & 0xFF;
                out[i * 2] = digits[b >>> 4];
                out[i * 2 + 1] = digits[b & 0x0F];
            }
            return new String(out);
        } catch (java.security.NoSuchAlgorithmException unavailable) {
            return "";
        }
    }

    private void reconcilePendingTransfers(
            @Nullable WorkHostState.AttachmentIdentity identity,
            @Nullable NativeWorkstation.AttachmentTicket ticket) {
        if (identity == null) return;
        boolean continued = state.attachmentContinuedRetainedState(identity);
        TransferOrigin nextOrigin = captureOrigin(identity);
        java.util.Iterator<Map.Entry<Long, PendingDownload>> downloads =
                pendingDownloads.entrySet().iterator();
        while (downloads.hasNext()) {
            Map.Entry<Long, PendingDownload> entry = downloads.next();
            PendingDownload download = entry.getValue();
            if (continued && originMatchesNewAttachment(download.origin, identity, ticket, true)) {
                entry.setValue(new PendingDownload(identity, nextOrigin, download.name,
                        download.staging, download.targetUri, download.expectedSize,
                        true, download.clipboard));
            } else {
                WorkFileStore.deleteQuietly(download.staging);
                downloads.remove();
            }
        }
        java.util.Iterator<Map.Entry<Long, PendingUpload>> uploads =
                pendingUploads.entrySet().iterator();
        while (uploads.hasNext()) {
            Map.Entry<Long, PendingUpload> entry = uploads.next();
            PendingUpload upload = entry.getValue();
            if (continued && originMatchesNewAttachment(upload.origin, identity, ticket, true)) {
                entry.setValue(upload.reboundTo(identity, nextOrigin));
            } else {
                WorkFileStore.deleteQuietly(upload.staging);
                uploads.remove();
            }
        }
    }

    private void startDownload(long shareId, @NonNull NativeWorkstation.FileEntrySummary entry,
                               long policyRevision, @Nullable Uri targetUri) {
        WorkHostState.AttachmentIdentity identity = state.currentAttachmentIdentity();
        if (identity == null || !bridge.isConnected()) {
            host.onWorkError("download", new NativeApiException(
                    NativeApiException.Kind.UNAVAILABLE,
                    str("ws_err_download_needs_session",
                            "Connect to the second desktop to download files.")));
            return;
        }
        if (!state.canReadFiles()) {
            host.onWorkError("download", new NativeApiException(
                    NativeApiException.Kind.UNAVAILABLE,
                    transferDeniedMessage(false, false)));
            return;
        }
        if (targetUri == null || !WorkFileStore.isAuthorizedSafUri(targetUri)) {
            host.onWorkError("download", new NativeApiException(
                    NativeApiException.Kind.INVALID_ARGUMENT,
                    str("ws_err_download_choose_destination",
                            "Choose an authorized destination document before downloading.")));
            return;
        }
        Context context = appContext;
        File staging = context == null ? null : WorkFileStore.newDownloadStaging(context);
        if (staging == null) {
            host.onWorkError("download", new NativeApiException(
                    NativeApiException.Kind.UNAVAILABLE,
                    str("ws_err_file_storage_unavailable",
                            "Local staging storage is unavailable.")));
            return;
        }
        if (entry.sha256 == null || entry.sha256.isEmpty()) {
            WorkFileStore.deleteQuietly(staging);
            host.onWorkError("download", new NativeApiException(
                    NativeApiException.Kind.INVALID_ARGUMENT,
                    str("ws_err_download_integrity_missing",
                            "The host did not return file integrity metadata.")));
            return;
        }
        long id = nextTransferId.getAndIncrement();
        pendingDownloads.put(id, new PendingDownload(identity, captureOrigin(identity),
                entry.name, staging, targetUri, entry.size, false, false));
        // Wire contract: direct downloads bind share + entry_id as both source and destination.
        boolean started = bridge.beginDirectFile(id, "download", shareId, entry.entryId,
                entry.version, entry.entryId, entry.size, entry.sha256, policyRevision,
                staging.getAbsolutePath(), entry.name);
        if (!started) {
            pendingDownloads.remove(id);
            WorkFileStore.deleteQuietly(staging);
            host.onWorkError("download", new NativeApiException(
                    NativeApiException.Kind.UNAVAILABLE,
                    str("ws_err_direct_download_failed",
                            "Could not start the direct file download.")));
            return;
        }
        state.applyFileEvent(new WorkSessionBridge.FileEvent(id, entry.name, "download",
                "negotiating", 0, entry.size, null));
    }

    private void startUpload(@NonNull NativeWorkstation.PreparedUpload upload,
                             @NonNull String name, long size, @NonNull String sha256,
                             @NonNull String stagingPath) {
        final WorkHostState.AttachmentIdentity identity = state.currentAttachmentIdentity();
        final File staging = new File(stagingPath);
        if (identity == null || !bridge.isConnected()) {
            WorkFileStore.deleteQuietly(staging);
            host.onWorkError("upload", new NativeApiException(
                    NativeApiException.Kind.UNAVAILABLE,
                    str("ws_err_upload_needs_session",
                            "Connect to the second desktop to upload files.")));
            return;
        }
        if (!state.canWriteFiles()) {
            WorkFileStore.deleteQuietly(staging);
            host.onWorkError("upload", new NativeApiException(
                    NativeApiException.Kind.UNAVAILABLE,
                    transferDeniedMessage(true, false)));
            return;
        }
        final long id = nextTransferId.getAndIncrement();
        pendingUploads.put(id, new PendingUpload(identity, captureOrigin(identity), staging,
                false));
        state.applyFileEvent(new WorkSessionBridge.FileEvent(id, name, "upload",
                "negotiating", 0, size, null));
        try {
            // Native upload negotiation verifies the staged file's SHA-256 digest before sending,
            // so always run it on the background worker rather than blocking the UI thread.
            worker.execute(() -> {
                if (isTransferCancelledOrCancelling(id)) {
                    runOnMain(() -> discardPendingUpload(id, staging));
                    return;
                }
                if (released || !state.matchesAttachment(identity) || !bridge.isConnected()) {
                    runOnMain(() -> failPendingUpload(id, identity, name, size, staging,
                            str("ws_err_upload_needs_session",
                                    "Connect to the second desktop to upload files.")));
                    return;
                }
                if (!state.canWriteFiles()) {
                    final String failure = transferDeniedMessage(true, false);
                    runOnMain(() -> failPendingUpload(id, identity, name, size, staging,
                            failure));
                    return;
                }
                boolean started;
                try {
                    // Wire contract: direct uploads use the PreparedUpload reservation ids verbatim.
                    started = bridge.beginDirectFile(id, "upload", upload.shareId, upload.sourceId,
                            upload.version, upload.destinationId, size, sha256,
                            upload.policyRevision, stagingPath, name);
                } catch (RuntimeException failure) {
                    started = false;
                }
                if (!started) {
                    runOnMain(() -> {
                        if (isTransferCancelledOrCancelling(id)) {
                            discardPendingUpload(id, staging);
                        } else {
                            failPendingUpload(id, identity, name, size, staging,
                                    str("ws_err_direct_upload_failed",
                                            "Could not start the direct file upload."));
                        }
                    });
                    return;
                }
                runOnMain(() -> {
                    if (released || !state.matchesAttachment(identity)
                            || !pendingUploads.containsKey(id) || !state.canWriteFiles()) {
                        cancelNativeTransfer(id);
                        PendingUpload removed = pendingUploads.remove(id);
                        WorkFileStore.deleteQuietly(removed != null ? removed.staging : staging);
                        if (removed != null && !released && state.matchesAttachment(identity)
                                && !state.canWriteFiles()) {
                            String msg = transferDeniedMessage(true, false);
                            state.applyFileEvent(new WorkSessionBridge.FileEvent(id, name,
                                    "upload", "failed", 0, size, msg), false);
                            host.onWorkError("upload", new NativeApiException(
                                    NativeApiException.Kind.UNAVAILABLE, msg));
                        }
                    }
                });
            });
        } catch (RejectedExecutionException rejected) {
            failPendingUpload(id, identity, name, size, staging,
                    str("ws_err_direct_upload_failed",
                            "Could not start the direct file upload."));
        }
    }

    private void failPendingUpload(long id, @NonNull WorkHostState.AttachmentIdentity identity,
                                   @NonNull String name, long size, @NonNull File staging,
                                   @NonNull String message) {
        PendingUpload removed = pendingUploads.remove(id);
        WorkFileStore.deleteQuietly(removed != null ? removed.staging : staging);
        if (removed == null || released || !state.matchesAttachment(identity)) return;
        state.applyFileEvent(new WorkSessionBridge.FileEvent(id, name, "upload",
                "failed", 0, size, message));
        host.onWorkError("upload", new NativeApiException(
                NativeApiException.Kind.UNAVAILABLE, message));
    }

    private boolean startClipboardFileDownload(@NonNull WorkHostState.FileOffer offer,
                                               @Nullable Uri targetUri) {
        WorkHostState.AttachmentIdentity identity = state.currentAttachmentIdentity();
        if (identity == null || !bridge.isConnected()) {
            host.onWorkError("file offer", new NativeApiException(
                    NativeApiException.Kind.UNAVAILABLE,
                    str("ws_err_clipboard_download_needs_session",
                            "Connect to the second desktop to download files from the clipboard.")));
            return false;
        }
        if (!state.canAcceptClipboardFiles()) {
            host.onWorkError("file offer", new NativeApiException(
                    NativeApiException.Kind.UNAVAILABLE,
                    transferDeniedMessage(false, true)));
            return false;
        }
        if (targetUri == null || !WorkFileStore.isAuthorizedSafUri(targetUri)) {
            host.onWorkError("file offer", new NativeApiException(
                    NativeApiException.Kind.INVALID_ARGUMENT,
                    str("ws_err_download_choose_destination",
                            "Choose an authorized destination document before downloading.")));
            return false;
        }
        if (offer.shareId == 0 || offer.sourceId == 0 || offer.version == 0
                || offer.sha256 == null || offer.sha256.isEmpty()) {
            host.onWorkError("file offer", new NativeApiException(
                    NativeApiException.Kind.INVALID_ARGUMENT,
                    str("ws_err_clipboard_offer_metadata_missing",
                            "The clipboard file offer is missing host file metadata.")));
            return false;
        }
        if (!canDispatchClipboardFileNow(false)) {
            replacePendingClipboardFileOp(
                    PendingClipboardFileOp.download(identity, offer, targetUri));
            if (!paused) {
                if (state.isInputReleased() && !manualInputReleased) {
                    takeInput();
                } else {
                    syncLiveMediaGrants();
                }
                maybeFlushPendingClipboardFileOp();
            }
            return true;
        }
        return dispatchClipboardFileDownloadNow(identity, offer, targetUri);
    }

    private boolean dispatchClipboardFileDownloadNow(
            @NonNull WorkHostState.AttachmentIdentity identity,
            @NonNull WorkHostState.FileOffer offer,
            @NonNull Uri targetUri) {
        if (released || paused || !state.matchesAttachment(identity) || !bridge.isConnected()) {
            return false;
        }
        if (!state.canAcceptClipboardFiles()) {
            host.onWorkError("file offer", new NativeApiException(
                    NativeApiException.Kind.UNAVAILABLE,
                    transferDeniedMessage(false, true)));
            return false;
        }
        Context context = appContext;
        File staging = context == null ? null : WorkFileStore.newDownloadStaging(context);
        if (staging == null) {
            host.onWorkError("file offer", new NativeApiException(
                    NativeApiException.Kind.UNAVAILABLE,
                    str("ws_err_file_storage_unavailable", "Local staging storage is unavailable.")));
            return false;
        }
        long id = nextTransferId.getAndIncrement();
        pendingDownloads.put(id, new PendingDownload(identity, captureOrigin(identity),
                offer.name, staging, targetUri, offer.sizeBytes, false, true));
        // Wire contract (RWBN kind 7): clipboard download sets destination_id = entry.source.
        boolean started = bridge.beginClipboardFile(id, "download", offer.shareId, offer.sourceId,
                offer.version, offer.sourceId, offer.sizeBytes, offer.sha256,
                staging.getAbsolutePath(), offer.name);
        if (!started) {
            pendingDownloads.remove(id);
            WorkFileStore.deleteQuietly(staging);
            host.onWorkError("file offer", new NativeApiException(
                    NativeApiException.Kind.UNAVAILABLE,
                    str("ws_err_clipboard_file_failed",
                            "Could not start the clipboard file download.")));
            return false;
        }
        state.applyFileEvent(new WorkSessionBridge.FileEvent(id, offer.name, "download",
                "negotiating", 0, offer.sizeBytes, null), true);
        return true;
    }

    private boolean startClipboardFileUpload(@NonNull String name, long size, @NonNull String sha256,
                                             @NonNull String stagingPath) {
        WorkHostState.AttachmentIdentity identity = state.currentAttachmentIdentity();
        File staging = new File(stagingPath);
        if (identity == null || !bridge.isConnected()) {
            WorkFileStore.deleteQuietly(staging);
            host.onWorkError("clipboard upload", new NativeApiException(
                    NativeApiException.Kind.UNAVAILABLE,
                    str("ws_err_clipboard_upload_needs_session",
                            "Connect to the second desktop to upload files from the clipboard.")));
            return false;
        }
        if (!state.canSendClipboardFiles()) {
            WorkFileStore.deleteQuietly(staging);
            host.onWorkError("clipboard upload", new NativeApiException(
                    NativeApiException.Kind.UNAVAILABLE,
                    transferDeniedMessage(true, true)));
            return false;
        }
        if (!canDispatchClipboardFileNow(true)) {
            replacePendingClipboardFileOp(
                    PendingClipboardFileOp.upload(identity, name, size, sha256, stagingPath));
            if (!paused) {
                if (state.isInputReleased() && !manualInputReleased) {
                    takeInput();
                } else {
                    syncLiveMediaGrants();
                }
                maybeFlushPendingClipboardFileOp();
            }
            return true;
        }
        return dispatchClipboardFileUploadNow(identity, name, size, sha256, stagingPath);
    }

    private boolean dispatchClipboardFileUploadNow(
            @NonNull WorkHostState.AttachmentIdentity identity,
            @NonNull String name, long size, @NonNull String sha256,
            @NonNull String stagingPath) {
        final File staging = new File(stagingPath);
        if (released || paused || !state.matchesAttachment(identity) || !bridge.isConnected()) {
            WorkFileStore.deleteQuietly(staging);
            return false;
        }
        if (!state.canSendClipboardFiles()) {
            WorkFileStore.deleteQuietly(staging);
            String msg = transferDeniedMessage(true, true);
            host.onWorkError("clipboard upload", new NativeApiException(
                    NativeApiException.Kind.UNAVAILABLE, msg));
            return false;
        }
        final long id = nextTransferId.getAndIncrement();
        final WorkSessionBridge.ClipboardFileEntry announced =
                new WorkSessionBridge.ClipboardFileEntry(1L, id, 1L, size, sha256, name);
        pendingUploads.put(id, new PendingUpload(identity, captureOrigin(identity), staging,
                true));
        state.applyFileEvent(new WorkSessionBridge.FileEvent(id, name, "upload",
                "negotiating", 0, size, null), true);
        try {
            // Verify/announce/negotiate off the UI thread so SHA-256 verification never stalls UI.
            worker.execute(() -> {
                if (isTransferCancelledOrCancelling(id)) {
                    runOnMain(() -> discardPendingUpload(id, staging));
                    return;
                }
                if (!workerFileAllowed(id, identity, true, true)) {
                    final String failure = (released || !state.matchesAttachment(identity)
                            || !bridge.isConnected())
                            ? str("ws_err_clipboard_upload_needs_session",
                                    "Connect to the second desktop to upload files from the clipboard.")
                            : transferDeniedMessage(true, true);
                    runOnMain(() -> failPendingClipboardUpload(id, identity, name, size, staging,
                            failure));
                    return;
                }
                boolean prepared;
                try {
                    prepared = bridge.prepareClipboardUpload(id, 1L, id, 1L, 1L, size,
                            sha256, stagingPath, name);
                } catch (RuntimeException failure) {
                    prepared = false;
                }
                if (!prepared) {
                    runOnMain(() -> {
                        if (isTransferCancelledOrCancelling(id)) {
                            discardPendingUpload(id, staging);
                        } else {
                            failPendingClipboardUpload(id, identity, name, size, staging,
                                    str("ws_err_clipboard_upload_start_failed",
                                            "Could not start the clipboard file upload."));
                        }
                    });
                    return;
                }
                if (!workerFileAllowed(id, identity, true, true)) {
                    final String failure = (released || !state.matchesAttachment(identity)
                            || !bridge.isConnected())
                            ? str("ws_err_clipboard_upload_needs_session",
                                    "Connect to the second desktop to upload files from the clipboard.")
                            : transferDeniedMessage(true, true);
                    runOnMain(() -> failPreparedClipboardUpload(id, identity, name, size, staging,
                            failure));
                    return;
                }
                boolean announcedOk;
                try {
                    announcedOk = bridge.copyClipboardFiles(Collections.singletonList(announced));
                } catch (RuntimeException failure) {
                    announcedOk = false;
                }
                if (!announcedOk) {
                    runOnMain(() -> failPreparedClipboardUpload(id, identity, name, size, staging,
                            str("ws_err_clipboard_upload_announce_failed",
                                    "Could not announce the clipboard file to the host.")));
                    return;
                }
                if (!workerFileAllowed(id, identity, true, true)) {
                    final String failure = (released || !state.matchesAttachment(identity)
                            || !bridge.isConnected())
                            ? str("ws_err_clipboard_upload_needs_session",
                                    "Connect to the second desktop to upload files from the clipboard.")
                            : transferDeniedMessage(true, true);
                    runOnMain(() -> failPreparedClipboardUpload(id, identity, name, size, staging,
                            failure));
                    return;
                }
                boolean started;
                try {
                    // Wire contract (RWBN kind 7): clipboard upload sets destination_id = 1.
                    started = bridge.beginClipboardFile(id, "upload", 1L, id, 1L, 1L, size, sha256,
                            stagingPath, name);
                } catch (RuntimeException failure) {
                    started = false;
                }
                if (!started) {
                    runOnMain(() -> failPreparedClipboardUpload(id, identity, name, size, staging,
                            str("ws_err_clipboard_upload_start_failed",
                                    "Could not start the clipboard file upload.")));
                    return;
                }
                runOnMain(() -> {
                    boolean allowed = !released && state.matchesAttachment(identity)
                            && pendingUploads.containsKey(id) && state.canSendClipboardFiles();
                    if (!allowed) {
                        if (!isTransferCancelledOrCancelling(id)) {
                            cancelNativeTransfer(id);
                        }
                        PendingUpload removed = pendingUploads.remove(id);
                        WorkFileStore.deleteQuietly(removed != null ? removed.staging : staging);
                        if (removed != null && !released && state.matchesAttachment(identity)
                                && !state.canSendClipboardFiles()) {
                            String msg = transferDeniedMessage(true, true);
                            state.applyFileEvent(new WorkSessionBridge.FileEvent(id, name,
                                    "upload", "failed", 0, size, msg), true);
                            host.onWorkError("clipboard upload", new NativeApiException(
                                    NativeApiException.Kind.UNAVAILABLE, msg));
                        }
                    }
                });
            });
            return true;
        } catch (RejectedExecutionException rejected) {
            failPendingClipboardUpload(id, identity, name, size, staging,
                    str("ws_err_clipboard_upload_start_failed",
                            "Could not start the clipboard file upload."));
            return false;
        }
    }

    /**
     * Cancels any native clipboard-upload preparation before Java removes its staging
     * file, without re-cancelling an operation the user already cancelled.
     */
    private void failPreparedClipboardUpload(long id,
                                             @NonNull WorkHostState.AttachmentIdentity identity,
                                             @NonNull String name, long size,
                                             @NonNull File staging, @NonNull String message) {
        if (isTransferCancelledOrCancelling(id)) {
            discardPendingUpload(id, staging);
            return;
        }
        cancelNativeTransfer(id);
        failPendingClipboardUpload(id, identity, name, size, staging, message);
    }

    private void failPendingClipboardUpload(long id,
                                            @NonNull WorkHostState.AttachmentIdentity identity,
                                            @NonNull String name, long size,
                                            @NonNull File staging, @NonNull String message) {
        PendingUpload removed = pendingUploads.remove(id);
        WorkFileStore.deleteQuietly(removed != null ? removed.staging : staging);
        if (removed == null || released || !state.matchesAttachment(identity)) return;
        state.applyFileEvent(new WorkSessionBridge.FileEvent(id, name, "upload",
                "failed", 0, size, message), true);
        host.onWorkError("clipboard upload", new NativeApiException(
                NativeApiException.Kind.UNAVAILABLE, message));
    }

    private boolean canDispatchClipboardFileNow(boolean upload) {
        if (released || paused || !bridge.isConnected() || state.isInputReleased()) return false;
        if (upload ? !state.canSendClipboardFiles() : !state.canAcceptClipboardFiles()) {
            return false;
        }
        if (bridge.isNegotiationInFlight()) return false;
        return upload ? bridge.isClipboardFilesWriteLive() : bridge.isClipboardFilesReadLive();
    }

    private void replacePendingClipboardFileOp(@NonNull PendingClipboardFileOp next) {
        clearPendingClipboardFileOp();
        pendingClipboardFileOp = next;
    }

    private void clearPendingClipboardFileOp() {
        PendingClipboardFileOp old = pendingClipboardFileOp;
        pendingClipboardFileOp = null;
        if (old != null && old.stagingPath != null) {
            WorkFileStore.deleteQuietly(new File(old.stagingPath));
        }
    }

    private boolean hasActiveClipboardFileTransfer(boolean upload) {
        if (upload) {
            for (PendingUpload item : pendingUploads.values()) {
                if (item.clipboard && state.matchesAttachment(item.identity)) return true;
            }
            return false;
        }
        for (PendingDownload item : pendingDownloads.values()) {
            if (item.clipboard && state.matchesAttachment(item.identity)) return true;
        }
        return false;
    }

    private void maybeFlushPendingClipboardFileOp() {
        if (flushingClipboardFileOp) return;
        PendingClipboardFileOp pending = pendingClipboardFileOp;
        if (pending == null) return;
        if (released || !state.matchesAttachment(pending.identity)) {
            clearPendingClipboardFileOp();
            return;
        }
        boolean allowed = pending.isUpload
                ? state.canSendClipboardFiles() : state.canAcceptClipboardFiles();
        if (!allowed) {
            String msg = transferDeniedMessage(pending.isUpload, true);
            clearPendingClipboardFileOp();
            state.failLocal(pending.isUpload ? "clipboard upload" : "file offer", msg);
            return;
        }
        if (paused || !bridge.isConnected() || state.isInputReleased()) return;
        if (!canDispatchClipboardFileNow(pending.isUpload)) return;
        flushingClipboardFileOp = true;
        try {
            // Keep pendingClipboardFileOp populated across state.applyFileEvent() inside dispatch
            // so synchronous grant refreshes never stop the clipboard-file route before upload
            // announcement/negotiation runs even when text clipboard is disabled.
            if (pending.isUpload) {
                if (pending.name != null && pending.sha256 != null && pending.stagingPath != null) {
                    dispatchClipboardFileUploadNow(pending.identity, pending.name, pending.size,
                            pending.sha256, pending.stagingPath);
                }
            } else if (pending.offer != null && pending.targetUri != null) {
                dispatchClipboardFileDownloadNow(pending.identity, pending.offer, pending.targetUri);
            }
            if (pendingClipboardFileOp == pending) {
                pendingClipboardFileOp = null;
            }
        } finally {
            flushingClipboardFileOp = false;
        }
    }

    void resumeFileTransfer(long transferId) {
        final WorkHostState.AttachmentIdentity current = state.currentAttachmentIdentity();
        if (!bridge.isConnected() || !state.hasAttachment() || current == null) {
            String msg = str("ws_err_resume_needs_session",
                    "Connect to the second desktop to resume your download.");
            state.clearResumeNegotiation(transferId, true, msg);
            host.onWorkError("file transfer", new NativeApiException(
                    NativeApiException.Kind.UNAVAILABLE, msg));
            return;
        }
        if (!state.hasLiveControlAttachment()) {
            String msg = controlUnavailableMessage();
            state.clearResumeNegotiation(transferId, true, msg);
            host.onWorkError("file transfer", new NativeApiException(
                    NativeApiException.Kind.UNAVAILABLE, msg));
            return;
        }
        final NativeWorkstation.AttachmentTicket currentTicket = state.lastTicket();
        final PendingDownload pendingDownload = pendingDownloads.get(transferId);
        final PendingUpload pendingUpload = pendingUploads.get(transferId);
        boolean transferIsDownload = false;
        String idString = Long.toUnsignedString(transferId);
        for (WorkHostState.FileTransfer item : state.transfers()) {
            if (idString.equals(item.id)) {
                transferIsDownload = "download".equals(item.direction)
                        || "incoming".equals(item.direction);
                break;
            }
        }
        final boolean downloadTransfer = transferIsDownload;
        final boolean clipboardTransfer = pendingDownload != null
                ? pendingDownload.clipboard : pendingUpload != null && pendingUpload.clipboard;
        if (!resumeAllowed(downloadTransfer, clipboardTransfer)) {
            String msg = transferDeniedMessage(!downloadTransfer, clipboardTransfer);
            state.clearResumeNegotiation(transferId, true, msg);
            host.onWorkError("file transfer", new NativeApiException(
                    NativeApiException.Kind.UNAVAILABLE, msg));
            return;
        }
        if (transferIsDownload && pendingDownload == null) {
            cancelNativeTransfer(transferId);
            String msg = str("ws_err_resume_missing_destination",
                    "Download cannot resume without its local destination binding.");
            state.clearResumeNegotiation(transferId, false, msg);
            host.onWorkError("file transfer", new NativeApiException(
                    NativeApiException.Kind.UNAVAILABLE, msg));
            return;
        }
        if (pendingDownload != null) {
            boolean continuous = pendingDownload.resumable
                    && state.matchesAttachment(pendingDownload.identity)
                    && originMatchesNewAttachment(pendingDownload.origin, current,
                            currentTicket, false)
                    && pendingDownload.staging != null
                    && pendingDownload.staging.isFile()
                    && WorkFileStore.isAuthorizedSafUri(pendingDownload.targetUri);
            if (!continuous) {
                cancelNativeTransfer(transferId);
                pendingDownloads.remove(transferId);
                WorkFileStore.deleteQuietly(pendingDownload.staging);
                String msg = str("ws_err_resume_different_session",
                        "Resume this transfer in the second desktop session where you started it.");
                state.clearResumeNegotiation(transferId, false, msg);
                host.onWorkError("file transfer", new NativeApiException(
                        NativeApiException.Kind.UNAVAILABLE, msg));
                return;
            }
        }
        if (pendingUpload != null) {
            boolean continuous = state.matchesAttachment(pendingUpload.identity)
                    && originMatchesNewAttachment(pendingUpload.origin, current,
                            currentTicket, false)
                    && pendingUpload.staging != null && pendingUpload.staging.isFile();
            if (!continuous) {
                cancelNativeTransfer(transferId);
                pendingUploads.remove(transferId);
                WorkFileStore.deleteQuietly(pendingUpload.staging);
                String msg = str("ws_err_resume_different_session",
                        "Resume this transfer in the second desktop session where you started it.");
                state.clearResumeNegotiation(transferId, false, msg);
                host.onWorkError("file transfer", new NativeApiException(
                        NativeApiException.Kind.UNAVAILABLE, msg));
                return;
            }
        }
        try {
            worker.execute(() -> {
                if (released || !state.matchesAttachment(current) || !bridge.isConnected()) {
                    runOnMain(() -> {
                        if (!released && state.matchesAttachment(current)) {
                            String msg = str("ws_err_resume_needs_session",
                                    "Connect to the second desktop to resume your download.");
                            state.clearResumeNegotiation(transferId, true, msg);
                            host.onWorkError("file transfer", new NativeApiException(
                                    NativeApiException.Kind.UNAVAILABLE, msg));
                        }
                    });
                    return;
                }
                if (!resumeAllowed(downloadTransfer, clipboardTransfer)) {
                    final String msg = transferDeniedMessage(!downloadTransfer,
                            clipboardTransfer);
                    runOnMain(() -> {
                        if (!released && state.matchesAttachment(current)) {
                            state.clearResumeNegotiation(transferId, true, msg);
                            host.onWorkError("file transfer", new NativeApiException(
                                    NativeApiException.Kind.UNAVAILABLE, msg));
                        }
                    });
                    return;
                }
                boolean resumed;
                try {
                    resumed = bridge.beginResumeFile(transferId);
                } catch (RuntimeException failure) {
                    resumed = false;
                }
                final boolean succeeded = resumed;
                runOnMain(() -> {
                    if (released || !state.matchesAttachment(current)
                            || !resumeAllowed(downloadTransfer, clipboardTransfer)) {
                        // Never cancel a newer attachment's transfer from a stale callback.
                        if (succeeded && !released && state.matchesAttachment(current)) {
                            cancelNativeTransfer(transferId);
                        }
                        if (!released && state.matchesAttachment(current)
                                && !resumeAllowed(downloadTransfer, clipboardTransfer)) {
                            String msg = transferDeniedMessage(!downloadTransfer,
                                    clipboardTransfer);
                            state.clearResumeNegotiation(transferId, true, msg);
                            host.onWorkError("file transfer", new NativeApiException(
                                    NativeApiException.Kind.UNAVAILABLE, msg));
                        }
                        return;
                    }
                    if (!succeeded) {
                        drainFileEvents();
                        String resumeErr = str("ws_err_transfer_resume_failed",
                                "Could not resume the file transfer.");
                        state.clearResumeNegotiation(transferId, true, resumeErr);
                        host.onWorkError("file transfer", new NativeApiException(
                                NativeApiException.Kind.UNAVAILABLE, resumeErr));
                        return;
                    }
                    PendingDownload liveDownload = pendingDownloads.get(transferId);
                    if (liveDownload != null) {
                        pendingDownloads.put(transferId, liveDownload.reboundTo(current,
                                captureOrigin(current)));
                    }
                });
            });
        } catch (RejectedExecutionException rejected) {
            String resumeErr = str("ws_err_transfer_resume_failed",
                    "Could not resume the file transfer.");
            state.clearResumeNegotiation(transferId, true, resumeErr);
            host.onWorkError("file transfer", new NativeApiException(
                    NativeApiException.Kind.UNAVAILABLE, resumeErr));
        }
    }

    void cancelFileTransfer(long transferId) {
        cancelNativeTransfer(transferId);
        PendingDownload download = pendingDownloads.remove(transferId);
        if (download != null) WorkFileStore.deleteQuietly(download.staging);
        PendingUpload upload = pendingUploads.remove(transferId);
        if (upload != null) WorkFileStore.deleteQuietly(upload.staging);
        if (!bridge.isConnected() && attachedTicket != null) {
            // Cancelling an active host-side transfer retires the single-slot TLS transport.
            handleTransportLoss();
        }
    }

    /** Alias for {@link #pollSurfaces()} used by the live poll loop and tests. */
    public void pollLive() {
        pollSurfaces();
    }

    /** Test/preview seam for replacing the platform microphone capture. */
    void setMicrophoneCaptureForTest(@Nullable WorkMicrophoneCapture capture) {
        microphoneCapture = capture;
    }

    private boolean microphoneAllowed() {
        return state.supportsMicrophone()
                && state.grants().hasPeripheral("microphone")
                && state.isPeripheralClassEnabled("microphone")
                && microphoneCapture != null
                && microphoneCapture.canStart();
    }

    private void sendMicrophoneBlock(@NonNull short[] pcm) {
        long activeGen = boundMicGeneration;
        WorkMicrophoneCapture capture = microphoneCapture;
        if (activeGen == 0 || capture == null || capture.captureGeneration() != activeGen) return;
        if (!microphoneBound || !bridge.isConnected() || state.isInputReleased()) return;
        if (!microphoneAllowed()) return;
        bridge.sendMicrophonePcm(pcm);
    }

    private void stopMicrophoneCapture() {
        boundMicGeneration = 0;
        WorkMicrophoneCapture capture = microphoneCapture;
        if (capture != null && capture.isActive()) capture.stop();
        if (state.isMicrophoneActive()) state.setMicrophoneActive(false);
    }

    private void syncBridgeCapabilities() {
        boolean tabletGranted = state.grants().control
                && state.supportsPenInput()
                && state.grants().hasPeripheral("tablet")
                && state.isPeripheralClassEnabled("tablet");
        bridge.setCapabilities(state.supportsSecurityKeys(), state.supportsWheelInput(),
                state.supportsPenInput(), state.supportsClipboardImages(),
                state.supportsFilesDownload(), state.supportsFileCancel(), state.supportsMultiApp(),
                state.supportsMicrophone(), state.supportsDesktopPresentation(),
                state.supportsWindowEnd(), tabletGranted);
    }

    private void drainPollEvents() {
        observePollEvent(bridge.lastPollEvent(), null);
        if (bridge.lastRequestKeyframe()) {
            requestKeyframe();
        }
        for (int i = 0; i < MAX_EVENTS_PER_POLL; i++) {
            String nextEvent;
            try {
                nextEvent = bridge.pollTransportEvent();
            } catch (RuntimeException failure) {
                break;
            }
            if (nextEvent == null || "none".equals(nextEvent)) break;
            observePollEvent(nextEvent, null);
            if (bridge.lastRequestKeyframe()) {
                requestKeyframe();
            }
            if ("connection_lost".equals(nextEvent) || !bridge.isConnected()) break;
        }
    }

    // A reply can wait on the main queue across a later switch, including one of the same kind.
    private record PollEvent(String name, String service, long request, boolean workspace) { }

    private void observePollEvent(@Nullable String event, @Nullable List<PollEvent> deferred) {
        if (event == null || "none".equals(event) || "video".equals(event)) return;
        String service = bridge.lastPollService();
        // Playback and clipboard payloads have their own drains. A WebAuthn message needs the UI.
        if ("received".equals(event) && !"webauthn".equals(service)) return;
        // Native revocation clears its queues, but the codec and AudioTrack can still
        // own pending output. Retire that output before this or any later poll drains
        // it. A delayed UI callback must never clear a newly enabled sink.
        if ("stopped".equals(event) || "refused".equals(event)) {
            if ("video".equals(service)) {
                videoHostStopped = true;
                videoDecoder.clear();
            } else if ("playback".equals(service)) {
                playbackHostStopped = true;
                audioPlayer.clear();
            }
        } else if ("video_bound".equals(event)) {
            videoHostStopped = false;
        } else if ("video_waiting".equals(event) && bridge.isNoWindowOpen()
                && !videoDecoder.isBlanked()) {
            videoDecoder.clear();
        }
        PollEvent poll = new PollEvent(event, service, bridge.lastPresentationRequest(),
                bridge.isVideoWorkspace());
        if (deferred == null) handleSinglePollEvent(poll);
        else deferred.add(poll);
    }

    private void handleSinglePollEvent(PollEvent poll) {
        String event = poll.name;
        String service = poll.service;
        PresentationSwitch change = pendingSwitch;
        boolean answersSwitch = change != null && change.request != 0 && poll.request == change.request;
        if ("video_bound".equals(event)) {
            videoRequested = true;
            videoBound = true;
            // Installing a new VideoLease retires prior input/playback/clipboard consents on host.
            inputRequested = false;
            playbackRequested = false;
            clipboardRequested = false;
            clipboardHostStopped = false;
            clipboardStopRebindAttempts = 0;
            lastClipboardRead = false;
            lastClipboardWrite = false;
            lastClipboardFilesRead = false;
            lastClipboardFilesWrite = false;
            microphoneRequested = false;
            microphoneBound = false;
            stopMicrophoneCapture();
            webAuthnRequested = false;
            if (answersSwitch) resolvePendingPresentationOnVideoBound(change, poll.workspace);
            return;
        }
        if ("video_retrying".equals(event)) {
            videoBound = false;
            if (answersSwitch) failPendingPresentationOnInterruption();
            return;
        }
        if ("video_waiting".equals(event)) {
            // The host has no new picture yet. The native session asks again on its own, and
            // sound, clipboard and files go on.
            inputRequested = false;
            if (answersSwitch) failPendingPresentationOnInterruption();
            return;
        }
        if ("bound".equals(event) && "input".equals(service)) {
            inputRequested = true;
        }
        if ("bound".equals(event) && "clipboard".equals(service)) {
            clipboardHostStopped = false;
            clipboardStopRebindAttempts = 0;
        }
        boolean isStopped = "stopped".equals(event);
        boolean isRefused = "refused".equals(event);
        if ((isStopped || isRefused) && "video".equals(service)) {
            videoRequested = false;
            videoBound = false;
            if (answersSwitch) failPendingPresentationOnInterruption();
        }
        if ((isStopped || isRefused) && "input".equals(service)) {
            // The native session let go of everything on the PC and says when to ask again. What is
            // held down here stays. An emergency release would also stop sound and clipboard.
            // A stop for a request from before release can arrive while a new one waits its turn.
            if (inputRequested) pendingInputRestore = null;
            inputRequested = false;
        }
        if ("bound".equals(event) && "microphone".equals(service)) {
            microphoneBound = true;
        }
        if ((isStopped || isRefused) && "microphone".equals(service)) {
            microphoneBound = false;
            microphoneRequested = false;
            microphoneHostStopped = true;
            stopMicrophoneCapture();
        }
        if ((isStopped || isRefused) && "clipboard".equals(service)) {
            // Stopped is also the answer to our own pause; without the permission the next sync clears.
            if (isRefused) clipboardBridge.detach();
            else clipboardBridge.pause();
            clipboardRequested = false;
            lastClipboardRead = false;
            lastClipboardWrite = false;
            lastClipboardFilesRead = false;
            lastClipboardFilesWrite = false;
            if (isRefused) {
                clipboardHostStopped = true;
            } else {
                clipboardStopRebindAttempts++;
                if (clipboardStopRebindAttempts > MAX_CLIPBOARD_STOP_REBIND_ATTEMPTS) {
                    clipboardHostStopped = true;
                }
            }
        }
        if ((isStopped || isRefused) && "webauthn".equals(service)) {
            webAuthnBridge.onConnectionLost();
            webAuthnRequested = false;
            webAuthnHostStopped = true;
        }
    }

    /** Names the side Work's picture fails on and what helps. */
    @Nullable
    private String whyBlank(@Nullable String noPicture, boolean noWindow) {
        if ("refused".equals(noPicture)) {
            return str("ws_no_picture_refused", "The PC can’t show the second desktop right now.");
        }
        if ("useless_answer".equals(noPicture)) {
            return str("ws_no_picture_answer", "Nightjar can’t use the PC’s answer.");
        }
        if ("not_shown".equals(noPicture)) {
            return str("ws_no_picture_not_shown", "This device can’t show the picture from the second desktop.");
        }
        if ("none_came".equals(noPicture)) {
            return str("ws_no_picture_none_came", "No picture has come from the PC yet.");
        }
        return noWindow ? str("ws_no_window", "No window open on the second desktop") : null;
    }

    @Nullable
    private String whatWasLost(@Nullable String typingNote) {
        if ("lost".equals(typingNote)) {
            return str("ws_typing_lost",
                    "Some of what you typed or clicked may not have reached the PC.");
        }
        return "tap".equals(typingNote)
                ? str("ws_typing_tap", "Your typing doesn’t reach this window right now.") : null;
    }

    private boolean desktopInputOffered;
    private boolean askedAboutPress;
    private boolean desktopPressed;
    private boolean noticeShown;
    private long noticeUntil;

    public void setDesktopInputOffered(boolean offered) { desktopInputOffered = offered; }

    void desktopPressed() {
        if (!desktopInputOffered || noticeShown || boundPrimarySurface == null) return;
        desktopPressed = true;
        if (askedAboutPress || state.desktopPressRefused()) return;
        askedAboutPress = true;
        WorkSurfaceHost surface = boundPrimarySurface;
        WorkHostState.AttachmentIdentity owner = state.currentAttachmentIdentity();
        // A press travels on the input stream. Ask for the host's decision
        // after it has arrived and coalesce the clicks in a double click.
        surface.postDelayed(() -> {
            askedAboutPress = false;
            if (released || paused || surface != boundPrimarySurface || !desktopPressed
                    || !java.util.Objects.equals(owner, state.currentAttachmentIdentity())
                    || !inputRouter.usesDesktopTouch() || state.isStatusAsked()) return;
            state.refreshStatus();
        }, 400);
    }

    @Nullable private String inputNotice(boolean types) {
        if (!types || !inputRouter.usesDesktopTouch()) {
            desktopPressed = false;
            noticeUntil = 0;
            if (!state.hasAttachment() || !inputRouter.usesDesktopTouch()) noticeShown = false;
        } else if (desktopInputOffered && desktopPressed && state.desktopPressRefused()) {
            long now = android.os.SystemClock.uptimeMillis();
            if (!noticeShown) {
                noticeShown = true;
                noticeUntil = now + 8000;
            }
            if (now < noticeUntil) return str("ws_desktop_apps_only", "Only approved apps are available. Allow the whole desktop on your PC.");
        }
        return types ? whatWasLost(bridge.typingNote()) : null;
    }

    private void syncLiveMediaGrants() {
        if (released || paused) return;
        boolean attached = bridge.isConnected() && state.hasAttachment()
                && !state.isDetached() && !state.isBlocked() && !state.isEnded();
        boolean noWindow = attached && bridge.isNoWindowOpen();
        if (boundPrimarySurface != null) {
            boundPrimarySurface.setBlankMessage(attached ? whyBlank(bridge.noPicture(), noWindow)
                    : null);
            boolean types = attached && state.grants().control && !state.isInputReleased();
            boundPrimarySurface.setTypingNote(inputNotice(types));
            WorkHostState.VideoLimits limits = state.pcVideoLimits();
            boundPrimarySurface.requestDesktopRate(attached && inputRouter.usesDesktopTouch(),
                    limits == null ? 0 : limits.fps);
        }
        WorkWindowSwitcher switcher = host.windowSwitcher();
        if (switcher != null) {
            switcher.setWindows(attached ? bridge.windowShown() : 0,
                    attached ? bridge.openWindows() : 0);
        }
        lookForNewWindows(attached, noWindow);
        boolean inputReleased = state.isInputReleased();
        if (!attached) {
            videoRequested = false;
            videoBound = false;
            inputRequested = false;
            if (videoDecoder.hasCodec() || !videoDecoder.isBlanked()) videoDecoder.clear();
            if (boundPrimarySurface != null) boundPrimarySurface.setBlanked(true);
            if (presentation != null) presentation.setBlanked(true);
        }

        // 1. Video negotiation (RWBN kind 5/6) — serialized, sets flag only on success.
        // The PC has already changed views. Releasing input must not strand its video request.
        if (attached && pendingSwitch != null) {
            if (pendingSwitch.request == 0 && !tryPresentationVideo(pendingSwitch)) {
                failPendingPresentationOnInterruption();
            }
        } else if (attached && !inputReleased && !videoHostStopped && !videoRequested
                && !videoBound && !bridge.isVideoLive() && !bridge.isNegotiationInFlight()) {
            if (bridge.beginVideo(workspaceVideo(state.presentationKind()))) {
                videoRequested = true;
            }
        }

        // Beginning input only sends the request. The live route in the snapshot confirms it.
        if (pendingInputRestore != null) {
            if (!attached || !inputReleased || noWindow || !state.hasLiveControlAttachment()
                    || !state.matchesAttachment(pendingInputRestore)) {
                pendingInputRestore = null;
            } else if (bridge.isInputLive()) {
                takeInput();
                return;
            }
        }
        // 2. Focused presented surface input negotiation (BeginInput) — only after rendered frame.
        if (attached && !noWindow && (!inputReleased || pendingInputRestore != null) && state.grants().control
                && !bridge.isInputHeldBack() && !inputRequested && !bridge.isInputLive()
                && !bridge.isNegotiationInFlight()) {
            long[] target = resolvePresentedInputTarget();
            if (target != null) {
                bridge.focusSurface(target[0], target[1]);
                inputRequested = bridge.beginInput(target[0], target[1]);
                if (!inputRequested && !bridge.isNegotiationInFlight()) pendingInputRestore = null;
            }
        }

        // 3. Playback audio.
        boolean playback = attached && !inputReleased
                && state.grants().hasPeripheral("playback");
        // Consume a stop or refusal on the UI thread before a grant refresh
        // clears its latch. A delayed poll callback must not retire a fresh begin.
        if (playbackHostStopped) playbackRequested = false;
        if (playback != lastGrantedPlayback) {
            playbackHostStopped = false;
            lastGrantedPlayback = playback;
        }
        if (!playback) {
            audioPlayer.setPlaybackEnabled(false);
            if (playbackRequested && attached && !inputReleased) {
                bridge.controlChannel("{\"op\":\"stop_audio\",\"direction\":\"playback\"}");
            }
            playbackRequested = false;
        } else if (playbackHostStopped) {
            audioPlayer.setPlaybackEnabled(false);
        } else {
            audioPlayer.setPlaybackEnabled(true);
            if (!playbackRequested && !bridge.isNegotiationInFlight()) {
                if (bridge.controlChannel("{\"op\":\"begin_audio\",\"direction\":\"playback\"}")) {
                    playbackRequested = true;
                }
            }
        }

        // 4. Clipboard (text, images, and bidirectional clipboard file offers).
        boolean liveControl = state.hasLiveControlAttachment();
        boolean read = attached && liveControl && !inputReleased && state.grants().canClipboardRead()
                && state.clipboardReadEnabled();
        boolean write = attached && liveControl && !inputReleased && state.grants().canClipboardWrite()
                && state.clipboardWriteEnabled();
        PendingClipboardFileOp pendingClip = pendingClipboardFileOp;
        boolean pendingClipDownload = pendingClip != null && !pendingClip.isUpload
                && state.matchesAttachment(pendingClip.identity)
                && state.canAcceptClipboardFiles();
        boolean pendingClipUpload = pendingClip != null && pendingClip.isUpload
                && state.matchesAttachment(pendingClip.identity)
                && state.canSendClipboardFiles();
        boolean activeClipDownload = hasActiveClipboardFileTransfer(false);
        boolean activeClipUpload = hasActiveClipboardFileTransfer(true);
        boolean clipFileReadNeeded = pendingClipDownload || activeClipDownload;
        boolean clipFileWriteNeeded = pendingClipUpload || activeClipUpload;
        // RWBN clipboard mask enforces: (read || write), (files_read => read), and
        // (files_write => write). Request directional wire clipboard access when a clipboard
        // file transfer needs it, while local text/image clipboard stays gated solely on read/write.
        boolean wireRead = attached && liveControl && !inputReleased
                && ((state.grants().canClipboardRead() && state.clipboardReadEnabled())
                        || (clipFileReadNeeded && state.grants().canClipboardRead()
                                && state.grants().canFilesRead()));
        boolean wireWrite = attached && liveControl && !inputReleased
                && ((state.grants().canClipboardWrite() && state.clipboardWriteEnabled())
                        || (clipFileWriteNeeded && state.grants().canClipboardWrite()
                                && state.grants().canFilesWrite()));
        boolean filesRead = wireRead && state.grants().canFilesRead();
        boolean filesWrite = wireWrite && state.grants().canFilesWrite();
        if (wireRead != lastGrantedClipboardRead || wireWrite != lastGrantedClipboardWrite
                || filesRead != lastGrantedClipboardFilesRead
                || filesWrite != lastGrantedClipboardFilesWrite) {
            clipboardHostStopped = false;
            clipboardStopRebindAttempts = 0;
            lastGrantedClipboardRead = wireRead;
            lastGrantedClipboardWrite = wireWrite;
            lastGrantedClipboardFilesRead = filesRead;
            lastGrantedClipboardFilesWrite = filesWrite;
        }
        if (!wireRead && !wireWrite && !filesRead && !filesWrite) {
            if (clipboardRequested && attached && !inputReleased) {
                bridge.controlChannel("{\"op\":\"stop_clipboard\"}");
            }
            if (clipboardKeptToResume || (attached && liveControl && state.grants().canClipboardRead())) {
                clipboardBridge.pause();
            } else {
                clipboardBridge.detach();
            }
            // The permission went away or the exchange was turned off, not only the focus.
            if (attached && !inputReleased) clipboardBridge.startSession();
            clipboardRequested = false;
            lastClipboardRead = false;
            lastClipboardWrite = false;
            lastClipboardFilesRead = false;
            lastClipboardFilesWrite = false;
        } else if (clipboardHostStopped) {
            clipboardBridge.detach();
            clipboardRequested = false;
            lastClipboardRead = false;
            lastClipboardWrite = false;
            lastClipboardFilesRead = false;
            lastClipboardFilesWrite = false;
        } else {
            if (clipboardRequested && (wireRead != lastClipboardRead || wireWrite != lastClipboardWrite
                    || filesRead != lastClipboardFilesRead
                    || filesWrite != lastClipboardFilesWrite)) {
                bridge.controlChannel("{\"op\":\"stop_clipboard\"}");
                clipboardRequested = false;
            }
            if (!clipboardRequested && !bridge.isNegotiationInFlight()) {
                boolean interleaved = state.supportsClipboardImages() || filesRead || filesWrite;
                String op = "{\"op\":\"begin_clipboard\",\"read\":" + wireRead
                        + ",\"write\":" + wireWrite
                        + ",\"files_read\":" + filesRead
                        + ",\"files_write\":" + filesWrite
                        + ",\"interleaved\":" + interleaved + "}";
                if (bridge.controlChannel(op)) {
                    clipboardRequested = true;
                    lastClipboardRead = wireRead;
                    lastClipboardWrite = wireWrite;
                    lastClipboardFilesRead = filesRead;
                    lastClipboardFilesWrite = filesWrite;
                }
            }
            clipboardBridge.updateGrants(read, write, state.grants().canClipboardRead());
            clipboardBridge.catchUp(System.nanoTime() / 1_000_000L);
        }

        // 5. Microphone capture (generation-owned and capability-gated).
        boolean microphone = attached && !inputReleased && microphoneAllowed();
        if (microphone != lastGrantedMicrophone) {
            microphoneHostStopped = false;
            lastGrantedMicrophone = microphone;
        }
        if (!microphone) {
            if (microphoneRequested && attached && !inputReleased) {
                bridge.controlChannel("{\"op\":\"stop_audio\",\"direction\":\"microphone\"}");
            }
            microphoneRequested = false;
            microphoneBound = false;
            stopMicrophoneCapture();
        } else if (microphoneHostStopped) {
            microphoneBound = false;
            stopMicrophoneCapture();
        } else {
            if (!microphoneRequested && !bridge.isNegotiationInFlight()) {
                boolean started = bridge.controlChannel(
                        "{\"op\":\"begin_audio\",\"direction\":\"microphone\"}");
                if (started) microphoneRequested = true;
            }
            if (microphoneBound && microphoneCapture != null
                    && !microphoneCapture.isActive()) {
                if (boundMicGeneration != 0) {
                    // The active capture worker exited unexpectedly (e.g. AudioRecord.read() error);
                    // stop cleanly instead of restarting unconditionally in a tight loop every tick.
                    boundMicGeneration = 0;
                    microphoneHostStopped = true;
                    microphoneBound = false;
                    if (microphoneRequested && attached && !inputReleased) {
                        bridge.controlChannel("{\"op\":\"stop_audio\",\"direction\":\"microphone\"}");
                    }
                    microphoneRequested = false;
                    state.setMicrophoneActive(false);
                } else {
                    boolean started = microphoneCapture.start();
                    boundMicGeneration = started ? microphoneCapture.captureGeneration() : 0;
                    state.setMicrophoneActive(started);
                    if (!started) {
                        microphoneHostStopped = true;
                        microphoneBound = false;
                    }
                }
            }
        }

        // 6. Security key (WebAuthn).
        boolean securityKey = attached && !inputReleased && state.grants().control
                && state.grants().hasPeripheral(NativeWorkstation.PERIPHERAL_SECURITY_KEY)
                && state.supportsSecurityKeys() && state.securityKeyEnabled();
        if (securityKey != lastGrantedWebAuthn) {
            webAuthnHostStopped = false;
            lastGrantedWebAuthn = securityKey;
        }
        if (!securityKey) {
            if (webAuthnRequested && attached && !inputReleased) {
                bridge.controlChannel("{\"op\":\"stop_webauthn\"}");
            }
            webAuthnRequested = false;
            webAuthnBridge.setEnabled(false);
        } else if (webAuthnHostStopped) {
            webAuthnBridge.setEnabled(false);
        } else {
            webAuthnBridge.setEnabled(true);
            if (!webAuthnRequested && !bridge.isNegotiationInFlight()) {
                boolean started = bridge.controlChannel("{\"op\":\"begin_webauthn\"}");
                if (started) webAuthnRequested = true;
            }
        }
    }

    @Nullable
    private long[] resolvePresentedInputTarget() {
        List<WorkSessionBridge.Surface> current = surfaces;
        for (WorkSessionBridge.Surface s : current) {
            if (s.focused && s.presented && s.surfaceId != 0 && s.incarnation != 0) {
                return new long[]{s.surfaceId, s.incarnation};
            }
        }
        PictureTarget last = presented;
        if (last == null) return null;
        long win = last.window;
        long inc = last.incarnation;
        if (win != 0 && inc != 0) {
            if (current.isEmpty()) return new long[]{win, inc};
            for (WorkSessionBridge.Surface s : current) {
                if (s.surfaceId == win && (s.incarnation == 0 || s.incarnation == inc)) {
                    return new long[]{win, inc};
                }
            }
        }
        return null;
    }

    private boolean drainLiveMedia() {
        if (!bridge.isConnected() || released || paused) return false;
        boolean active = false;
        for (int i = 0; i < MAX_VIDEO_FRAMES_PER_POLL; i++) {
            if (!videoHostStopped && !videoDecoder.acceptsFrame(System.nanoTime())) break;
            WorkVideoDecoder.Frame frame;
            try {
                frame = bridge.pollVideoFrame();
            } catch (RuntimeException failure) {
                break;
            }
            if (frame == null) break;
            active = true;
            if (videoHostStopped) frame.wipe();
            else videoDecoder.decode(frame);
        }
        // A live decoder may have output even without a new input frame.
        if (!videoHostStopped) videoDecoder.drainOutput();
        for (int i = 0; i < MAX_AUDIO_BLOCKS_PER_POLL; i++) {
            WorkSessionBridge.AudioBlock block;
            try {
                block = bridge.pollAudioBlockWithDeadline();
            } catch (RuntimeException failure) {
                break;
            }
            if (block == null) break;
            active = true;
            try {
                if (!playbackHostStopped) {
                    audioPlayer.playBlock(block.samples, 0, block.samples.length,
                            block.deadlineNanos);
                }
            } finally {
                java.util.Arrays.fill(block.samples, (short) 0);
            }
        }
        // Retry a partially accepted final block even when native poll returned no new audio.
        if (!playbackHostStopped) audioPlayer.retryPending();
        final WorkHostState.AttachmentIdentity clipIdentity = state.currentAttachmentIdentity();
        final long textFenceBefore = localClipboardFence;
        WorkSessionBridge.ClipboardText incoming;
        try {
            incoming = bridge.pollClipboard();
        } catch (RuntimeException failure) {
            incoming = null;
        }
        final long textFenceAfter = localClipboardFence;
        if (incoming != null && textFenceBefore == textFenceAfter
                && clipIdentity != null && state.hasLiveControlAttachment()
                && state.grants().canClipboardRead()
                && state.clipboardReadEnabled() && !state.isInputReleased()) {
            final WorkSessionBridge.ClipboardText clip = incoming;
            final long clipFence = textFenceAfter;
            runOnMain(() -> {
                if (released || paused || localClipboardFence != clipFence
                        || !state.matchesAttachment(clipIdentity)
                        || !state.hasLiveControlAttachment()
                        || !state.grants().canClipboardRead()
                        || !state.clipboardReadEnabled() || state.isInputReleased()) {
                    return;
                }
                clipboardBridge.applyRemote(clip.revision, clip.text);
            });
        }
        final long imageFenceBefore = localClipboardFence;
        WorkSessionBridge.ClipboardImage image;
        try {
            image = bridge.pollClipboardImage();
        } catch (RuntimeException failure) {
            image = null;
        }
        final long imageFenceAfter = localClipboardFence;
        if (image != null) {
            if (imageFenceBefore == imageFenceAfter && clipIdentity != null
                    && state.hasLiveControlAttachment()
                    && state.grants().canClipboardRead()
                    && state.clipboardReadEnabled()
                    && !state.isInputReleased() && state.supportsClipboardImages()) {
                final WorkSessionBridge.ClipboardImage delivered = image;
                final long clipFence = imageFenceAfter;
                runOnMain(() -> {
                    byte[] rgba = delivered.rgba();
                    try {
                        if (released || paused || localClipboardFence != clipFence
                                || !state.matchesAttachment(clipIdentity)
                                || !state.hasLiveControlAttachment()
                                || !state.grants().canClipboardRead()
                                || !state.clipboardReadEnabled()
                                || state.isInputReleased()
                                || !state.supportsClipboardImages()) {
                            return;
                        }
                        clipboardBridge.applyRemoteImage(delivered.revision, delivered.width,
                                delivered.height, rgba);
                    } finally {
                        java.util.Arrays.fill(rgba, (byte) 0);
                        delivered.wipe();
                    }
                });
            } else {
                image.wipe();
            }
        }
        WorkSessionBridge.ClipboardFileOffer fileOffer;
        try {
            fileOffer = bridge.pollClipboardFileOffer();
        } catch (RuntimeException failure) {
            fileOffer = null;
        }
        if (fileOffer != null && clipIdentity != null
                && state.canAcceptClipboardFiles() && !state.isInputReleased()) {
            final WorkSessionBridge.ClipboardFileOffer deliveredOffer = fileOffer;
            runOnMain(() -> {
                if (released || paused || !state.matchesAttachment(clipIdentity)
                        || !state.canAcceptClipboardFiles() || state.isInputReleased()) {
                    return;
                }
                state.upsertClipboardFileOffer(deliveredOffer);
            });
        }
        return active || incoming != null || image != null || fileOffer != null;
    }

    private void sendLocalClipboardImage(@NonNull WorkClipboardBridge.Image image) {
        if (image == null) return;
        if (!bridge.isConnected() || state.isInputReleased()) return;
        if (!state.hasLiveControlAttachment() || !state.grants().canClipboardWrite()
                || !state.clipboardWriteEnabled()) return;
        if (!state.supportsClipboardImages()) return;
        byte[] rgba = image.rgba();
        try {
            if (!bridge.copyClipboardImage(image.width, image.height, rgba)) {
                clipboardBridge.localCopyNotSent();
            }
        } finally {
            java.util.Arrays.fill(rgba, (byte) 0);
            image.wipe();
        }
    }

    private void sendLocalClipboardText(@NonNull String text) {
        if (text == null || text.isEmpty()) return;
        if (!bridge.isConnected() || state.isInputReleased()) return;
        if (!state.hasLiveControlAttachment() || !state.grants().canClipboardWrite()
                || !state.clipboardWriteEnabled()) return;
        if (!bridge.copyClipboardText(text)) clipboardBridge.localCopyNotSent();
    }

    @Override public void onLocalInputReleased() {
        pendingInputRestore = null;
        if (!handlingFocusLoss) {
            manualInputReleased = true;
            releasedByFocusLoss = false;
            focusRegainedWhilePaused = false;
        }
        if (!state.isInputReleased()) state.releaseLocalInput();
        inputRequested = false;
        playbackRequested = false;
        clipboardRequested = false;
        lastClipboardRead = false;
        lastClipboardWrite = false;
        lastClipboardFilesRead = false;
        lastClipboardFilesWrite = false;
        playbackHostStopped = false;
        clipboardHostStopped = false;
        clipboardStopRebindAttempts = 0;
        webAuthnBridge.onBackground();
        audioPlayer.clear();
        clipboardBridge.pause();
        stopMicrophoneCapture();
        microphoneRequested = false;
        microphoneBound = false;
        lastGrantedMicrophone = false;
        microphoneHostStopped = false;
    }

    /**
     * The connection is gone, but Work offers to resume: nobody has left it, so its copies stay,
     * unless somebody had asked to leave and only the PC's answer was missing.
     */
    private void stopLiveMediaToResume() {
        if (state.isLeaving()) {
            clearLiveMediaOnLoss();
            return;
        }
        stopLiveMedia();
        clipboardKeptToResume = true;
    }

    private void clearLiveMediaOnLoss() {
        stopLiveMedia();
        clearClipboard();
    }

    private void clearClipboard() {
        clipboardKeptToResume = false;
        clipboardBridge.detach();
    }

    private void stopLiveMedia() {
        pendingInputRestore = null;
        videoRequested = false;
        videoBound = false;
        videoHostStopped = false;
        inputRequested = false;
        presented = null;
        playbackRequested = false;
        clipboardRequested = false;
        lastClipboardRead = false;
        lastClipboardWrite = false;
        lastClipboardFilesRead = false;
        lastClipboardFilesWrite = false;
        lastGrantedPlayback = false;
        lastGrantedClipboardRead = false;
        lastGrantedClipboardWrite = false;
        lastGrantedClipboardFilesRead = false;
        lastGrantedClipboardFilesWrite = false;
        lastGrantedWebAuthn = false;
        lastGrantedMicrophone = false;
        microphoneRequested = false;
        microphoneBound = false;
        microphoneHostStopped = false;
        stopMicrophoneCapture();
        playbackHostStopped = false;
        clipboardHostStopped = false;
        clipboardStopRebindAttempts = 0;
        webAuthnBridge.onConnectionLost();
        audioPlayer.clear();
        videoDecoder.clear();
        clipboardBridge.pause();
        if (boundPrimarySurface != null) {
            boundPrimarySurface.setBlankMessage(null);
            boundPrimarySurface.setBlanked(true);
        }
        if (presentation != null) presentation.setBlanked(true);
    }

    private void startPollLoop() {
        if (polls != null && !released && !paused) polls.start();
    }

    /** Test seam to exercise the exact off-main background poll tick path deterministically. */
    boolean pollTickOffMainForTest() {
        return pollTickOffMain();
    }

    private boolean pollTickOffMain() {
        if (released || paused || attachedTicket == null) {
            stopPollLoop();
            return false;
        }
        if (!bridge.isConnected()) {
            stopPollLoop();
            final java.util.ArrayList<WorkSessionBridge.FileEvent> lostFileEvents =
                    drainFileEventsToList();
            runOnMain(() -> {
                if (released) return;
                if (attachedTicket != null && !bridge.isConnected()) {
                    handleTransportLoss(lostFileEvents);
                } else {
                    for (WorkSessionBridge.FileEvent ev : lostFileEvents) {
                        handleFileEvent(ev);
                    }
                }
            });
            return false;
        }
        List<WorkSessionBridge.Surface> polled;
        try {
            polled = bridge.pollSurfaces();
        } catch (RuntimeException failure) {
            return false;
        }
        if (!bridge.isConnected()) {
            stopPollLoop();
            final java.util.ArrayList<WorkSessionBridge.FileEvent> lostFileEvents =
                    drainFileEventsToList();
            runOnMain(() -> {
                if (released) return;
                if (attachedTicket != null) {
                    handleTransportLoss(lostFileEvents);
                } else {
                    for (WorkSessionBridge.FileEvent ev : lostFileEvents) {
                        handleFileEvent(ev);
                    }
                }
            });
            return false;
        }
        surfaces = polled == null ? Collections.<WorkSessionBridge.Surface>emptyList()
                : Collections.unmodifiableList(polled);
        final java.util.ArrayList<PollEvent> events = new java.util.ArrayList<>();
        String first = bridge.lastPollEvent();
        boolean active = first != null && !"none".equals(first);
        observePollEvent(first, events);
        boolean needKeyframe = bridge.lastRequestKeyframe();
        for (int i = 0; i < MAX_EVENTS_PER_POLL; i++) {
            String nextEvent;
            try {
                nextEvent = bridge.pollTransportEvent();
            } catch (RuntimeException failure) {
                break;
            }
            if (nextEvent == null || "none".equals(nextEvent)) break;
            active = true;
            observePollEvent(nextEvent, events);
            // A new video starts with a keyframe: a request for the one before it would restart it.
            if ("video_bound".equals(nextEvent)) needKeyframe = false;
            if (bridge.lastRequestKeyframe()) needKeyframe = true;
            if ("connection_lost".equals(nextEvent) || !bridge.isConnected()) break;
        }
        // Drain after the bounded transport burst so a frame completed by any of these
        // records need not wait for the next poll. Disconnects clear the native queues.
        active |= drainLiveMedia();
        if (needKeyframe && bridge.isConnected()) {
            bridge.controlChannel("{\"op\":\"request_keyframe\"}");
        }
        final java.util.ArrayList<WorkSessionBridge.FileEvent> fileEvents = drainFileEventsToList();
        boolean failing = bridge.takeWindowFailing();
        boolean changed = pollState.changed(bridge, surfaces);
        // Window discovery and clipboard catch-up have deadlines even on a still desktop.
        // Count from dispatch so a busy UI cannot collect a callback on every transport tick.
        long nowNs = clockNs.getAsLong();
        if (!events.isEmpty() || !fileEvents.isEmpty() || failing || changed || !bridge.isConnected()
                || nowNs - lastUiPollNs >= UI_POLL_INTERVAL_NS) {
            lastUiPollNs = nowNs;
            runOnMain(() -> {
                if (released) return;
                boolean lost = !bridge.isConnected();
                for (PollEvent poll : events) {
                    if ("connection_lost".equals(poll.name)) lost = true;
                    handleSinglePollEvent(poll);
                }
                if (lost) {
                    if (attachedTicket != null) {
                        handleTransportLoss(fileEvents);
                    } else {
                        for (WorkSessionBridge.FileEvent ev : fileEvents) {
                            handleFileEvent(ev);
                        }
                    }
                    return;
                }
                for (WorkSessionBridge.FileEvent ev : fileEvents) {
                    handleFileEvent(ev);
                }
                if (paused) return;
                if (failing) showWindowFailing();
                syncExternalSurfaceIncarnations(surfaces);
                syncLiveMediaGrants();
                maybeFlushPendingClipboardFileOp();
                if (webAuthnRequested) {
                    try {
                        webAuthnBridge.poll();
                    } catch (RuntimeException ignored) {
                    }
                }
                if (!isAgentPolling()) maybePollAgentStatus();
            });
        }
        return active || changed || failing || needKeyframe || !fileEvents.isEmpty();
    }

    /** Says why a window stands still. The native session keeps asking for it on its own. */
    private void showWindowFailing() {
        Context context = appContext;
        if (context == null) return;
        Toast.makeText(context, R.string.ws_window_failing, Toast.LENGTH_LONG).show();
    }

    private void stopPollLoop() {
        if (polls != null) polls.stop();
    }

    // ------------------------------------------------------------------
    // WorkHostState.Listener
    // ------------------------------------------------------------------

    @Override
    public boolean onPresentationSwitchConfirmed(
            @NonNull NativeWorkstation.AttachmentTicket previousTicket,
            @NonNull NativeWorkstation.AttachmentTicket ticket,
            @NonNull WorkHostState.AttachmentIdentity previousIdentity,
            @NonNull WorkHostState.AttachmentIdentity updatedIdentity,
            long requestId, long generation) {
        if (released || !state.matchesAttachment(previousIdentity)
                || previousIdentity.generation != generation
                || updatedIdentity.generation != generation
                || updatedIdentity.instanceId != previousIdentity.instanceId
                || updatedIdentity.epoch != previousIdentity.epoch
                || !"control".equals(previousIdentity.role)
                || !"control".equals(updatedIdentity.role)
                || !Objects.equals(previousIdentity.scope, previousTicket.scope)
                || !Objects.equals(updatedIdentity.scope, ticket.scope)) {
            return false;
        }
        if (!bridge.applyConfirmedPresentationSwitch(previousTicket, ticket)) {
            return false;
        }
        rebindPendingStateForConfirmedSwitch(previousIdentity, updatedIdentity, ticket);
        return true;
    }

    @Override
    public void onWorkStateChanged(@NonNull WorkHostState changed) {
        if (changed != state) return;
        NativeWorkstation.Refused refusal = state.lastRefusal();
        if (refusal != null && refusal != reportedRefusal) {
            reportedRefusal = refusal;
            host.onWorkRefusal(pendingAction == null ? "session" : pendingAction, refusal);
            // Refusing a change of view leaves the current one authorized. Emergency
            // release would also clear its video queue and stop sound and clipboard.
            if (!state.refusedPresentation() || !state.hasAttachment()) inputRouter.releaseHeldInput();
        }
        syncAttachment();
        askAgainAfterLoss();
        syncInputReleased();
        if (projected && host.primarySurfaceHost() != null) {
            bindPrimarySurfaceHost(host.primarySurfaceHost());
        }
        if (bridge.isConnected() || bridge.supportsReconnect()) syncBridgeCapabilities();
        WorkSessionBridge.PresentationMode wantedMode =
                state.presentationKind() == WorkHostState.PresentationKind.FULL_DESKTOP
                        ? WorkSessionBridge.PresentationMode.FULLSCREEN
                        : WorkSessionBridge.PresentationMode.WINDOW;
        if (wantedMode != presentationMode) setPresentationMode(wantedMode);
        if (pendingClipboardFileOp != null
                && !state.matchesAttachment(pendingClipboardFileOp.identity)) {
            clearPendingClipboardFileOp();
        }
        maybeFlushPendingClipboardFileOp();
        enforceFileTransferGrants();
        if (!paused) {
            if (bridge.isConnected()) {
                syncLiveMediaGrants();
                maybeFlushPendingClipboardFileOp();
            }
            if (presentation != null && projected) {
                presentation.start();
                presentation.updateVirtualDisplays(state.hasAttachment()
                        ? state.displays() : Collections.emptyList());
            }
        }
        WorkToolbar toolbar = host.toolbar();
        if (toolbar != null) {
            toolbar.setAgentControlHandlers(this::requestAgentTakeOver, this::requestAgentPause);
            toolbar.render();
        }
        WorkWindowSwitcher switcher = host.windowSwitcher();
        if (switcher != null) {
            switcher.setSelectionListener(switcherListener);
            switcher.render();
        }
    }

    @Override
    public void onRetainedFilesDiscarded() {
        clearAllPendingStagingFiles();
        if (!released && !bridge.isConnected() && bridge.supportsReconnect()
                && attachedTicket == null) {
            try {
                bridge.detach();
            } catch (RuntimeException ignored) {
                // A failed close still dropped local staging and attachment authority.
            }
        }
    }

    /** Fails active file transfers immediately when control or a live directional grant is lost. */
    private void enforceFileTransferGrants() {
        if (released) return;
        List<Long> uploadIds = new ArrayList<>();
        for (Map.Entry<Long, PendingUpload> entry : pendingUploads.entrySet()) {
            PendingUpload upload = entry.getValue();
            if (state.matchesAttachment(upload.identity) && !uploadAllowed(upload.clipboard)) {
                uploadIds.add(entry.getKey());
            }
        }
        for (long id : uploadIds) {
            PendingUpload removed = pendingUploads.remove(id);
            if (removed != null) WorkFileStore.deleteQuietly(removed.staging);
            if (removed == null || !state.matchesAttachment(removed.identity)) continue;
            String msg = transferDeniedMessage(true, removed.clipboard);
            cancelNativeTransfer(id);
            state.applyFileEvent(new WorkSessionBridge.FileEvent(id, "", "upload",
                    "failed", 0, 0, msg), removed.clipboard);
            host.onWorkError(removed.clipboard ? "clipboard upload" : "upload",
                    new NativeApiException(NativeApiException.Kind.UNAVAILABLE, msg));
        }
        List<Long> downloadIds = new ArrayList<>();
        for (Map.Entry<Long, PendingDownload> entry : pendingDownloads.entrySet()) {
            PendingDownload download = entry.getValue();
            if (state.matchesAttachment(download.identity)
                    && !downloadAllowed(download.clipboard)) {
                downloadIds.add(entry.getKey());
            }
        }
        for (long id : downloadIds) {
            PendingDownload removed = pendingDownloads.remove(id);
            if (removed != null) WorkFileStore.deleteQuietly(removed.staging);
            if (removed == null || !state.matchesAttachment(removed.identity)) continue;
            String msg = transferDeniedMessage(false, removed.clipboard);
            cancelNativeTransfer(id);
            state.applyFileEvent(new WorkSessionBridge.FileEvent(id, removed.name,
                    "download", "failed", 0, removed.expectedSize, msg), removed.clipboard);
            host.onWorkError(removed.clipboard ? "file offer" : "download",
                    new NativeApiException(NativeApiException.Kind.UNAVAILABLE, msg));
        }
    }

    private final WorkWindowSwitcher.SelectionListener switcherListener =
            new WorkWindowSwitcher.SelectionListener() {
                @Override public void onSelectApp(@NonNull WorkHostState.App app) {
                    if (app == null) return;
                    if (!"running".equals(app.state) && !"preparing".equals(app.state)) {
                        state.launchApp(app.appId);
                        return;
                    }
                    Context context = host.context();
                    if (context != null && WorkFreeformLauncher.launch(context, app.appId, null)) {
                        return;
                    }
                    if ("running".equals(app.state)) showOrStartAgain(app.appId, false);
                    else state.launchApp(app.appId);
                }

                @Override public void onNextWindow() {
                    if (bridge.isConnected() && videoBound && !released) bridge.showNextWindow();
                }

                @Override public void onSelectDisplay(@NonNull WorkHostState.Display display) {
                    if (display == null) return;
                    if (state.presentationKind() == WorkHostState.PresentationKind.FULL_DESKTOP) {
                        return;
                    }
                    if (!state.hasAttachment() || !state.supportsDesktopPresentation()
                            || !state.grants().control) {
                        return;
                    }
                    if (state.isSharing() && state.audienceCount() > 0) {
                        Context context = host.context();
                        WorkHostState.AttachmentIdentity dialogIdentity =
                                state.currentAttachmentIdentity();
                        if (context != null && dialogIdentity != null) {
                            Set<String> audienceSnapshot = state.captureViewerAudienceSnapshot();
                            WorkLifecycleDialogs.confirmViewerSharing(context,
                                    audienceSnapshot.size(),
                                    () -> state.switchToFullDesktopDisconnectingViewers(
                                            audienceSnapshot, dialogIdentity));
                        }
                        return;
                    }
                    state.setPresentationKind(WorkHostState.PresentationKind.FULL_DESKTOP);
                }
            };

    private long nowMs() {
        return clockNs.getAsLong() / 1_000_000L;
    }

    @Override
    public void onAppLaunched(long appId) {
        if (state.presentationKind() == WorkHostState.PresentationKind.FULL_DESKTOP) return;
        if (HostCapabilities.rubylightAtLeast(hostVersion.get(), LISTS_SAFELY)) {
            windowSearch.start(appId, nowMs());
        } else {
            windowSearch.forget(appId);
        }
    }

    /** Beside input and picture, until every program started here has its window. */
    private void lookForNewWindows(boolean attached, boolean noWindow) {
        if (!attached || state.presentationKind() == WorkHostState.PresentationKind.FULL_DESKTOP) {
            windowSearch.clear();
            return;
        }
        long now = nowMs();
        windowSearch.windows(bridge.openWindows(), noWindow, now);
        if (!windowSearch.read(now)) return;
        state.readApps(apps -> {
            if (apps == null) windowSearch.failed();
            else if (windowSearch.listed(apps, nowMs())) findNewWindow();
        });
    }

    private void findNewWindow() {
        if (bridge.isConnected() && !released) bridge.findNewWindow();
    }

    /** The list may be old: a program that says "running" can be closed by now, and the other way round. */
    private void showOrStartAgain(long appId, boolean elsewhere) {
        state.readApps(apps -> {
            if (apps == null) {
                state.refreshApps();
                return;
            }
            WorkHostState.App found = null;
            for (WorkHostState.App app : apps) if (app.appId == appId) found = app;
            if (found == null || !"running".equals(found.state)) {
                // Without control the PC refuses a start, and that refusal ends the whole visit.
                if (state.grants().control) state.launchApp(appId);
                return;
            }
            boolean open = found.presentation != null;
            WorkWindowSwitcher switcher = host.windowSwitcher();
            if (elsewhere && switcher != null) switcher.answer(appId, open);
            if (open && windowSearch.chosen(apps, appId, nowMs())) {
                findNewWindow();
                return;
            }
            if (!open) onAppLaunched(appId);
            if (!elsewhere && switcher != null) switcher.explain(appId, open);
        });
    }

    @Override
    public void onWorkError(@NonNull String action, @NonNull NativeApiException error) {
        inputRouter.releaseHeldInput();
        if ("status".equals(action) && isStatusUnavailable(error)) {
            // The host advertised control but refuses status or is unavailable: revoke any
            // existing attachment identity immediately and keep the unbound placeholder.
            agentAuthGeneration.incrementAndGet();
            suppressCurrentTicket();
            state.revokeAttachment();
            disableProjection();
            host.onWorkError(action, error);
            return;
        }
        if (error.getKind() == NativeApiException.Kind.NETWORK && !bridge.isConnected()
                && state.hasRetainedResumeState()) {
            // Still the same lost network. Work goes on at the PC, and the offer to resume stays.
            host.onWorkError(action, error);
            return;
        }
        // A request that got no answer on a weak network, or that this device gave up itself, says nothing about the
        // session while its own connection is up. When that goes too, the transport loss keeps it for a resume.
        if ((error.isUnreachable() && !bridge.isConnected())
                || error.getKind() == NativeApiException.Kind.TLS
                || error.getKind() == NativeApiException.Kind.CERTIFICATE_MISMATCH
                || error.getHttpStatus() == 401 || error.getHttpStatus() == 403) {
            if (error.getHttpStatus() == 401 || error.getHttpStatus() == 403) {
                agentAuthGeneration.incrementAndGet();
            }
            suppressCurrentTicket();
            state.revokeAttachment();
            detachSession();
            surfaceRefreshAfterDetach();
        }
        host.onWorkError(action, error);
    }

    private void syncAttachment() {
        NativeWorkstation.AttachmentTicket ticket = state.lastTicket();
        // A caller-release handoff answers with a 'released' acknowledgement (just like
        // Disconnect) and never grants an attachment. An unaffiliated Continue here handoff
        // instead returns a fresh controller ticket and must attach like Start/Resume.
        boolean releasedAck = ticket != null && ("released".equals(ticket.role)
                || "released".equals(ticket.scope) || "released".equals(state.phase()));
        boolean handoffOrDisconnect = "handoff".equals(pendingAction)
                || "disconnect".equals(pendingAction) || "end".equals(pendingAction);
        // The UI's Disconnect buttons call WorkHostState.disconnect() directly, so pendingAction
        // cannot identify the release. Retained resume state is the source of truth: only a
        // released Disconnect reply captures it (handoff and end discard it, and transport loss
        // clears the released ticket), so it alone decides whether to suspend for resume.
        boolean disconnectRetention = releasedAck
                && state.isDetached() && bridge.supportsReconnect()
                && state.hasRetainedResumeState();
        if (attachedTicket != null && revokedByStatus() && !disconnectRetention) {
            suppressCurrentTicket();
            state.revokeAttachment();
            detachSession();
            inputRouter.releaseHeldInput();
            surfaceRefreshAfterDetach();
            return;
        }
        boolean suppressed = ticket != null && ticket.token != null
                && ticket.token.equals(suppressedTicket);
        // A successful handoff/disconnect/end already clears hasAttachment(); a refused one keeps
        // the active attachment, so handoffOrDisconnect must not detach it here.
        boolean hold = !suppressed && !releasedAck
                && state.hasAttachment() && ticket != null && ticket.token != null
                && !ticket.token.isEmpty();
        if (!hold) {
            attachingTicket = null;
            // Work was ended, disconnected or taken over instead of resumed, or the PC withdrew the permission.
            if (clipboardKeptToResume && (releasedAck || !state.isDetached()
                    || !state.grants().canClipboardRead())) {
                clearClipboard();
            }
            if (disconnectRetention && attachedTicket != null) {
                stopPollLoop();
                clearLiveMediaOnLoss();
                inputRouter.releaseHeldInput();
                try {
                    bridge.releaseInput();
                } catch (RuntimeException ignored) {
                }
                boolean suspended;
                try {
                    suspended = bridge.suspendForResume();
                } catch (RuntimeException failure) {
                    suspended = false;
                }
                if (suspended) {
                    attachedTicket = null;
                    attachedPhase = null;
                    drainFileEvents();
                    surfaceRefreshAfterDetach();
                    if (refreshStatusAfterTransitions) state.refreshStatus();
                    return;
                }
                state.revokeAttachment();
                detachSession();
                surfaceRefreshAfterDetach();
                if (refreshStatusAfterTransitions) state.refreshStatus();
                return;
            }
            if (!bridge.isConnected() && bridge.supportsReconnect()
                    && !releasedAck && !handoffOrDisconnect && state.isDetached()) {
                // Reconnectable transport loss: keep resumable downloads and native handle alive.
                stopPollLoop();
                stopLiveMediaToResume();
                inputRouter.releaseHeldInput();
                attachedTicket = null;
                attachedPhase = null;
                surfaceRefreshAfterDetach();
            } else if (attachedTicket != null || bridge.isConnected()) {
                if ((releasedAck || suppressed) && state.hasAttachment()) {
                    state.revokeAttachment();
                }
                detachSession();
                surfaceRefreshAfterDetach();
                if (refreshStatusAfterTransitions) state.refreshStatus();
            } else if (releasedAck || handoffOrDisconnect) {
                if (releasedAck && state.hasAttachment()) {
                    state.revokeAttachment();
                }
                // Ensure held local input is released even if the bridge never attached.
                inputRouter.releaseHeldInput();
            }
            return;
        }
        if (Objects.equals(attachedTicket, ticket.token)
                || Objects.equals(attachingTicket, ticket.token)) {
            return;
        }
        final byte[] cert = hostCertDer == null ? new byte[0] : hostCertDer.clone();
        final WorkHostState.AttachmentIdentity targetIdentity = state.currentAttachmentIdentity();
        final String token = ticket.token;
        attachingTicket = token;
        Runnable doAttach = () -> {
            if (released || !Objects.equals(attachingTicket, token)) return;
            boolean attached;
            try {
                attached = bridge.attach(ticket, cert);
            } catch (RuntimeException failure) {
                attached = false;
            }
            final boolean succeeded = attached;
            runOnMain(() -> completeAttach(token, targetIdentity, ticket, succeeded));
        };
        if (autoPoll && transportExecutor != null && !transportExecutor.isShutdown()) {
            try {
                transportExecutor.execute(doAttach);
            } catch (RejectedExecutionException rejected) {
                attachingTicket = null;
            }
        } else if (!released) {
            doAttach.run();
        } else {
            attachingTicket = null;
        }
    }

    private void executeTransportCleanup(@NonNull Runnable cleanup) {
        ScheduledExecutorService executor = transportExecutor;
        if (autoPoll && executor != null && !executor.isShutdown()) {
            try {
                executor.execute(cleanup);
                return;
            } catch (RejectedExecutionException ignored) {
                // Fall back to synchronous cleanup when release() shut down the executor.
            }
        }
        cleanup.run();
    }

    private void completeAttach(@NonNull String token,
                                @Nullable WorkHostState.AttachmentIdentity identity,
                                @NonNull NativeWorkstation.AttachmentTicket ticket,
                                boolean attached) {
        if (released || !Objects.equals(attachingTicket, token)
                || (identity != null && !state.matchesAttachment(identity))) {
            if (attached && (released || Objects.equals(attachedTicket, token)
                    || (attachedTicket == null && attachingTicket == null))) {
                executeTransportCleanup(bridge::detach);
            }
            return;
        }
        attachingTicket = null;
        if (!attached) {
            attachedTicket = null;
            suppressedTicket = token;
            inputRouter.releaseHeldInput();
            host.onWorkError("attach", new NativeApiException(
                    NativeApiException.Kind.UNAVAILABLE,
                    str("ws_err_attach_transport_failed",
                            "Could not attach the second desktop session transport.")));
            return;
        }
        attachedTicket = token;
        clipboardKeptToResume = false;
        clipboardBridge.startSession();
        suppressedTicket = null;
        attachedRevision = state.revision();
        attachedPhase = state.phase();
        reconcilePendingTransfers(identity, ticket);
        bridge.setPresentationMode(presentationMode);
        syncBridgeCapabilities();
        Context screen = host.context() != null ? host.context() : appContext;
        if (state.matchesScreen() && state.grants().control && screen != null) {
            state.matchScreenOf(screen, false);
        }
        if (host.primarySurfaceHost() != null) {
            bindPrimarySurfaceHost(host.primarySurfaceHost());
        }
        if (!paused) {
            if (!manualInputReleased && !releasedByFocusLoss && state.isInputReleased()) {
                state.takeLocalInput();
                inputRouter.takeInput();
            }
            if (autoPoll) {
                syncLiveMediaGrants();
                startPollLoop();
            } else {
                pollSurfaces();
            }
        }
        if (refreshStatusAfterTransitions) {
            state.refreshStatus();
        }
    }

    /**
     * A fresh status read reporting a blocked, detached or ended phase after attachment proves
     * the host revoked or ended this visit. The pre-attach "ended" status is ignored because a
     * start/resume ticket arrives before the next status read.
     */
    private boolean revokedByStatus() {
        if (!state.hasStatus()) return false;
        String phase = state.phase();
        boolean dead = "blocked".equals(phase) || "detached".equals(phase)
                || "ended".equals(phase);
        if (dead) {
            return state.revision() != attachedRevision || !Objects.equals(attachedPhase, phase);
        }
        String grantRole = state.grants().role;
        if ("none".equals(grantRole) || "revoked".equals(grantRole)) {
            return state.revision() != attachedRevision;
        }
        NativeWorkstation.AttachmentTicket ticket = state.lastTicket();
        if (ticket != null && "control".equals(ticket.role) && !state.grants().control) {
            return state.revision() != attachedRevision;
        }
        return false;
    }

    private void syncInputReleased() {
        if (state.isInputReleased() && !inputRouter.isInputReleased()) {
            inputRouter.releaseAll();
        } else if (!state.isInputReleased() && inputRouter.isInputReleased()) {
            manualInputReleased = false;
            releasedByFocusLoss = false;
            focusRegainedWhilePaused = false;
            inputRouter.takeInput();
        }
    }

    private void surfaceRefreshAfterDetach() {
        surfaces = Collections.emptyList();
        WorkWindowSwitcher switcher = host.windowSwitcher();
        if (switcher != null) switcher.render();
    }

    private void suppressCurrentTicket() {
        if (attachedTicket != null) {
            suppressedTicket = attachedTicket;
        } else if (state.lastTicket() != null && state.lastTicket().token != null) {
            suppressedTicket = state.lastTicket().token;
        }
    }

    private void detachSession() {
        stopPollLoop();
        attachingTicket = null;
        pendingSwitch = null;
        manualInputReleased = false;
        releasedByFocusLoss = false;
        focusRegainedWhilePaused = false;
        clearPendingClipboardFileOp();
        clearLiveMediaOnLoss();
        clearAllPendingStagingFiles();
        webAuthnBridge.detach();
        webAuthnRequested = false;
        webAuthnHostStopped = false;
        if (attachedTicket != null || bridge.isConnected() || bridge.supportsReconnect()) {
            inputRouter.clearHeldInput();
            bridge.releaseInput();
            bridge.detach();
        }
        attachedTicket = null;
        attachedPhase = null;
    }

    private void clearAllPendingStagingFiles() {
        clearPendingClipboardFileOp();
        for (PendingDownload download : pendingDownloads.values()) {
            WorkFileStore.deleteQuietly(download.staging);
        }
        pendingDownloads.clear();
        for (PendingUpload upload : pendingUploads.values()) {
            WorkFileStore.deleteQuietly(upload.staging);
        }
        pendingUploads.clear();
    }

    private void disableProjection() {
        stopAgentPollLoop();
        clearAgentStatus();
        suppressCurrentTicket();
        state.revokeAttachment();
        detachSession();
        bindPrimarySurfaceHost(null);
        suppressedTicket = null;
        surfaces = Collections.emptyList();
        if (presentation != null) presentation.stop();
        if (projected) {
            projected = false;
            host.bindWorkState(null);
        }
    }

    private boolean requireControl(String action) {
        if (projected) return true;
        host.onWorkError(action, new NativeApiException(
                NativeApiException.Kind.INVALID_ARGUMENT,
                str("ws_err_control_unavailable",
                        "This PC can’t offer second desktop control right now.")));
        return false;
    }

    private void act(String action, Runnable call) {
        if (!requireControl(action)) return;
        pendingAction = action;
        // A new explicit intent may establish a fresh attachment; clear a stale suppression.
        suppressedTicket = null;
        call.run();
    }

    private static boolean isStatusUnavailable(@NonNull NativeApiException error) {
        if (error.getKind() == NativeApiException.Kind.UNAVAILABLE) return true;
        int status = error.getHttpStatus();
        if (status == 401 || status == 403 || status == 404 || status == 503) return true;
        String code = error.getCode();
        if (code == null) return false;
        return code.contains("forbidden") || code.contains("workstation_unavailable")
                || code.contains("workstation_not_available");
    }

    private String str(@NonNull String key, @NonNull String fallback) {
        Context context = appContext;
        if (context != null) {
            try {
                int id = context.getResources().getIdentifier(key, "string",
                        context.getPackageName());
                if (id != 0) return context.getString(id);
            } catch (RuntimeException ignored) {
            }
        }
        return fallback;
    }

    /** Detaches the transport, releases input and clears the bound destination. Idempotent. */
    public void release() {
        released = true;
        ACTIVE_BY_STATE.remove(state);
        agentListeners.clear();
        state.removeListener(this);
        state.revokeAttachment();
        inputRouter.releaseHeldInput();
        stopPollLoop();
        stopAgentPollLoop();
        clearLiveMediaOnLoss();
        clearAllPendingStagingFiles();
        webAuthnBridge.detach();
        disableProjection();
        videoDecoder.release();
        if (transportExecutor != null) {
            transportExecutor.shutdownNow();
        }
        if (ownsWorker && worker instanceof ExecutorService) {
            ((ExecutorService) worker).shutdownNow();
        }
        shutdownAgentSafetyWorker();
    }

    private void shutdownAgentSafetyWorker() {
        if (!ownsAgentSafetyWorker || !agentSafetyReaperStarted.compareAndSet(false, true)) return;
        drainAgentWorker(agentSafetyWorker, agentSafetyShutdownTimeoutMs);
        // Give the independent emergency POST its full network timeout even during teardown.
        drainAgentWorker(agentTakeoverWorker, agentTakeoverShutdownTimeoutMs);
    }

    private static void drainAgentWorker(Executor worker, long timeoutMs) {
        if (!(worker instanceof ExecutorService)) return;
        ExecutorService safetyService = (ExecutorService) worker;
        safetyService.shutdown();
        if (safetyService.isTerminated()) return;
        Thread reaper = new Thread(() -> {
            try {
                if (!safetyService.awaitTermination(timeoutMs, TimeUnit.MILLISECONDS)) {
                    safetyService.shutdownNow();
                }
            } catch (InterruptedException ignored) {
                Thread.currentThread().interrupt();
                safetyService.shutdownNow();
            }
        }, "nightjar-work-agent-safety-reaper");
        reaper.setDaemon(true);
        reaper.start();
    }

    @Override
    public String toString() {
        return "WorkSessionController{projected=" + projected
                + ",attached=" + (attachedTicket != null) + "}";
    }
}
