/** Live state and typed native-API operations for one Nightjar Work destination. */
package com.limelight.workstation;

import android.content.Context;
import android.content.SharedPreferences;
import android.hardware.display.DisplayManager;
import android.util.DisplayMetrics;
import android.net.Uri;
import android.os.Handler;
import android.os.Looper;
import android.os.SystemClock;

import androidx.annotation.NonNull;
import androidx.annotation.Nullable;

import com.limelight.LimeLog;
import com.limelight.nativeapi.HostEndpoint;
import com.limelight.nativeapi.NativeApiClient;
import com.limelight.nativeapi.NativeApiException;
import com.limelight.nativeapi.NativeApiTransport;
import com.limelight.nativeapi.NativeWorkstation;
import com.limelight.nvstream.jni.Json;
import com.limelight.nvstream.jni.NightjarUiPolicyJni;

import java.io.File;
import java.math.BigInteger;
import java.nio.charset.StandardCharsets;
import java.security.MessageDigest;
import java.util.ArrayList;
import java.util.Collections;
import java.util.LinkedHashMap;
import java.util.LinkedHashSet;
import java.util.List;
import java.util.Map;
import java.util.Objects;
import java.util.Set;
import java.util.concurrent.CopyOnWriteArrayList;
import java.util.concurrent.Executor;
import java.util.concurrent.Executors;
import java.util.concurrent.atomic.AtomicLong;

/**
 * Holds the current Workstation Mode projection and runs the seven
 * {@code /api/native/v1/workstation/*} routes through {@link NativeApiClient}. Every mutation is
 * explicit; merely restoring or binding the Work destination never starts a workstation or a
 * stream. Attachment tokens stay in memory only and are never logged or included in
 * {@link #toString()}.
 */
public final class WorkHostState {
    /** Receives state changes and operation errors on the configured callback executor. */
    public interface Listener {
        void onWorkStateChanged(@NonNull WorkHostState state);
        default void onWorkError(@NonNull String action, @NonNull NativeApiException error) { }
        /** The PC accepted to start a program. */
        default void onAppLaunched(long appId) { }
        /** Retained paused file state was revoked, mismatched or discarded; delete owned staging. */
        default void onRetainedFilesDiscarded() { }

        /**
         * Applies an explicitly confirmed presentation-scope switch to any live native session
         * before this state publishes the replacement ticket. Returning false fails the switch
         * closed; the exact previous ticket, identity, request and generation are supplied so a
         * listener can reject stale or mismatched updates.
         */
        default boolean onPresentationSwitchConfirmed(
                @NonNull NativeWorkstation.AttachmentTicket previousTicket,
                @NonNull NativeWorkstation.AttachmentTicket ticket,
                @NonNull AttachmentIdentity previousIdentity,
                @NonNull AttachmentIdentity updatedIdentity,
                long requestId, long generation) {
            return true;
        }
    }

    /**
     * Immutable identity binding async native-API calls, file staging, SAF picker results, and
     * presentation transitions to one exact local controller and attachment instance. Never
     * exposes secrets.
     */
    public static final class AttachmentIdentity {
        public final long instanceId;
        public final long epoch;
        public final long generation;
        public final long policyRevision;
        @NonNull public final String role;
        @NonNull public final String scope;

        public AttachmentIdentity(long instanceId, long epoch, long generation, long policyRevision,
                                  @Nullable String role, @Nullable String scope) {
            this.instanceId = instanceId;
            this.epoch = epoch;
            this.generation = generation;
            this.policyRevision = policyRevision;
            this.role = role == null ? "" : role;
            this.scope = scope == null ? "" : scope;
        }

        @Override
        public boolean equals(Object o) {
            if (this == o) return true;
            if (!(o instanceof AttachmentIdentity)) return false;
            AttachmentIdentity other = (AttachmentIdentity) o;
            return instanceId == other.instanceId
                    && epoch == other.epoch
                    && generation == other.generation
                    && role.equals(other.role)
                    && scope.equals(other.scope);
        }

        @Override
        public int hashCode() {
            return Objects.hash(instanceId, epoch, generation, role, scope);
        }

        @Override
        public String toString() {
            return "AttachmentIdentity{instanceId=" + instanceId + ",epoch=" + epoch
                    + ",generation=" + generation + ",role=" + role + ",scope=" + scope + "}";
        }
    }

    /** Optional seam allowing the controller/bridge to negotiate media after a host presentation switch. */
    public interface PresentationTransitionHandler {
        /** Outcome of initiating media negotiation for a host-accepted presentation switch. */
        enum Outcome {
            /** Transition committed immediately (no async video reply awaited). */
            COMMITTED,
            /** Async video bind negotiation started; completes upon verified video reply. */
            PENDING,
            /** Video negotiation could not start; caller must fail closed and reconcile Apps. */
            FAILED
        }

        @NonNull
        Outcome beginPresentationTransition(@NonNull AttachmentIdentity identity,
                                            @NonNull PresentationKind target);
    }

    /** Controller-owned seam invoked after an explicit local browser-code clipboard copy succeeds. */
    public interface LocalClipboardCopyHandler {
        /** Fences older inbound clipboard text/images for the exact attachment identity. */
        void onLocalBrowserCodeCopied(@NonNull AttachmentIdentity identity);
    }

    private static final class PendingPresentationTransition {
        final AttachmentIdentity identity;
        final PresentationKind target;
        final boolean disconnectViewers;

        PendingPresentationTransition(@NonNull AttachmentIdentity identity,
                                      @NonNull PresentationKind target,
                                      boolean disconnectViewers) {
            this.identity = identity;
            this.target = target;
            this.disconnectViewers = disconnectViewers;
        }
    }

    /**
     * Private local continuity snapshot for explicit resume across a detach or transport loss.
     * The binding is compared only for exact equality and never logged or shown.
     */
    private static final class RetainedContinuity {
        final String hostFingerprint;
        final String role;
        final String scope;
        final long generation;
        final boolean resumeBindingPresent;
        final boolean resumeBindingValid;
        @Nullable final String resumeBinding;
        final String tokenFingerprint;
        final boolean control;
        final boolean filesRead;
        final boolean filesWrite;
        final boolean clipboardRead;
        final boolean clipboardWrite;
        final long statusRevision;

        RetainedContinuity(String hostFingerprint, String role, String scope, long generation,
                           boolean resumeBindingPresent, boolean resumeBindingValid,
                           @Nullable String resumeBinding, String tokenFingerprint,
                           Grants grants, long statusRevision) {
            this.hostFingerprint = hostFingerprint;
            this.role = role;
            this.scope = scope;
            this.generation = generation;
            this.resumeBindingPresent = resumeBindingPresent;
            this.resumeBindingValid = resumeBindingValid;
            this.resumeBinding = resumeBinding;
            this.tokenFingerprint = tokenFingerprint;
            this.control = grants.control;
            this.filesRead = grants.filesRead;
            this.filesWrite = grants.filesWrite;
            this.clipboardRead = grants.clipboardRead;
            this.clipboardWrite = grants.clipboardWrite;
            this.statusRevision = statusRevision;
        }
    }

    /** Optional localized string resolver bound by Android UI views. */
    public interface TextProvider {
        @Nullable
        String resolve(@NonNull String key, @NonNull Object... args);
    }

    /** One controller or viewer member as reported by the host. */
    public static final class Member {
        public final String role;
        public final String device;
        public final long sinceUnixMs;
        public final long visit;

        public final boolean away;

        Member(String role, String device, long sinceUnixMs, long visit, boolean away) {
            this.away = away;
            this.role = role == null ? "unknown" : role;
            this.device = device == null ? "" : device;
            this.sinceUnixMs = sinceUnixMs;
            this.visit = visit;
        }
    }

    /** This device's live effective Work grants, exactly as the host reports them. */
    public static final class Grants {
        public final String role;
        public final boolean wan;
        public final boolean control;
        public final boolean terminal;
        public final boolean clipboardRead;
        public final boolean clipboardWrite;
        public final boolean filesRead;
        public final boolean filesWrite;
        public final boolean notifications;
        public final boolean approvalRequired;
        public final Set<String> peripherals;

        static final Grants NONE = new Grants(null, false, false, false, false, false,
                false, false, false, false, Collections.<String>emptySet());

        Grants(String role, boolean wan, boolean control, boolean terminal,
               boolean clipboardRead, boolean clipboardWrite, boolean filesRead,
               boolean filesWrite, boolean notifications, boolean approvalRequired,
               Set<String> peripherals) {
            this.role = role == null ? "unknown" : role;
            this.wan = wan;
            this.control = control;
            this.terminal = terminal;
            this.clipboardRead = clipboardRead;
            this.clipboardWrite = clipboardWrite;
            this.filesRead = filesRead;
            this.filesWrite = filesWrite;
            this.notifications = notifications;
            this.approvalRequired = approvalRequired;
            this.peripherals = Collections.unmodifiableSet(new LinkedHashSet<>(peripherals));
        }

        public boolean hasPeripheral(String peripheralClass) {
            return peripheralClass != null && peripherals.contains(peripheralClass);
        }

        /** True only when this caller holds control and the explicit security-key grant. */
        public boolean hasSecurityKey() {
            return control && hasPeripheral(NativeWorkstation.PERIPHERAL_SECURITY_KEY);
        }

        /** Host control bit plus clipboard-write grant; check the live controller attachment too. */
        public boolean canClipboardWrite() {
            return control && clipboardWrite;
        }

        /** Host control bit plus files-write grant; check the live controller attachment too. */
        public boolean canFilesWrite() {
            return control && filesWrite;
        }

        /** Host control bit plus clipboard-read grant; check the live controller attachment too. */
        public boolean canClipboardRead() {
            return control && clipboardRead;
        }

        /** Host control bit plus files-read grant; check the live controller attachment too. */
        public boolean canFilesRead() {
            return control && filesRead;
        }
    }

    /** One redacted autonomous-agent audit entry shown in the compact toolbar feed. */
    public static final class AgentActionItem {
        private final long timestampMs;
        @NonNull private final String tool;
        @NonNull private final String summary;
        @NonNull private final String outcome;

        public AgentActionItem(long timestampMs, @Nullable String tool,
                               @Nullable String summary, @Nullable String outcome) {
            this.timestampMs = timestampMs;
            this.tool = tool == null ? "" : tool;
            this.summary = summary == null ? "" : summary;
            this.outcome = outcome == null ? "" : outcome;
        }

        public long timestampMs() { return timestampMs; }
        @NonNull public String tool() { return tool; }
        @NonNull public String summary() { return summary; }
        @NonNull public String outcome() { return outcome; }

        @Override
        public boolean equals(Object o) {
            if (this == o) return true;
            if (!(o instanceof AgentActionItem)) return false;
            AgentActionItem other = (AgentActionItem) o;
            return timestampMs == other.timestampMs
                    && tool.equals(other.tool)
                    && summary.equals(other.summary)
                    && outcome.equals(other.outcome);
        }

        @Override
        public int hashCode() {
            return Objects.hash(timestampMs, tool, summary, outcome);
        }

        @Override
        public String toString() {
            return "AgentActionItem{timestampMs=" + timestampMs + ",tool=" + tool
                    + ",outcome=" + outcome + "}";
        }
    }

    /** Immutable projection of autonomous-agent control state for HUD chrome and toolbars. */
    public static final class AgentHudInfo {
        /** Maximum number of recent actions retained in {@link #recentActions()}. */
        public static final int MAX_RECENT_ACTIONS = 5;

        /** Default inactive snapshot used when no AI agent controls the session. */
        public static final AgentHudInfo INACTIVE = new AgentHudInfo(
                false, false, "", Collections.<AgentActionItem>emptyList());

        private final boolean active;
        private final boolean paused;
        @NonNull private final String takeoverHotkey;
        @NonNull private final List<AgentActionItem> recentActions;

        public AgentHudInfo(boolean active, boolean paused,
                            @Nullable String takeoverHotkey,
                            @Nullable List<AgentActionItem> recentActions) {
            this.active = active;
            this.paused = paused;
            this.takeoverHotkey = takeoverHotkey == null ? "" : takeoverHotkey;
            this.recentActions = capRecentActions(recentActions);
        }

        private static List<AgentActionItem> capRecentActions(
                @Nullable List<AgentActionItem> source) {
            if (source == null || source.isEmpty()) {
                return Collections.emptyList();
            }
            List<AgentActionItem> clean = new ArrayList<>(source.size());
            for (AgentActionItem item : source) {
                if (item != null) clean.add(item);
            }
            if (clean.isEmpty()) {
                return Collections.emptyList();
            }
            int from = Math.max(0, clean.size() - MAX_RECENT_ACTIONS);
            return Collections.unmodifiableList(new ArrayList<>(clean.subList(from, clean.size())));
        }

        public boolean active() { return active; }
        public boolean paused() { return paused; }
        @NonNull public String takeoverHotkey() { return takeoverHotkey; }
        @NonNull public List<AgentActionItem> recentActions() { return recentActions; }

        @Override
        public boolean equals(Object o) {
            if (this == o) return true;
            if (!(o instanceof AgentHudInfo)) return false;
            AgentHudInfo other = (AgentHudInfo) o;
            return active == other.active
                    && paused == other.paused
                    && takeoverHotkey.equals(other.takeoverHotkey)
                    && recentActions.equals(other.recentActions);
        }

        @Override
        public int hashCode() {
            return Objects.hash(active, paused, takeoverHotkey, recentActions);
        }

        @Override
        public String toString() {
            return "AgentHudInfo{active=" + active + ",paused=" + paused
                    + ",takeoverHotkey=" + takeoverHotkey
                    + ",recentActions=" + recentActions.size() + "}";
        }
    }

    /** Scoped rates only; never identifiers or content. */
    public static final class Telemetry {
        public final int videoRateMillihz;
        public final int bitrateKbps;
        public final long sampleAgeMs;

        Telemetry(int videoRateMillihz, int bitrateKbps, long sampleAgeMs) {
            this.videoRateMillihz = videoRateMillihz;
            this.bitrateKbps = bitrateKbps;
            this.sampleAgeMs = sampleAgeMs;
        }
    }

    /** Maximum opaque device key length accepted in an {@code invitees} entry. */
    public static final int MAX_INVITEE_DEVICE_LENGTH = 256;
    private static final int MAX_VIEWER_ROWS = 256;
    /** The questions after a lost connection come at once, 2 s later and 4 s after that, each once the one before has failed. */
    private static final int END_UNANSWERED_MOST = 3;
    private static final int MAX_INVITEE_ROWS = 128;
    // Exact English wire messages from older PCs that omit the refusal code.
    private static final String NO_WINDOW_AT_START =
            "Work didn't start, because its program opened no window that can be shown. Try again.";
    private static final String NO_WINDOW_AT_START_NEW =
            "The second desktop didn't start, because its program opened no window that can be shown. Try again.";
    private static final String NO_WINDOW_RIGHT_NOW =
            "Work is still running on the PC, but none of its windows can be shown right now. Try again in a moment.";
    private static final String NO_WINDOW_RIGHT_NOW_NEW =
            "The second desktop is still running on the PC, but none of its windows can be shown right now. Try again in a moment.";
    private static final int MAX_DISPLAY_NAME_LENGTH = 256;

    /** One viewer visit with the identifier needed for an exact removal. */
    public static final class Viewer {
        public final long visit;
        public final String role;
        public final String device;
        public final long sinceUnixMs;

        Viewer(long visit, String role, String device, long sinceUnixMs) {
            this.visit = visit;
            this.role = role == null ? "viewer" : role;
            this.device = device == null ? "" : device;
            this.sinceUnixMs = sinceUnixMs;
        }
    }

    /**
     * One paired device the host offers to the currently attached live controller for a one-use
     * viewer invitation. The opaque {@link #device} key is scoped to that controller attachment
     * and never shown in UI or debug output; {@link #name} is a display label only.
     */
    public static final class Invitee {
        @NonNull public final String device;
        @NonNull public final String name;
        /** True while a one-use 60-second Watch invitation is pending. */
        public final boolean invited;

        Invitee(@NonNull String device, @NonNull String name, boolean invited) {
            this.device = device;
            this.name = name;
            this.invited = invited;
        }

        @Override
        public String toString() {
            return "Invitee{name=" + name + ",invited=" + invited + "}";
        }
    }

    /** One workstation display in virtual desktop coordinates. */
    public static final class Display {
        public final long id;
        public final int x;
        public final int y;
        public final int width;
        public final int height;
        public final int scalePct;
        public final String orientation;
        public final boolean primary;

        public Display(long id, int x, int y, int width, int height, int scalePct,
                       String orientation, boolean primary) {
            this.id = id;
            this.x = x;
            this.y = y;
            this.width = width;
            this.height = height;
            this.scalePct = scalePct;
            this.orientation = orientation == null ? "landscape" : orientation;
            this.primary = primary;
        }

        public Display withScale(int nextScalePct) {
            // Rubylight 8.0 supports a single-panel DPI scale of 100-500%.
            return new Display(id, x, y, width, height, Math.max(100, Math.min(500, nextScalePct)),
                    orientation, primary);
        }

        public Display rotated() {
            String next;
            switch (orientation) {
                case "landscape": next = "portrait"; break;
                case "portrait": next = "landscape_flipped"; break;
                case "landscape_flipped": next = "portrait_flipped"; break;
                default: next = "landscape"; break;
            }
            int w = width;
            int h = height;
            if ((next.startsWith("portrait") && w > h) || (next.startsWith("landscape") && h > w)) {
                w = height;
                h = width;
            }
            return new Display(id, x, y, w, h, scalePct, next, primary);
        }

        public boolean isPortrait() {
            return orientation.startsWith("portrait");
        }
    }

    /** One workstation application state; no titles or PIDs travel on this route. */
    public static final class App {
        public final long appId;
        public final String state;
        @Nullable public final Long presentation;

        App(long appId, String state, @Nullable Long presentation) {
            this.appId = appId;
            this.state = state == null ? "unknown" : state;
            this.presentation = presentation;
        }

        boolean sameAs(App other) {
            return appId == other.appId && state.equals(other.state)
                    && Objects.equals(presentation, other.presentation);
        }
    }

    /** One workstation-scoped process with the PID and creation time verified on actions. */
    public static final class Process {
        public final int pid;
        public final long createdUnixMs;
        public final String kind;

        Process(int pid, long createdUnixMs, String kind) {
            this.pid = pid;
            this.createdUnixMs = createdUnixMs;
            this.kind = kind == null ? "unknown" : kind;
        }
    }

    /** One known peripheral and whether the workstation currently has it attached. */
    public static final class Peripheral {
        public final long id;
        public final String peripheralClass;
        public final boolean attached;

        Peripheral(long id, String peripheralClass, boolean attached) {
            this.id = id;
            this.peripheralClass = peripheralClass == null ? "unknown" : peripheralClass;
            this.attached = attached;
        }
    }

    /** The terminal app opened by the separate terminal grant. */
    public static final class Terminal {
        public final long appId;
        public final long sinceUnixMs;

        Terminal(long appId, long sinceUnixMs) {
            this.appId = appId;
            this.sinceUnixMs = sinceUnixMs;
        }
    }

    /** One live browser attach grant without its secret token. */
    public static final class BrowserGrant {
        public final long expiresUnixMs;
        @Nullable public final Long lastUsedUnixMs;

        BrowserGrant(long expiresUnixMs, @Nullable Long lastUsedUnixMs) {
            this.expiresUnixMs = expiresUnixMs;
            this.lastUsedUnixMs = lastUsedUnixMs;
        }
    }

    /** The newly issued browser attach token; answered exactly once and never logged. */
    public static final class IssuedBrowserGrant {
        public final String token;
        public final long expiresUnixMs;
        private final long codeDeadline;
        private final long deadline;

        IssuedBrowserGrant(String token, long expiresUnixMs, long codeDeadline, long deadline) {
            this.token = token;
            this.expiresUnixMs = expiresUnixMs;
            this.codeDeadline = codeDeadline;
            this.deadline = deadline;
        }

        /** At 0 the code has lapsed; a visit it opened in time goes on. */
        long codeRemainingMs() {
            return Math.max(0, codeDeadline - SystemClock.elapsedRealtime());
        }

        long remainingMs() {
            return Math.max(0, deadline - SystemClock.elapsedRealtime());
        }

        @Override
        public String toString() {
            return "IssuedBrowserGrant{expiresUnixMs=" + expiresUnixMs + "}";
        }
    }

    /** One offered file from the paired file channel; consent is required per entry. */
    public static final class FileOffer {
        public final String id;
        public final String name;
        public final String direction;
        public final long sizeBytes;
        public final boolean requiresConsent;
        public final long shareId;
        public final long sourceId;
        public final long version;
        @Nullable public final String sha256;
        public final long offerRevision;

        public FileOffer(String id, String name, String direction, long sizeBytes,
                         boolean requiresConsent) {
            this(id, name, direction, sizeBytes, requiresConsent, 0L, 0L, 0L, null, 0L);
        }

        public FileOffer(String id, String name, String direction, long sizeBytes,
                         boolean requiresConsent, long shareId, long sourceId, long version,
                         @Nullable String sha256, long offerRevision) {
            this.id = id == null ? "" : id;
            this.name = name == null ? "" : name;
            this.direction = direction == null ? "incoming" : direction;
            this.sizeBytes = sizeBytes;
            this.requiresConsent = requiresConsent;
            this.shareId = shareId;
            this.sourceId = sourceId;
            this.version = version;
            this.sha256 = sha256;
            this.offerRevision = offerRevision;
        }

        public boolean isWireBacked() {
            return shareId != 0 && sourceId != 0 && version != 0
                    && sha256 != null && sha256.length() == 64;
        }
    }

    /** One active or resumable file transfer; resume always needs fresh consent. */
    public static final class FileTransfer {
        public final String id;
        public final String name;
        public final String direction;
        public final long bytesDone;
        public final long totalBytes;
        public final String state;
        public final boolean resumable;
        /** True for a clipboard-files transfer, which additionally requires Clipboard grants. */
        public final boolean clipboard;

        public FileTransfer(String id, String name, String direction, long bytesDone,
                            long totalBytes, String state, boolean resumable) {
            this(id, name, direction, bytesDone, totalBytes, state, resumable, false);
        }

        public FileTransfer(String id, String name, String direction, long bytesDone,
                            long totalBytes, String state, boolean resumable, boolean clipboard) {
            this.id = id == null ? "" : id;
            this.name = name == null ? "" : name;
            this.direction = direction == null ? "incoming" : direction;
            this.bytesDone = bytesDone;
            this.totalBytes = totalBytes;
            this.state = state == null ? "active" : state;
            this.resumable = resumable;
            this.clipboard = clipboard;
        }

        public boolean isActive() { return "active".equals(state); }
        public boolean isInProgress() {
            return isActive() || "negotiating".equals(state) || "uploading".equals(state)
                    || "downloading".equals(state) || "finishing".equals(state);
        }
        public boolean canCancel() {
            return isInProgress() || "resumable".equals(state);
        }
        public boolean isResumable() { return resumable || "resumable".equals(state); }
        public boolean isCancelled() { return "cancelled".equals(state); }
    }

    /** Read-only summary of one shared folder or mounted drive. */
    public static final class MountSummary {
        public final String name;
        public final String path;
        public final String access;

        public MountSummary(String name, String path, String access) {
            this.name = name == null ? "" : name;
            this.path = path == null ? "" : path;
            this.access = access == null ? "read" : access;
        }
    }

    /** One location in the shared-folder browser trail. */
    public static final class BrowseCrumb {
        public final long shareId;
        @Nullable public final Long directoryEntryId;
        public final String name;

        BrowseCrumb(long shareId, @Nullable Long directoryEntryId, String name) {
            this.shareId = shareId;
            this.directoryEntryId = directoryEntryId;
            this.name = name == null ? "" : name;
        }
    }

    /** How the attached workstation is presented on this device. */
    public enum PresentationKind {
        APPS,
        FULL_DESKTOP
    }

    /** Controller-owned native file pump seam used by the Files view. */
    public interface FileTransferHandler {
        void startDownload(long shareId, @NonNull NativeWorkstation.FileEntrySummary entry,
                           long policyRevision, @Nullable Uri targetUri);

        void startUpload(@NonNull NativeWorkstation.PreparedUpload upload, @NonNull String name,
                         long size, @NonNull String sha256, @NonNull String stagingPath);

        void resumeTransfer(long transferId);

        void cancelTransfer(long transferId);

        default boolean startClipboardFileDownload(@NonNull FileOffer offer,
                                                   @Nullable Uri targetUri) {
            return false;
        }

        default boolean startClipboardFileUpload(@NonNull String name, long size,
                                                 @NonNull String sha256,
                                                 @NonNull String stagingPath) {
            return false;
        }
    }

    /** Workstation image-quality presets. Lossless desktop is reported with a compatibility badge. */
    public enum QualityMode {
        TEXT_FULL_CHROMA("Text / full chroma"),
        DRAWING_3D("Drawing / 3D"),
        VIDEO("Video"),
        CREATIVE_COLOR("Creative color"),
        LOSSLESS_DESKTOP("Lossless desktop");

        public final String label;

        QualityMode(String label) { this.label = label; }
    }

    /** Workstation resource profiles. Balanced is the default. */
    public enum ResourceProfile {
        BALANCED("Balanced"),
        PROTECT_LOCAL_GAMING("Protect local gaming"),
        WORKSTATION_PRIORITY("Second desktop priority"),
        CUSTOM("Custom");

        public final String label;

        ResourceProfile(String label) { this.label = label; }
    }

    private interface Call<T> {
        T call() throws NativeApiException;
    }

    private static final AtomicLong NEXT_INSTANCE_ID = new AtomicLong(1L);

    private final long stateInstanceId = NEXT_INSTANCE_ID.getAndIncrement();
    private final NativeApiClient client;
    private final Executor worker;
    private final Executor attachWorker;
    private final Executor main;
    private final List<Listener> listeners = new CopyOnWriteArrayList<>();

    private final Set<Long> pinnedApps = new LinkedHashSet<>();
    private final Map<String, Boolean> peripheralClassEnabled = new LinkedHashMap<>();

    private volatile boolean hasStatus;
    private long revision;
    private volatile long generation;
    private volatile String phase = "ended";
    private boolean ready;
    @Nullable private Member controller;
    private List<Member> viewers = Collections.emptyList();
    private List<Invitee> invitees = Collections.emptyList();
    private boolean viewerListLoaded;
    private boolean inviteeListPresent;
    private long inviteeGeneration;
    private volatile long pendingViewerRequest;
    private volatile boolean pendingViewerMutation;
    private volatile Grants grants = Grants.NONE;
    private int displayCount;
    private int appCount;
    private int peripheralsAttached;
    @Nullable private Telemetry telemetry;

    @Nullable private volatile String attachmentToken;
    @Nullable private volatile String role;
    @Nullable private NativeWorkstation.AttachmentTicket lastTicket;
    @Nullable private RetainedContinuity retainedContinuity;
    /** This device's own entry as the controller, as the PC named it while attached. */
    @Nullable private Member ownVisit;
    private boolean lossOpen;
    @Nullable private AttachmentIdentity continuedAttachmentIdentity;
    @Nullable private NativeWorkstation.Refused lastRefusal;
    private boolean refusedPresentation;
    @Nullable private String lastMessage;
    @Nullable private String lastError;
    private long requestId;
    private long latestAttachRequest;
    private volatile boolean attachInFlight;
    @Nullable private volatile NativeApiTransport.WorkstationSessionHandle activeAttachHandle;
    /**
     * Disconnect, handoff or end, asked on this visit and not answered yet. When the connection goes
     * before the answer, that is no dropout: the PC ends a visit before it says so.
     */
    @Nullable private String leaving;
    /**
     * The PC refused, or the question failed. It can have ended the visit all the same, so only a
     * status that still names the visit shows that it goes on.
     */
    private boolean leavingFailed;
    /** Somebody ended Work, and the PC hasn't said yet what became of it. That takes it some seconds. */
    private boolean ending;
    /** The last status of the PC said that Work is still signing out. */
    private boolean pcEnding;
    /** How often the PC gave no answer since the connection went over that. */
    private int endUnanswered;
    private long latestStatusRequest;
    private boolean statusAsked;

    private long displaysRevision;
    private List<Display> displays = Collections.emptyList();
    private long appsRevision;
    private List<App> apps = Collections.emptyList();
    private List<Process> processes = Collections.emptyList();
    private List<Peripheral> peripherals = Collections.emptyList();
    @Nullable private Terminal terminal;
    private List<BrowserGrant> browserGrants = Collections.emptyList();
    @Nullable private IssuedBrowserGrant issuedBrowserGrant;
    private volatile long pendingBrowserRequest;

    private boolean useClipboardRead = true;
    private boolean useClipboardWrite = true;
    private boolean useNotifications = true;
    private boolean securityKeyCapability;
    private boolean recording;
    private boolean inputReleased;
    @NonNull private volatile AgentHudInfo agentHud = AgentHudInfo.INACTIVE;
    @Nullable private WorkWebAuthnBridge webAuthnBridge;

    private QualityMode qualityMode = QualityMode.TEXT_FULL_CHROMA;
    private ResourceProfile resourceProfile = ResourceProfile.BALANCED;
    private int customCpuLimitPercent = 50;
    private int customBandwidthLimitKbps = 45000;
    private int customFrameRateLimitHz = 60;
    private int customGpuLimitPercent = 50;
    @Nullable private SharedPreferences videoChoices;
    @Nullable private VideoLimits pcVideoLimits;

    /** The PC's current stream targets, kept separate from this device's saved choices. */
    public static final class VideoLimits {
        public final ResourceProfile profile;
        public final int fps;
        public final int bitrateKbps;

        private VideoLimits(ResourceProfile profile, int fps, int bitrateKbps) {
            this.profile = profile;
            this.fps = fps;
            this.bitrateKbps = bitrateKbps;
        }

        @Nullable static VideoLimits read(@Nullable Json.Obj caps) {
            Json.Obj video = caps == null ? null : caps.optObject("video_limits");
            if (video == null) return null;
            int fps = video.optInt("target_fps", 0);
            int kbps = video.optInt("target_bitrate_kbps", 0);
            if (fps < 1 || fps > 1000 || kbps < 1 || kbps > 1000000) return null;
            try {
                ResourceProfile profile = ResourceProfile.valueOf(video.optString("profile", "")
                        .toUpperCase(java.util.Locale.ROOT));
                return new VideoLimits(profile, fps, kbps);
            } catch (IllegalArgumentException unknownProfile) {
                return null;
            }
        }
    }

    @Nullable public VideoLimits pcVideoLimits() { return pcVideoLimits; }

    /** Pairing identity, rather than a mutable PC name or network address. */
    void loadVideoChoices(@NonNull Context context) {
        String pairing = hostPairingFingerprint();
        if (pairing.isEmpty()) return;
        SharedPreferences store = context.getSharedPreferences("work.video." + pairing, Context.MODE_PRIVATE);
        videoChoices = store;
        try {
            QualityMode quality = QualityMode.valueOf(store.getString("quality", qualityMode.name()));
            ResourceProfile profile = ResourceProfile.valueOf(store.getString("profile", resourceProfile.name()));
            int cpu = store.getInt("cpu", customCpuLimitPercent);
            int bandwidth = store.getInt("kbps", customBandwidthLimitKbps);
            int fps = store.getInt("fps", customFrameRateLimitHz);
            int gpu = store.getInt("gpu", customGpuLimitPercent);
            qualityMode = quality;
            resourceProfile = profile;
            updateCustomLimits(cpu, bandwidth, fps, gpu);
        } catch (IllegalArgumentException | ClassCastException invalid) {
            // Keep the defaults if a saved mode is no longer available.
        }
    }

    private void saveVideoChoices() {
        if (videoChoices != null) {
            videoChoices.edit().putString("quality", qualityMode.name())
                    .putString("profile", resourceProfile.name())
                    .putInt("cpu", customCpuLimitPercent).putInt("gpu", customGpuLimitPercent)
                    .putInt("kbps", customBandwidthLimitKbps).putInt("fps", customFrameRateLimitHz)
                    .apply();
        }
    }

    private List<FileOffer> fileOffers = Collections.emptyList();
    private List<MountSummary> mounts = Collections.emptyList();
    private List<FileTransfer> transfers = Collections.emptyList();

    private NativeWorkstation.Capabilities capabilities = new NativeWorkstation.Capabilities(null);
    private boolean microphoneActive;
    private PresentationKind presentationKind = PresentationKind.APPS;
    private List<NativeWorkstation.ShareSummary> shares = Collections.emptyList();
    private List<NativeWorkstation.FileEntrySummary> directoryEntries = Collections.emptyList();
    @Nullable private Long currentShareId;
    @Nullable private String currentShareName;
    private boolean currentShareReadOnly;
    @Nullable private String nextDirectoryCursor;
    private long filesPolicyRevision;
    private final List<BrowseCrumb> browseTrail = new ArrayList<>();
    @Nullable private FileTransferHandler fileTransferHandler;
    @Nullable private PresentationTransitionHandler presentationTransitionHandler;
    @Nullable private LocalClipboardCopyHandler localClipboardCopyHandler;
    @Nullable private TextProvider textProvider;
    private long attachmentEpoch;
    @Nullable private volatile AttachmentIdentity currentIdentity;
    private long browseEpoch;
    private long latestSharesRequest;
    // A grant restored while a picker, hash or request is in flight must
    // never revive the earlier choice. Unrelated directions stay usable.
    private volatile long readRevision;
    private volatile long writeRevision;
    private long clipboardReadRevision;
    private long clipboardWriteRevision;
    private boolean fileOperationInFlight;
    private boolean fullDesktopTransitionInFlight;
    private long presentationRollbackSeq;
    @Nullable private PendingPresentationTransition pendingPresentation;

    /** Uses a daemon background worker and delivers callbacks on the Android main thread. */
    public WorkHostState(@NonNull NativeApiClient client) {
        this(client, Executors.newSingleThreadExecutor(runnable -> {
            Thread thread = new Thread(runnable, "nightjar-workstation");
            thread.setDaemon(true);
            return thread;
        }), mainThreadExecutor(), Executors.newCachedThreadPool(runnable -> {
            Thread thread = new Thread(runnable, "nightjar-workstation-attach");
            thread.setDaemon(true);
            return thread;
        }));
    }

    /** Test/preview constructor with explicit executors. */
    public WorkHostState(@NonNull NativeApiClient client, @NonNull Executor worker,
                         @NonNull Executor main) {
        this(client, worker, main, worker);
    }

    /** Test constructor with a separate executor for long-running attach calls. */
    public WorkHostState(@NonNull NativeApiClient client, @NonNull Executor worker,
                         @NonNull Executor main, @NonNull Executor attachWorker) {
        if (client == null) throw new IllegalArgumentException("client");
        if (worker == null) throw new IllegalArgumentException("worker");
        if (main == null) throw new IllegalArgumentException("main");
        if (attachWorker == null) throw new IllegalArgumentException("attachWorker");
        this.client = client;
        this.worker = worker;
        this.attachWorker = attachWorker;
        this.main = main;
    }

    private static Executor mainThreadExecutor() {
        Looper looper = Looper.getMainLooper();
        if (looper == null) return Runnable::run;
        Handler handler = new Handler(looper);
        return handler::post;
    }

    public void setListener(@Nullable Listener listener) {
        listeners.clear();
        if (listener != null) listeners.add(listener);
    }

    public void addListener(@NonNull Listener listener) {
        if (listener != null) listeners.add(listener);
    }

    public void removeListener(@NonNull Listener listener) {
        listeners.remove(listener);
    }

    // ------------------------------------------------------------------
    // Read-only projection
    // ------------------------------------------------------------------

    public boolean hasStatus() { return hasStatus; }
    public long revision() { return revision; }
    public long generation() { return generation; }
    public String phase() { return phase; }
    public boolean isReady() { return ready; }
    public boolean isActive() { return "active".equals(phase); }
    public boolean isDetached() { return "detached".equals(phase); }
    public boolean isBlocked() { return "blocked".equals(phase); }
    public boolean isEnded() { return !hasStatus || "ended".equals(phase); }
    @Nullable public Member controller() { return controller; }
    public List<Member> viewers() { return viewers; }

    /**
     * Eligible paired devices for the currently attached live controller, in host order.
     * Empty when detached, not the live controller, or when the host omitted {@code invitees}.
     */
    @NonNull public List<Invitee> invitees() {
        if (!hasLiveControlAttachment() || inviteeGeneration != generation) {
            return Collections.emptyList();
        }
        return invitees;
    }

    /** True when the last accepted viewer snapshot explicitly listed eligible devices. */
    public boolean hasInviteeSnapshot() {
        return inviteeListPresent && hasLiveControlAttachment() && inviteeGeneration == generation;
    }

    /** True after a viewer snapshot was accepted for the current attachment generation. */
    public boolean hasViewerListLoaded() { return viewerListLoaded; }

    /** True while a viewer list refresh, invite or removal request is in flight. */
    public boolean viewerRequestPending() { return pendingViewerRequest != 0; }

    /** True when this attachment is the active controller and may invite or remove viewers. */
    public boolean canManageViewers() { return hasLiveControlAttachment(); }
    public Grants grants() { return grants; }
    public int displayCount() { return displayCount; }
    public int appCount() { return appCount; }
    public int peripheralsAttached() { return peripheralsAttached; }
    @Nullable public Telemetry telemetry() { return telemetry; }
    public String role() { return role == null ? grants.role : role; }
    public boolean hasAttachment() { return attachmentToken != null && !attachmentToken.isEmpty(); }
    @Nullable public NativeWorkstation.AttachmentTicket lastTicket() { return lastTicket; }
    @Nullable public NativeWorkstation.Refused lastRefusal() { return lastRefusal; }
    boolean refusedPresentation() { return lastRefusal != null && refusedPresentation; }
    @Nullable public String lastMessage() { return lastMessage; }
    @Nullable public String lastError() { return lastError; }

    /**
     * True only while this device holds the exact live controller attachment on the current
     * generation and active phase. A viewer visit with saved control bits, detached or stale
     * identities, or transferred attachments never satisfy this predicate.
     */
    public boolean hasLiveControlAttachment() {
        AttachmentIdentity live = currentAttachmentIdentity();
        return live != null && live.generation == generation
                && "control".equals(live.role) && "control".equals(role)
                && grants.control && "control".equals(grants.role) && isActive();
    }

    /** True only while attached as the live controller with Clipboard and Files write. */
    public boolean canSendClipboardFiles() {
        return hasLiveControlAttachment()
                && grants.canClipboardWrite() && grants.canFilesWrite();
    }

    /** True only while attached as the live controller with Clipboard and Files read. */
    public boolean canAcceptClipboardFiles() {
        return hasLiveControlAttachment()
                && grants.canClipboardRead() && grants.canFilesRead();
    }

    /** True only while attached as the live controller with Files read or write. */
    public boolean canBrowseFiles() {
        return hasLiveControlAttachment()
                && (grants.canFilesRead() || grants.canFilesWrite());
    }

    /** True only while attached as the live controller with Files read. */
    public boolean canReadFiles() {
        return hasLiveControlAttachment() && grants.canFilesRead();
    }

    /** True only while attached as the live controller with Files write. */
    public boolean canWriteFiles() {
        return hasLiveControlAttachment() && grants.canFilesWrite();
    }

    long fileAccessRevision(boolean upload, boolean clipboard) {
        if (clipboard) return upload ? clipboardWriteRevision : clipboardReadRevision;
        return upload ? writeRevision : readRevision;
    }

    /** Matched live directional permissions for retrying an existing file transfer. */
    public boolean canResumeTransfer(@Nullable FileTransfer transfer) {
        if (transfer == null || !hasLiveControlAttachment()) return false;
        boolean upload = isUploadDirection(transfer.direction);
        if (transfer.clipboard) {
            return upload ? grants.canClipboardWrite() && grants.canFilesWrite()
                    : grants.canClipboardRead() && grants.canFilesRead();
        }
        return upload ? grants.canFilesWrite() : grants.canFilesRead();
    }

    static boolean isUploadDirection(@Nullable String direction) {
        return "upload".equalsIgnoreCase(direction) || "outgoing".equalsIgnoreCase(direction);
    }

    public List<Display> displays() { return displays; }
    public long displaysRevision() { return displaysRevision; }
    public List<App> apps() { return apps; }
    public long appsRevision() { return appsRevision; }
    public List<Process> processes() { return processes; }
    public List<Peripheral> peripherals() { return peripherals; }
    @Nullable public Terminal terminal() { return terminal; }
    public List<BrowserGrant> browserGrants() { return browserGrants; }
    @Nullable public IssuedBrowserGrant issuedBrowserGrant() {
        if (issuedBrowserGrant != null && issuedBrowserGrant.remainingMs() == 0) {
            issuedBrowserGrant = null;
            if (text("ws_msg_browser_grant_issued", "Browser code ready.").equals(lastMessage)) {
                lastMessage = text("ws_msg_browser_grant_revoked", "Browser access ended.");
            }
        }
        return issuedBrowserGrant;
    }

    boolean canInviteBrowser() {
        return hasLiveControlAttachment();
    }

    boolean browserRequestPending() { return pendingBrowserRequest != 0; }
    @Nullable String browserAddress() { return client.workstationBrowserAddress(); }

    public List<FileOffer> fileOffers() { return fileOffers; }
    public List<MountSummary> mounts() { return mounts; }
    public List<FileTransfer> transfers() { return transfers; }
    public NativeWorkstation.Capabilities capabilities() { return capabilities; }
    public List<NativeWorkstation.ShareSummary> shares() { return shares; }
    public List<NativeWorkstation.FileEntrySummary> directoryEntries() { return directoryEntries; }
    @Nullable public Long currentShareId() { return currentShareId; }
    @Nullable public String currentShareName() { return currentShareName; }
    public boolean currentShareReadOnly() { return currentShareReadOnly; }
    @Nullable public String nextDirectoryCursor() { return nextDirectoryCursor; }
    public long filesPolicyRevision() { return filesPolicyRevision; }
    public List<BrowseCrumb> browseTrail() {
        return Collections.unmodifiableList(browseTrail);
    }
    public boolean isMicrophoneActive() { return microphoneActive; }
    public PresentationKind presentationKind() { return presentationKind; }
    public boolean isPresentationTransitionPending() { return pendingPresentation != null; }
    @Nullable
    public PresentationKind pendingPresentationTarget() {
        return pendingPresentation == null ? null : pendingPresentation.target;
    }
    public void setFileTransferHandler(@Nullable FileTransferHandler handler) {
        fileTransferHandler = handler;
    }

    public boolean isPinned(long appId) { return pinnedApps.contains(appId); }
    public Set<Long> pinnedApps() { return Collections.unmodifiableSet(pinnedApps); }
    public QualityMode qualityMode() { return qualityMode; }
    public ResourceProfile resourceProfile() { return resourceProfile; }
    public int customCpuLimitPercent() { return customCpuLimitPercent; }
    public int customBandwidthLimitKbps() { return customBandwidthLimitKbps; }
    public int customFrameRateLimitHz() { return customFrameRateLimitHz; }
    public int customGpuLimitPercent() { return customGpuLimitPercent; }
    public boolean isRecording() { return recording; }
    public boolean isInputReleased() { return inputReleased; }
    @NonNull public AgentHudInfo agentHud() { return agentHud; }

    public boolean clipboardReadEnabled() { return grants.clipboardRead && useClipboardRead; }
    public boolean clipboardWriteEnabled() { return grants.clipboardWrite && useClipboardWrite; }
    public boolean notificationsEnabled() { return grants.notifications && useNotifications; }

    /** Additive host capability; false on older hosts or until the host verifies isolation. */
    public boolean supportsSecurityKeys() {
        return capabilities.securityKey && securityKeyCapability;
    }
    public boolean supportsWheelInput() { return capabilities.wheelInput; }
    public boolean supportsPenInput() { return capabilities.penInput; }
    public boolean supportsClipboardImages() { return capabilities.clipboardImage; }
    public boolean supportsFileCancel() { return capabilities.fileCancel; }
    public boolean supportsFilesDownload() { return capabilities.filesDownload; }
    public boolean supportsMultiApp() { return capabilities.multiApp; }
    public boolean supportsMicrophone() { return capabilities.microphone; }
    public boolean supportsDesktopPresentation() { return capabilities.desktopPresentation; }
    public boolean supportsWindowEnd() { return capabilities.windowEnd; }
    public boolean matchesScreen() { return capabilities.matchScreen; }
    boolean desktopPressRefused() { return capabilities.desktopPressRefused; }
    public boolean browserCodesExpire() { return capabilities.browserCodeExpiry; }

    public boolean securityKeyEnabled() {
        return supportsSecurityKeys() && grants.control
                && isPeripheralClassEnabled(NativeWorkstation.PERIPHERAL_SECURITY_KEY);
    }

    /** Optional controller-owned security-key bridge projected to the Work destination views. */
    @Nullable public WorkWebAuthnBridge webAuthnBridge() { return webAuthnBridge; }

    void setWebAuthnBridge(@Nullable WorkWebAuthnBridge bridge) { webAuthnBridge = bridge; }

    public boolean isPeripheralClassEnabled(String peripheralClass) {
        if (!grants.hasPeripheral(peripheralClass)) return false;
        Boolean local = peripheralClassEnabled.get(peripheralClass);
        return local == null || local;
    }

    public int audienceCount() {
        return viewers.size();
    }

    public boolean isSharing() {
        return !viewers.isEmpty();
    }

    // ------------------------------------------------------------------
    // Local presentation state
    // ------------------------------------------------------------------

    public void togglePinned(long appId) {
        if (!pinnedApps.remove(appId)) pinnedApps.add(appId);
        notifyChanged();
    }

    public void setQualityMode(@NonNull QualityMode mode) {
        qualityMode = mode == null ? QualityMode.TEXT_FULL_CHROMA : mode;
        saveVideoChoices();
        notifyChanged();
    }

    public void setResourceProfile(@NonNull ResourceProfile profile) {
        resourceProfile = profile == null ? ResourceProfile.BALANCED : profile;
        saveVideoChoices();
        notifyChanged();
    }

    public void setCustomLimits(int cpuPercent, int bandwidthKbps, int frameRateHz, int gpuPercent) {
        updateCustomLimits(cpuPercent, bandwidthKbps, frameRateHz, gpuPercent);
        saveVideoChoices();
        notifyChanged();
    }

    private void updateCustomLimits(int cpuPercent, int bandwidthKbps, int frameRateHz, int gpuPercent) {
        customCpuLimitPercent = clamp(cpuPercent, 5, 100);
        customBandwidthLimitKbps = Math.max(1000, bandwidthKbps);
        customFrameRateLimitHz = clamp(frameRateHz, 15, 240);
        customGpuLimitPercent = clamp(gpuPercent, 5, 100);
    }

    public void setClipboardReadEnabled(boolean on) {
        if (!grants.clipboardRead && on) {
            failLocal("clipboard read", text("ws_err_clipboard_read_denied",
                    "“Read clipboard” is off for this device on the PC."));
            return;
        }
        useClipboardRead = on;
        notifyChanged();
    }

    public void setClipboardWriteEnabled(boolean on) {
        if (!grants.clipboardWrite && on) {
            failLocal("clipboard write", text("ws_err_clipboard_write_denied",
                    "“Write clipboard” is off for this device on the PC."));
            return;
        }
        useClipboardWrite = on;
        notifyChanged();
    }

    public void setNotificationsEnabled(boolean on) {
        if (!grants.notifications && on) {
            failLocal("notifications", text("ws_err_notifications_denied",
                    "“Forward notifications” is off for this device on the PC."));
            return;
        }
        useNotifications = on;
        notifyChanged();
    }

    public void setRecording(boolean recording) {
        this.recording = recording;
        notifyChanged();
    }

    /** Updates the autonomous-agent HUD snapshot for toolbar and viewport indicators. */
    public void setAgentHud(@Nullable AgentHudInfo hud) {
        AgentHudInfo next = hud == null ? AgentHudInfo.INACTIVE : hud;
        if (next.equals(agentHud)) return;
        agentHud = next;
        notifyChanged();
    }

    /** Reflects whether the isolated microphone capture thread is actively forwarding audio. */
    public void setMicrophoneActive(boolean active) {
        if (microphoneActive == active) return;
        microphoneActive = active;
        notifyChanged();
    }

    /** Installs the optional host/bridge presentation confirmation seam. */
    public void setPresentationTransitionHandler(@Nullable PresentationTransitionHandler handler) {
        this.presentationTransitionHandler = handler;
    }

    /** Installs the optional controller-owned local browser-code clipboard fence seam. */
    public void setLocalClipboardCopyHandler(@Nullable LocalClipboardCopyHandler handler) {
        this.localClipboardCopyHandler = handler;
    }

    /**
     * Notifies the live controller that an explicit browser-code copy succeeded for the exact
     * attachment identity; stale identities are ignored locally.
     */
    public void notifyLocalBrowserCodeCopied(@NonNull AttachmentIdentity identity) {
        LocalClipboardCopyHandler handler = localClipboardCopyHandler;
        if (handler != null && matchesAttachment(identity)) {
            handler.onLocalBrowserCodeCopied(identity);
        }
    }

    /** Installs the optional localized string provider used by Android UI surfaces. */
    public void setTextProvider(@Nullable TextProvider provider) {
        this.textProvider = provider;
    }

    /** Immutable identity for the live attachment, or null when detached. */
    @Nullable
    public AttachmentIdentity currentAttachmentIdentity() {
        return hasAttachment() ? currentIdentity : null;
    }

    /** True only when {@code expected} still matches the currently active attachment. */
    public boolean matchesAttachment(@Nullable AttachmentIdentity expected) {
        AttachmentIdentity live = currentIdentity;
        String token = attachmentToken;
        return expected != null && live != null && token != null && !token.isEmpty()
                && live.equals(expected);
    }

    /**
     * Immediately invalidates the active attachment identity and clears local attachment state on
     * definitive host revocation (ended/blocked/detached status, auth error, or transport drop).
     */
    public void revokeAttachment() {
        cancelAttachQuietly();
        if (hasAttachment()) {
            // A live visit keeps its visible terminal transfer entry so queued publication can
            // mark it aborted; owned staging is still deleted and no retained state survives.
            retainedContinuity = null;
            continuedAttachmentIdentity = null;
            notifyRetainedFilesDiscarded();
        } else {
            discardRetainedResumeState();
        }
        invalidateAttachmentState();
        attachmentToken = null;
        if (lastTicket != null && !isReleasedTicket(lastTicket)) {
            lastTicket = null;
        }
        presentationKind = PresentationKind.APPS;
    }

    /** True when this exact attachment continued the retained state across a valid resume. */
    public boolean attachmentContinuedRetainedState(@Nullable AttachmentIdentity identity) {
        return identity != null && identity.equals(continuedAttachmentIdentity);
    }

    /** True while detached state is retained for an explicit, binding-checked resume. */
    public boolean hasRetainedResumeState() {
        return retainedContinuity != null;
    }

    /**
     * The connection was lost and the PC hasn't said what became of Work: it gives no answer, or
     * still names the lost visit.
     */
    public boolean isLossOpen() {
        return lossOpen && retainedContinuity != null;
    }

    /** Somebody asked to leave this visit, or the one whose connection was lost before the PC's answer. */
    boolean isLeaving() {
        return leaving != null;
    }

    /** Work is being ended: there is nothing to resume, and nothing to start yet. */
    public boolean isEnding() {
        return ending && (hasAttachment() || isLossOpen());
    }

    /** The PC still signs Work out, so its status is asked again. */
    boolean isPcEnding() {
        return pcEnding;
    }

    private void leave(String action) {
        leaving = action;
        leavingFailed = false;
        ending = "end".equals(action);
    }

    /** Fingerprint of the paired host, pinned certificate and local client identity. */
    @NonNull
    public String hostPairingFingerprint() {
        HostEndpoint endpoint = client.hostEndpoint();
        if (endpoint == null) return "";
        try {
            MessageDigest digest = MessageDigest.getInstance("SHA-256");
            digest.update(stringBytes(endpoint.hostUuid));
            digest.update((byte) 0);
            digest.update(stringBytes(endpoint.uniqueId));
            digest.update((byte) 0);
            digest.update(stringBytes(endpoint.serverCertificatePem));
            digest.update((byte) 0);
            if (endpoint.clientCertificateDer != null) {
                digest.update(endpoint.clientCertificateDer);
            }
            return hex(digest.digest());
        } catch (RuntimeException | java.security.NoSuchAlgorithmException unavailable) {
            return "";
        }
    }

    /** True when {@code next} is {@code previous} or the exact checked +1 public generation step. */
    public static boolean continuationGeneration(long previous, long next) {
        return next != 0 && (next == previous
                || (previous != -1L && next == previous + 1L));
    }

    /** Discards retained resume state and transfers, asking the controller to delete staging. */
    public void discardRetainedResumeState() {
        boolean hadRetained = retainedContinuity != null || !transfers.isEmpty()
                || !fileOffers.isEmpty();
        retainedContinuity = null;
        continuedAttachmentIdentity = null;
        transfers = Collections.emptyList();
        fileOffers = Collections.emptyList();
        if (hadRetained) notifyRetainedFilesDiscarded();
    }

    private void notifyRetainedFilesDiscarded() {
        for (Listener listener : listeners) listener.onRetainedFilesDiscarded();
    }

    @Nullable
    private RetainedContinuity captureContinuity() {
        NativeWorkstation.AttachmentTicket ticket = lastTicket;
        AttachmentIdentity identity = currentIdentity;
        if (ticket == null || identity == null || ticket.token == null || ticket.token.isEmpty()) {
            return null;
        }
        String ticketRole = ticket.role;
        String scope = ticket.scope;
        if (!"control".equals(ticketRole) || !"control".equals(identity.role)
                || scope == null || scope.isEmpty() || ticket.generation == 0) {
            return null;
        }
        String hostFingerprint = hostPairingFingerprint();
        if (hostFingerprint.isEmpty()) return null;
        boolean bindingPresent = ticket.resumeBindingPresent;
        boolean bindingValid = ticket.resumeBindingValid;
        String binding = bindingValid ? ticket.resumeBinding : null;
        return new RetainedContinuity(hostFingerprint, ticketRole, scope, ticket.generation,
                bindingPresent, bindingValid, binding,
                fingerprint(ticket.token.getBytes(StandardCharsets.UTF_8)), grants, revision);
    }

    private boolean retainedMatchesTicket(@Nullable RetainedContinuity retained,
                                          @NonNull NativeWorkstation.AttachmentTicket ticket) {
        if (retained == null || ticket.token == null || ticket.token.isEmpty()) return false;
        if (!"control".equals(retained.role) || !"control".equals(ticket.role)) return false;
        if (retained.hostFingerprint.isEmpty()
                || !retained.hostFingerprint.equals(hostPairingFingerprint())) return false;
        if (!retained.scope.equals(ticket.scope)) return false;
        if (!continuationGeneration(retained.generation, ticket.generation)) return false;
        if (retained.tokenFingerprint.equals(
                fingerprint(ticket.token.getBytes(StandardCharsets.UTF_8)))) return false;
        if (retained.resumeBindingPresent != ticket.resumeBindingPresent) return false;
        if (retained.resumeBindingPresent) {
            if (!retained.resumeBindingValid || !ticket.resumeBindingValid
                    || !Objects.equals(retained.resumeBinding, ticket.resumeBinding)) {
                return false;
            }
        } else if (ticket.generation != retained.generation) {
            // Older hosts offer no proof across a generation boundary.
            return false;
        }
        return grantsMatchSnapshot(retained, grants);
    }

    private static boolean grantsMatchSnapshot(RetainedContinuity retained, Grants current) {
        if (retained.control != current.control
                || retained.filesRead != current.filesRead
                || retained.filesWrite != current.filesWrite
                || retained.clipboardRead != current.clipboardRead
                || retained.clipboardWrite != current.clipboardWrite) {
            return false;
        }
        if (retained.control) return "control".equals(current.role);
        return !"none".equals(current.role) && !"revoked".equals(current.role);
    }

    private static List<FileTransfer> retainedTransfersForResume(List<FileTransfer> current) {
        List<FileTransfer> next = new ArrayList<>();
        for (FileTransfer transfer : current) {
            if (transfer == null || transfer.isCancelled() || "done".equals(transfer.state)
                    || "failed".equals(transfer.state)) {
                continue;
            }
            if (!transfer.isResumable() && !transfer.isInProgress()) continue;
            next.add(new FileTransfer(transfer.id, transfer.name, transfer.direction,
                    transfer.bytesDone, transfer.totalBytes, "resumable", true,
                    transfer.clipboard));
        }
        return Collections.unmodifiableList(next);
    }

    private static byte[] stringBytes(@Nullable String value) {
        return value == null ? new byte[0] : value.getBytes(StandardCharsets.UTF_8);
    }

    private static String fingerprint(byte[] value) {
        try {
            return hex(MessageDigest.getInstance("SHA-256").digest(value));
        } catch (java.security.NoSuchAlgorithmException unavailable) {
            return "";
        }
    }

    private static String hex(byte[] bytes) {
        final char[] digits = "0123456789abcdef".toCharArray();
        char[] out = new char[bytes.length * 2];
        for (int i = 0; i < bytes.length; i++) {
            int b = bytes[i] & 0xFF;
            out[i * 2] = digits[b >>> 4];
            out[i * 2 + 1] = digits[b & 0x0F];
        }
        return new String(out);
    }

    private static boolean isReleasedTicket(@Nullable NativeWorkstation.AttachmentTicket ticket) {
        return ticket != null
                && ("released".equals(ticket.role) || "released".equals(ticket.scope));
    }

    private static boolean sameTicket(@Nullable NativeWorkstation.AttachmentTicket first,
                                      @Nullable NativeWorkstation.AttachmentTicket second) {
        if (first == second) return true;
        if (first == null || second == null) return false;
        return Objects.equals(first.token, second.token)
                && first.generation == second.generation
                && Objects.equals(first.role, second.role)
                && Objects.equals(first.scope, second.scope)
                && first.resumeBindingPresent == second.resumeBindingPresent
                && Objects.equals(first.resumeBinding, second.resumeBinding);
    }

    /**
     * Structural validation for one host-confirmed real Apps/Desktop switch. The host keeps
     * the same live attachment token and generation, returns the target scope, and rotates
     * the optional private resume binding; a same-scope or malformed ticket is refused.
     */
    static boolean validPresentationTicketTransition(
            @Nullable NativeWorkstation.AttachmentTicket previous,
            @Nullable NativeWorkstation.AttachmentTicket next) {
        if (previous == null || next == null) return false;
        if (previous.token == null || previous.token.isEmpty()
                || !Objects.equals(previous.token, next.token)) {
            return false;
        }
        if (previous.generation == 0 || previous.generation != next.generation) return false;
        if (!"control".equals(previous.role) || !"control".equals(next.role)) return false;
        if (previous.scope == null || previous.scope.isEmpty()
                || !("apps".equals(next.scope) || "desktop".equals(next.scope))
                || previous.scope.equals(next.scope)) {
            return false;
        }
        if (!NativeWorkstation.WORK_ALPN.equals(next.workAlpn) || next.workPort <= 0) {
            return false;
        }
        if (previous.workAlpn != null && !Objects.equals(previous.workAlpn, next.workAlpn)) {
            return false;
        }
        if (previous.workPort > 0 && previous.workPort != next.workPort) return false;
        if (previous.resumeBindingPresent) {
            if (!previous.resumeBindingValid || !next.resumeBindingPresent
                    || !next.resumeBindingValid
                    || Objects.equals(previous.resumeBinding, next.resumeBinding)) {
                return false;
            }
        } else if (next.resumeBindingPresent && !next.resumeBindingValid) {
            return false;
        }
        return true;
    }

    private boolean validConfirmedPresentationTicket(
            @Nullable NativeWorkstation.AttachmentTicket previousTicket,
            @Nullable NativeWorkstation.SessionReply reply,
            long requestId, long expectedGeneration,
            @NonNull String targetScope) {
        if (previousTicket == null || reply == null || !reply.isTicket() || reply.ticket == null) {
            return false;
        }
        if (requestId == 0 || reply.requestId != requestId) return false;
        if (!sameTicket(previousTicket, lastTicket)
                || !Objects.equals(attachmentToken, previousTicket.token)) {
            return false;
        }
        if (expectedGeneration == 0 || generation != expectedGeneration
                || previousTicket.generation != expectedGeneration) {
            return false;
        }
        AttachmentIdentity current = currentIdentity;
        if (current == null || !matchesAttachment(current)
                || current.generation != expectedGeneration
                || !Objects.equals(current.scope, previousTicket.scope)
                || !Objects.equals(current.role, previousTicket.role)) {
            return false;
        }
        if (!"control".equals(role) || !grants.control) return false;
        NativeWorkstation.AttachmentTicket next = reply.ticket;
        if (next.generation != expectedGeneration) return false;
        if (targetScope == null || !targetScope.equals(next.scope)
                || targetScope.equals(previousTicket.scope)) {
            return false;
        }
        return validPresentationTicketTransition(previousTicket, next);
    }

    /**
     * Publishes one host-confirmed Apps/Desktop scope ticket while preserving live and paused
     * transfer state. Native listeners must acknowledge before state is committed so a stale or
     * mismatched live session fails closed instead of continuing with stale ticket metadata.
     */
    private boolean applyConfirmedPresentationTicket(
            @NonNull NativeWorkstation.AttachmentTicket previousTicket,
            @NonNull NativeWorkstation.AttachmentTicket ticket,
            @NonNull AttachmentIdentity previousIdentity,
            long requestId) {
        if (!sameTicket(previousTicket, lastTicket)
                || !matchesAttachment(previousIdentity)
                || !validPresentationTicketTransition(previousTicket, ticket)) {
            return false;
        }
        AttachmentIdentity updatedIdentity = new AttachmentIdentity(stateInstanceId,
                attachmentEpoch, ticket.generation, filesPolicyRevision,
                ticket.role, ticket.scope);
        for (Listener listener : listeners) {
            if (!listener.onPresentationSwitchConfirmed(previousTicket, ticket, previousIdentity,
                    updatedIdentity, requestId, ticket.generation)) {
                fullDesktopTransitionInFlight = false;
                pendingPresentation = null;
                revokeAttachment();
                failLocal("presentation", text("ws_err_full_desktop_refused",
                        "Couldn’t switch views. Try again."));
                return false;
            }
        }
        // A confirmed switch is not a detach: keep retained transfers, file offers and the
        // attachment epoch stable while publishing the new scope and rotated resume binding.
        retainedContinuity = null;
        continuedAttachmentIdentity = null;
        lastTicket = ticket;
        attachmentToken = ticket.token;
        generation = ticket.generation;
        role = ticket.role;
        lastRefusal = null;
        resetBrowserAccess();
        resetViewerAccess();
        currentIdentity = updatedIdentity;
        return true;
    }

    /** True while a file Stat/PrepareUpload or active wire transfer is in flight. */
    public boolean hasActiveFileTransfer() {
        if (fileOperationInFlight) return true;
        for (FileTransfer transfer : transfers) {
            if (transfer.isInProgress()) return true;
        }
        return false;
    }

    /** Selects Apps or initiates host-confirmed Full Desktop presentation. */
    public void setPresentationKind(@NonNull PresentationKind kind) {
        PresentationKind next = kind == null ? PresentationKind.APPS : kind;
        if (presentationKind == next) return;
        if (next == PresentationKind.APPS) {
            switchPresentation(PresentationKind.APPS, false, Collections.<Long>emptyList(),
                    currentIdentity);
            return;
        }
        if (!canEnterFullDesktop()) return;
        if (!viewers.isEmpty()) {
            failLocal("presentation", text("ws_err_full_desktop_viewers_confirm",
                    "Remove viewers before sharing the full desktop."));
            return;
        }
        switchPresentation(PresentationKind.FULL_DESKTOP, false, Collections.<Long>emptyList(),
                currentIdentity);
    }

    /** Captures a viewer identity key for audience-change detection during confirmation. */
    @NonNull
    public Set<String> captureViewerAudienceSnapshot() {
        Set<String> keys = new LinkedHashSet<>();
        for (Member viewer : viewers) {
            keys.add(viewerIdentityKey(viewer));
        }
        return Collections.unmodifiableSet(keys);
    }

    private static String viewerIdentityKey(Member member) {
        if (member.visit != 0) return "v:" + Long.toUnsignedString(member.visit);
        return "d:" + member.device + "@" + member.sinceUnixMs;
    }

    private boolean canEnterFullDesktop() {
        if (!capabilities.desktopPresentation) {
            failLocal("presentation", text("ws_err_full_desktop_not_advertised",
                    "This PC can’t show the full desktop. Check Second desktop in Rubylight on the PC."));
            return false;
        }
        if (!grants.control || "viewer".equals(role)) {
            failLocal("presentation", text("ws_err_full_desktop_controller_only",
                    "Only the device in control can show the full desktop."));
            return false;
        }
        if (!hasAttachment() || currentIdentity == null) {
            failLocal("presentation", text("ws_err_connect_first",
                    "Connect to the second desktop first."));
            return false;
        }
        return true;
    }

    /**
     * Atomically asks the host to disconnect active viewers and switch presentation to Full
     * Desktop via {@code POST /api/native/v1/workstation/session} ({@code switch_presentation}).
     */
    public void switchToFullDesktopDisconnectingViewers() {
        switchToFullDesktopDisconnectingViewers(captureViewerAudienceSnapshot(), currentIdentity);
    }

    /** Snapshot-bound Full Desktop transition disconnecting active viewers atomically on the host. */
    public void switchToFullDesktopDisconnectingViewers(@NonNull Set<String> confirmedAudience) {
        switchToFullDesktopDisconnectingViewers(confirmedAudience, currentIdentity);
    }

    /**
     * Identity-bound Full Desktop transition disconnecting active viewers atomically on the host.
     * Refuses cleanly if the dialog's captured {@code expectedIdentity} or viewer audience no
     * longer matches the live state.
     */
    public void switchToFullDesktopDisconnectingViewers(
            @NonNull Set<String> confirmedAudience,
            @Nullable AttachmentIdentity expectedIdentity) {
        if (expectedIdentity != null && !matchesAttachment(expectedIdentity)) {
            return;
        }
        if (presentationKind == PresentationKind.FULL_DESKTOP) return;
        if (!canEnterFullDesktop()) return;
        Set<String> liveAudience = captureViewerAudienceSnapshot();
        if (confirmedAudience == null || !liveAudience.equals(confirmedAudience)) {
            if (hasAttachment()) {
                refreshViewers();
            }
            failLocal("presentation", text("ws_err_full_desktop_audience_changed",
                    "The viewers changed before you confirmed who can watch."));
            return;
        }
        switchPresentation(PresentationKind.FULL_DESKTOP, true, Collections.<Long>emptyList(),
                expectedIdentity != null ? expectedIdentity : currentIdentity);
    }

    /**
     * Identity-bound Full Desktop transition reauthorizing exact active viewer visit IDs
     * atomically on the host via {@code POST /api/native/v1/workstation/session}.
     */
    public void switchToFullDesktopReauthorizingViewers(
            @NonNull List<Long> viewerVisitIds,
            @Nullable AttachmentIdentity expectedIdentity) {
        if (expectedIdentity != null && !matchesAttachment(expectedIdentity)) {
            return;
        }
        if (presentationKind == PresentationKind.FULL_DESKTOP) return;
        if (!canEnterFullDesktop()) return;
        if (viewerVisitIds == null || viewerVisitIds.isEmpty()) {
            failLocal("presentation", text("ws_err_full_desktop_viewers_confirm",
                    "Remove viewers before sharing the full desktop."));
            return;
        }
        Set<Long> unique = new LinkedHashSet<>();
        for (Long visit : viewerVisitIds) {
            if (visit == null || visit.longValue() == 0L || !unique.add(visit)) {
                failLocal("presentation", text("ws_err_full_desktop_refused",
                        "Couldn’t switch views. Try again."));
                return;
            }
        }
        Set<Long> liveVisits = new LinkedHashSet<>();
        boolean missingVisitId = false;
        for (Member viewer : viewers) {
            if (viewer.visit == 0L) {
                missingVisitId = true;
                break;
            }
            liveVisits.add(viewer.visit);
        }
        if (missingVisitId || liveVisits.size() != viewers.size() || !liveVisits.equals(unique)) {
            if (hasAttachment()) {
                refreshViewers();
            }
            failLocal("presentation", text("ws_err_full_desktop_audience_changed",
                    "The viewers changed before you confirmed who can watch."));
            return;
        }
        switchPresentation(PresentationKind.FULL_DESKTOP, false, new ArrayList<>(unique),
                expectedIdentity != null ? expectedIdentity : currentIdentity);
    }

    private String stillShowingApps(String reason) {
        return text("ws_still_showing_apps", "%1$s Still showing apps.", reason);
    }

    private void switchPresentation(@NonNull PresentationKind target,
                                    boolean disconnectViewers,
                                    @NonNull List<Long> reauthorizeViewers,
                                    @Nullable AttachmentIdentity expectedIdentity) {
        if (expectedIdentity == null || !matchesAttachment(expectedIdentity)) {
            return;
        }
        if (target == PresentationKind.FULL_DESKTOP) {
            if (!canEnterFullDesktop()) return;
        } else if (!hasAttachment() || currentIdentity == null) {
            failLocal("presentation", text("ws_err_connect_first",
                    "Connect to the second desktop first."));
            return;
        }
        if (fullDesktopTransitionInFlight || pendingPresentation != null) {
            failLocal("presentation", text("ws_err_full_desktop_in_progress",
                    "Wait for the current switch to finish."));
            return;
        }
        final AttachmentIdentity bound = currentIdentity;
        final String attachment = attachmentToken;
        final long gen = generation != 0 ? generation : 1;
        final long expectedGen = generation;
        final long expectedRev = revision;
        final long request = nextRequestId();
        final String wireTarget = target == PresentationKind.FULL_DESKTOP
                ? NativeWorkstation.PRESENTATION_DESKTOP
                : NativeWorkstation.PRESENTATION_APPS;
        final List<Long> reauthCopy = reauthorizeViewers.isEmpty()
                ? Collections.<Long>emptyList()
                : Collections.unmodifiableList(new ArrayList<>(reauthorizeViewers));
        presentationRollbackSeq++;
        fullDesktopTransitionInFlight = true;
        runForAttachment("presentation", bound, () -> client.workstationSession(
                NativeWorkstation.SessionRequest.switchPresentation(
                        attachment, gen, request, expectedGen, expectedRev,
                        wireTarget, disconnectViewers, reauthCopy)), reply -> {
            if (reply.isRefused()) {
                fullDesktopTransitionInFlight = false;
                pendingPresentation = null;
                lastRefusal = reply.refused;
                refusedPresentation = true;
                lastError = target == PresentationKind.FULL_DESKTOP
                        ? stillShowingApps(said(reply.refused)) : said(reply.refused);
                lastMessage = null;
                if (target == PresentationKind.FULL_DESKTOP) {
                    presentationKind = PresentationKind.APPS;
                }
                notifyChanged();
                if ("revision_conflict".equals(reply.refused.reason)
                        || "confirm_required".equals(reply.refused.reason)) {
                    if (hasAttachment()) {
                        refreshViewers();
                    }
                }
                return;
            }
            if (!reply.isTicket() || reply.ticket == null) {
                fullDesktopTransitionInFlight = false;
                pendingPresentation = null;
                if (target == PresentationKind.FULL_DESKTOP) {
                    presentationKind = PresentationKind.APPS;
                }
                failLocal("presentation", text("ws_err_full_desktop_refused",
                        "Couldn’t switch views. Try again."));
                return;
            }
            String confirmedScope = reply.ticket.scope;
            boolean matchesExpectedScope = target == PresentationKind.FULL_DESKTOP
                    ? NativeWorkstation.PRESENTATION_DESKTOP.equals(confirmedScope)
                    : NativeWorkstation.PRESENTATION_APPS.equals(confirmedScope);
            if (!matchesExpectedScope) {
                fullDesktopTransitionInFlight = false;
                pendingPresentation = null;
                if (target == PresentationKind.FULL_DESKTOP) {
                    presentationKind = PresentationKind.APPS;
                }
                failLocal("presentation", text("ws_err_full_desktop_refused",
                        "Couldn’t switch views. Try again."));
                return;
            }
            if (target == PresentationKind.FULL_DESKTOP
                    && (!capabilities.desktopPresentation || !grants.control
                            || "viewer".equals(role))) {
                fullDesktopTransitionInFlight = false;
                pendingPresentation = null;
                presentationKind = PresentationKind.APPS;
                failLocal("presentation", text("ws_err_full_desktop_refused",
                        "Couldn’t switch views. Try again."));
                return;
            }
            NativeWorkstation.AttachmentTicket previousTicket = lastTicket;
            if (!validConfirmedPresentationTicket(previousTicket, reply, request, expectedGen,
                    wireTarget)) {
                fullDesktopTransitionInFlight = false;
                pendingPresentation = null;
                if (target == PresentationKind.FULL_DESKTOP) {
                    presentationKind = PresentationKind.APPS;
                }
                failLocal("presentation", text("ws_err_full_desktop_refused",
                        "Couldn’t switch views. Try again."));
                return;
            }
            if (!applyConfirmedPresentationTicket(previousTicket, reply.ticket, bound, request)) {
                return;
            }
            AttachmentIdentity updatedIdentity = currentIdentity;
            if (updatedIdentity == null) {
                fullDesktopTransitionInFlight = false;
                pendingPresentation = null;
                return;
            }
            if (target == PresentationKind.FULL_DESKTOP && disconnectViewers) {
                viewers = Collections.emptyList();
            }
            PendingPresentationTransition pending = new PendingPresentationTransition(
                    updatedIdentity, target, disconnectViewers);
            if (presentationTransitionHandler == null) {
                commitPresentationTransition(pending);
                return;
            }
            pendingPresentation = pending;
            fullDesktopTransitionInFlight = true;
            PresentationTransitionHandler.Outcome outcome =
                    presentationTransitionHandler.beginPresentationTransition(
                            updatedIdentity, target);
            if (outcome == PresentationTransitionHandler.Outcome.COMMITTED) {
                commitPresentationTransition(pending);
            } else if (outcome == PresentationTransitionHandler.Outcome.PENDING) {
                // Keep presentationKind unchanged until the matching verified RWBN video reply arrives.
                lastMessage = target == PresentationKind.FULL_DESKTOP
                        ? text("ws_msg_switching_desktop",
                                "Switching to the full desktop…")
                        : text("ws_msg_switching_apps",
                                "Switching to apps…");
                notifyChanged();
            } else {
                pendingPresentation = null;
                String failure = text("ws_err_full_desktop_refused",
                        "Couldn’t switch views. Try again.");
                if (target == PresentationKind.FULL_DESKTOP) {
                    reconcileHostScopeToApps(updatedIdentity, failure);
                } else {
                    fullDesktopTransitionInFlight = false;
                    failLocal("presentation", failure);
                }
            }
        }, () -> {
            fullDesktopTransitionInFlight = false;
            pendingPresentation = null;
        });
    }

    /** Commits a pending presentation transition once the matching verified video bind arrives. */
    public void completePresentationTransition(@NonNull AttachmentIdentity identity,
                                               @NonNull PresentationKind target) {
        PendingPresentationTransition pending = pendingPresentation;
        if (pending == null || pending.target != target
                || !pending.identity.equals(identity) || !matchesAttachment(identity)) {
            return;
        }
        commitPresentationTransition(pending);
    }

    /**
     * Fails a pending presentation transition when video bind is refused or falls back to
     * standard video, reconciling the host scope back to {@code apps} when needed.
     */
    public void failPresentationTransition(@NonNull AttachmentIdentity identity,
                                           @Nullable String message) {
        PendingPresentationTransition pending = pendingPresentation;
        if (pending == null || !pending.identity.equals(identity)) {
            return;
        }
        pendingPresentation = null;
        String failure = (message == null || message.isEmpty())
                ? text("ws_err_full_desktop_refused",
                        "Couldn’t switch views. Try again.")
                : message;
        if (pending.target == PresentationKind.FULL_DESKTOP) {
            reconcileHostScopeToApps(identity, failure);
        } else {
            fullDesktopTransitionInFlight = false;
            failLocal("presentation", failure);
        }
    }

    private void commitPresentationTransition(@NonNull PendingPresentationTransition pending) {
        pendingPresentation = null;
        fullDesktopTransitionInFlight = false;
        presentationKind = pending.target;
        if (pending.target == PresentationKind.FULL_DESKTOP) {
            if (pending.disconnectViewers) {
                viewers = Collections.emptyList();
            }
            lastMessage = pending.disconnectViewers
                    ? text("ws_msg_switched_desktop_disconnected",
                            "Removed viewers and switched to the full desktop.")
                    : text("ws_msg_switched_desktop",
                            "Showing the full desktop.");
        } else {
            lastMessage = text("ws_msg_switched_apps",
                    "Showing apps.");
        }
        notifyChanged();
    }

    private static boolean isDefinitiveRollbackRevocation(@NonNull NativeApiException error,
                                                          boolean statusCall) {
        int code = error.getHttpStatus();
        if (code == 401 || code == 403) return true;
        return statusCall && (code == 404 || code == 503);
    }

    private void reconcileHostScopeToApps(@NonNull AttachmentIdentity bound,
                                          @NonNull String failureMessage) {
        if (!matchesAttachment(bound)
                || !NativeWorkstation.PRESENTATION_DESKTOP.equals(bound.scope)) {
            fullDesktopTransitionInFlight = false;
            presentationKind = PresentationKind.APPS;
            failLocal("presentation", failureMessage);
            return;
        }
        final String attachment = attachmentToken;
        if (attachment == null || attachment.isEmpty()) {
            fullDesktopTransitionInFlight = false;
            failLocal("presentation", failureMessage);
            return;
        }
        final long rollbackToken = ++presentationRollbackSeq;
        fullDesktopTransitionInFlight = true;
        final long fallbackGen = generation != 0 ? generation : 1;
        final long fallbackRev = revision;
        worker.execute(() -> {
            NativeWorkstation.Status freshStatus = null;
            NativeWorkstation.SessionReply reply = null;
            long replyRequest = 0;
            NativeApiException revocationError = null;
            String revocationAction = null;
            for (int attempt = 0; attempt < 2; attempt++) {
                try {
                    freshStatus = client.workstationStatus();
                } catch (NativeApiException error) {
                    if (isDefinitiveRollbackRevocation(error, true)) {
                        revocationError = error;
                        revocationAction = "status";
                        break;
                    }
                    // Fall back to latest known baseline if status fetch is transiently unavailable.
                } catch (RuntimeException ignored) {
                    // Fall back to latest known baseline if status fetch is transiently unavailable.
                }
                long gen = freshStatus != null && freshStatus.generation != 0
                        ? freshStatus.generation : fallbackGen;
                long expectedGen = freshStatus != null ? freshStatus.generation : fallbackGen;
                long expectedRev = freshStatus != null ? freshStatus.revision : fallbackRev;
                long request = nextRequestId();
                try {
                    reply = client.workstationSession(
                            NativeWorkstation.SessionRequest.switchPresentation(
                                    attachment, gen, request, expectedGen, expectedRev,
                                    NativeWorkstation.PRESENTATION_APPS, false,
                                    Collections.<Long>emptyList()));
                    replyRequest = request;
                } catch (NativeApiException error) {
                    reply = null;
                    if (isDefinitiveRollbackRevocation(error, false)) {
                        revocationError = error;
                        revocationAction = "presentation";
                    }
                    break;
                } catch (RuntimeException ignored) {
                    reply = null;
                    break;
                }
                if (reply != null && reply.isRefused() && reply.refused != null
                        && "revision_conflict".equals(reply.refused.reason) && attempt == 0) {
                    continue;
                }
                break;
            }
            NativeWorkstation.Status postStatus = freshStatus;
            if (revocationError == null
                    && reply != null && reply.isTicket() && reply.ticket != null
                    && NativeWorkstation.PRESENTATION_APPS.equals(reply.ticket.scope)) {
                try {
                    postStatus = client.workstationStatus();
                } catch (NativeApiException error) {
                    if (isDefinitiveRollbackRevocation(error, true)) {
                        revocationError = error;
                        revocationAction = "status";
                    }
                    // Keep the pre-rollback status baseline if post-rollback fetch fails transiently.
                } catch (RuntimeException ignored) {
                    // Keep the pre-rollback status baseline if post-rollback fetch fails transiently.
                }
            }
            final NativeWorkstation.Status latestStatus = postStatus;
            final NativeWorkstation.SessionReply finalReply = reply;
            final long finalReplyRequest = replyRequest;
            final NativeApiException finalRevocationError = revocationError;
            final String finalRevocationAction = revocationAction;
            main.execute(() -> {
                if (presentationRollbackSeq != rollbackToken || !matchesAttachment(bound)) {
                    // Stale rollback callback: never clear a newer transition's guard.
                    return;
                }
                fullDesktopTransitionInFlight = false;
                if (finalRevocationError != null && finalRevocationAction != null) {
                    reportError(finalRevocationAction, finalRevocationError);
                    return;
                }
                if (latestStatus != null) {
                    revision = latestStatus.revision;
                }
                NativeWorkstation.AttachmentTicket rollbackPrevious = lastTicket;
                boolean rollbackApplied = false;
                if (finalReply != null && finalReply.isTicket() && finalReply.ticket != null
                        && finalReplyRequest != 0
                        && validConfirmedPresentationTicket(rollbackPrevious, finalReply,
                                finalReplyRequest, bound.generation,
                                NativeWorkstation.PRESENTATION_APPS)) {
                    rollbackApplied = applyConfirmedPresentationTicket(rollbackPrevious,
                            finalReply.ticket, bound, finalReplyRequest);
                    if (!rollbackApplied && !hasAttachment()) {
                        // A rejecting listener already failed the switch closed.
                        return;
                    }
                }
                if (rollbackApplied) {
                    presentationKind = PresentationKind.APPS;
                    failLocal("presentation", stillShowingApps(failureMessage));
                } else {
                    // Rollback did not confirm Apps on the host: stay honest about Desktop scope
                    // and never overwrite the active attachment generation.
                    presentationKind = PresentationKind.FULL_DESKTOP;
                    String rollbackDetail = finalReply != null && finalReply.isRefused()
                            && finalReply.refused != null
                            && finalReply.refused.message != null
                            && !finalReply.refused.message.isEmpty()
                            ? said(finalReply.refused)
                            : text("ws_err_presentation_rollback_failed",
                                    "The PC couldn’t switch back to apps. Reconnect to the second desktop.");
                    failLocal("presentation", failureMessage + " " + rollbackDetail);
                }
            });
        });
    }

    /** Called by the controller on a transient transport loss; keeps file entries resumable. */
    public void markTransportLost() {
        retainedContinuity = captureContinuity();
        lossOpen = true;
        continuedAttachmentIdentity = null;
        invalidateAttachmentState();
        attachmentToken = null;
        lastTicket = null;
        phase = "detached";
        presentationKind = PresentationKind.APPS;
        if ("disconnect".equals(leaving) || "handoff".equals(leaving)) {
            // The visit is over either way, as somebody wanted.
            boolean handoff = "handoff".equals(leaving);
            if (handoff) discardRetainedResumeState();
            lastError = null;
            lastMessage = handoff ? text("ws_msg_handed_off", "Control handed off.")
                    : text("ws_msg_disconnected", "The second desktop is still running on the PC.");
        } else if (isEnding()) {
            // The PC hangs up first and then signs Work out.
            endUnanswered = 0;
            lastMessage = text("ws_msg_ending", "Signing out of the second desktop…");
        } else {
            sayConnectionLost();
        }
        inputReleased = false;
        notifyChanged();
    }

    private void sayConnectionLost() {
        lastMessage = text("ws_msg_connection_lost_resume",
                "Resume to reconnect to the second desktop.");
    }

    public void releaseLocalInput() {
        inputReleased = true;
        lastMessage = text("ws_msg_input_released", "Local input released.");
        notifyChanged();
    }

    public void takeLocalInput() {
        inputReleased = false;
        if (Objects.equals(lastMessage, text("ws_msg_input_released", "Local input released."))) lastMessage = null;
        notifyChanged();
    }

    /** Publishes inbound clipboard file offers received over {@code RWCB} for explicit consent. */
    public void upsertClipboardFileOffer(@NonNull WorkSessionBridge.ClipboardFileOffer wireOffer) {
        if (wireOffer == null || wireOffer.entries.isEmpty()) return;
        List<FileOffer> next = new ArrayList<>(fileOffers);
        for (int i = 0; i < wireOffer.entries.size(); i++) {
            WorkSessionBridge.ClipboardFileEntry entry = wireOffer.entries.get(i);
            String id = "clip-" + Long.toUnsignedString(wireOffer.revision)
                    + "-" + Long.toUnsignedString(entry.source) + "-" + i;
            boolean exists = false;
            for (FileOffer existing : next) {
                if (existing.id.equals(id)) {
                    exists = true;
                    break;
                }
            }
            if (!exists) {
                next.add(new FileOffer(id, entry.name, "download", entry.size, true,
                        entry.share, entry.source, entry.version, entry.sha256,
                        wireOffer.revision));
            }
        }
        fileOffers = Collections.unmodifiableList(next);
        notifyChanged();
    }

    public void setFileOffers(List<FileOffer> offers) {
        fileOffers = Collections.unmodifiableList(new ArrayList<>(
                offers == null ? Collections.<FileOffer>emptyList() : offers));
        notifyChanged();
    }

    public void addFileOffer(FileOffer offer) {
        if (offer == null) return;
        List<FileOffer> next = new ArrayList<>(fileOffers);
        next.add(offer);
        fileOffers = Collections.unmodifiableList(next);
        notifyChanged();
    }

    public void setMounts(List<MountSummary> mounts) {
        this.mounts = Collections.unmodifiableList(new ArrayList<>(
                mounts == null ? Collections.<MountSummary>emptyList() : mounts));
        notifyChanged();
    }

    public void setTransfers(List<FileTransfer> transfers) {
        this.transfers = Collections.unmodifiableList(new ArrayList<>(
                transfers == null ? Collections.<FileTransfer>emptyList() : transfers));
        notifyChanged();
    }

    /** Dismiss just the displayed offer. A later offer can reuse its identifier. */
    public void declineFileOffer(@NonNull FileOffer displayed) {
        List<FileOffer> next = new ArrayList<>(fileOffers);
        if (next.removeIf(offer -> offer == displayed)) {
            fileOffers = Collections.unmodifiableList(next);
            notifyChanged();
        }
    }

    /** Accepts an offered file only after explicit consent; wire offers negotiate RWBN kind 7. */
    public boolean acceptFileOffer(String offerId, boolean consent) {
        return acceptFileOffer(offerId, consent, null);
    }

    /** Accepts an offered file with explicit consent and optional SAF save destination. */
    public boolean acceptFileOffer(String offerId, boolean consent, @Nullable Uri targetUri) {
        if (!consent) {
            failLocal("file offer", text("ws_err_offer_consent_required",
                    "Consent is required before accepting a file offer."));
            return false;
        }
        if (!hasAttachment()) {
            failLocal("file offer", text("ws_err_connect_first",
                    "Connect to the second desktop first."));
            return false;
        }
        if (!hasLiveControlAttachment()) {
            failLocal("file offer", text("ws_err_control_unavailable",
                    "This PC can’t offer second desktop control right now."));
            return false;
        }
        if (hasActiveFileTransfer()) {
            failLocal("file offer", text("ws_err_transfer_in_progress",
                    "Finish or cancel the active file transfer first."));
            return false;
        }
        List<FileOffer> next = new ArrayList<>();
        FileOffer accepted = null;
        for (FileOffer offer : fileOffers) {
            if (offer.id.equals(offerId)) accepted = offer;
            else next.add(offer);
        }
        if (accepted == null) {
            failLocal("file offer", text("ws_err_offer_unavailable",
                    "That file offer is no longer available."));
            return false;
        }
        if (accepted.isWireBacked()) {
            if (!grants.canClipboardRead()) {
                failLocal("file offer", text("ws_err_clipboard_read_denied",
                        "“Read clipboard” is off for this device on the PC."));
                return false;
            }
            if (!grants.canFilesRead()) {
                failLocal("file offer", text("ws_err_files_read_denied",
                        "“Read files” is off for this device on the PC."));
                return false;
            }
            if (fileTransferHandler == null) {
                failLocal("file offer", text("ws_err_transport_not_attached",
                        "Second desktop file transport is not attached."));
                return false;
            }
            if (!fileTransferHandler.startClipboardFileDownload(accepted, targetUri)) {
                failLocal("file offer", text("ws_err_clipboard_file_failed",
                        "Could not start the offered clipboard file transfer."));
                return false;
            }
            fileOffers = Collections.unmodifiableList(next);
            lastMessage = text("ws_msg_accepted_offer", "Accepted %1$s", accepted.name);
            notifyChanged();
            return true;
        }
        if (isUploadDirection(accepted.direction) ? !grants.canFilesWrite()
                : !grants.canFilesRead()) {
            failLocal("file offer", text(isUploadDirection(accepted.direction)
                            ? "ws_err_files_write_denied" : "ws_err_files_read_denied",
                    isUploadDirection(accepted.direction)
                            ? "“Write files” is off for this device on the PC."
                            : "“Read files” is off for this device on the PC."));
            return false;
        }
        fileOffers = Collections.unmodifiableList(next);
        List<FileTransfer> transfersNext = new ArrayList<>(transfers);
        transfersNext.add(new FileTransfer(accepted.id, accepted.name, accepted.direction, 0,
                accepted.sizeBytes, "active", false, false));
        transfers = Collections.unmodifiableList(transfersNext);
        lastMessage = text("ws_msg_accepted_offer", "Accepted %1$s", accepted.name);
        notifyChanged();
        return true;
    }

    /** Announces and uploads a staged local file over clipboard files (RWBN kind 7). */
    public boolean sendClipboardFile(@NonNull String name, long size, @NonNull String sha256,
                                     @NonNull String stagingPath,
                                     @Nullable AttachmentIdentity expectedIdentity) {
        if (expectedIdentity != null && !matchesAttachment(expectedIdentity)) {
            deleteQuietly(stagingPath);
            return false;
        }
        if (!hasAttachment()) {
            deleteQuietly(stagingPath);
            failLocal("upload", text("ws_err_connect_first", "Connect to the second desktop first."));
            return false;
        }
        if (!hasLiveControlAttachment()) {
            deleteQuietly(stagingPath);
            failLocal("upload", text("ws_err_control_unavailable",
                    "This PC can’t offer second desktop control right now."));
            return false;
        }
        if (!grants.canClipboardWrite()) {
            deleteQuietly(stagingPath);
            failLocal("upload", text("ws_err_clipboard_write_denied",
                    "“Write clipboard” is off for this device on the PC."));
            return false;
        }
        if (!grants.canFilesWrite()) {
            deleteQuietly(stagingPath);
            failLocal("upload", text("ws_err_files_write_denied",
                    "“Write files” is off for this device on the PC."));
            return false;
        }
        if (hasActiveFileTransfer()) {
            deleteQuietly(stagingPath);
            failLocal("upload", text("ws_err_transfer_in_progress",
                    "Finish or cancel the active file transfer first."));
            return false;
        }
        if (fileTransferHandler == null
                || !fileTransferHandler.startClipboardFileUpload(name, size, sha256, stagingPath)) {
            deleteQuietly(stagingPath);
            failLocal("upload", text("ws_err_clipboard_file_failed",
                    "Could not start the offered clipboard file transfer."));
            return false;
        }
        notifyChanged();
        return true;
    }

    /** Resumes a transfer only after fresh consent on this attachment; waits for host acceptance. */
    public boolean resumeTransfer(String transferId, boolean freshConsent) {
        if (!freshConsent) {
            failLocal("file transfer", text("ws_err_resume_consent_required",
                    "Fresh consent is required before resuming a transfer."));
            return false;
        }
        if (hasActiveFileTransfer()) {
            failLocal("file transfer", text("ws_err_transfer_in_progress",
                    "Finish or cancel the active file transfer first."));
            return false;
        }
        FileTransfer matched = null;
        for (FileTransfer transfer : transfers) {
            if (transfer.id.equals(transferId) && transfer.isResumable()) {
                matched = transfer;
                break;
            }
        }
        if (matched == null) {
            failLocal("file transfer", text("ws_err_transfer_not_resumable",
                    "That transfer cannot be resumed."));
            return false;
        }
        if (!hasAttachment()) {
            failLocal("file transfer", text("ws_err_resume_needs_session",
                    "Connect to the second desktop to resume your download."));
            return false;
        }
        if (!hasLiveControlAttachment()) {
            failLocal("file transfer", text("ws_err_control_unavailable",
                    "This PC can’t offer second desktop control right now."));
            return false;
        }
        if (!canResumeTransfer(matched)) {
            boolean upload = isUploadDirection(matched.direction);
            if (matched.clipboard && upload && !grants.canClipboardWrite()) {
                failLocal("file transfer", text("ws_err_clipboard_write_denied",
                        "“Write clipboard” is off for this device on the PC."));
            } else if (matched.clipboard && !upload && !grants.canClipboardRead()) {
                failLocal("file transfer", text("ws_err_clipboard_read_denied",
                        "“Read clipboard” is off for this device on the PC."));
            } else {
                failLocal("file transfer", text(upload
                                ? "ws_err_files_write_denied" : "ws_err_files_read_denied",
                        upload ? "“Write files” is off for this device on the PC."
                                : "“Read files” is off for this device on the PC."));
            }
            return false;
        }
        Long nativeId = parseNativeTransferId(transferId);
        boolean wired = nativeId != null && fileTransferHandler != null;
        String nextState = wired ? "negotiating" : "active";
        boolean changed = false;
        List<FileTransfer> next = new ArrayList<>();
        for (FileTransfer transfer : transfers) {
            if (transfer.id.equals(transferId) && transfer.isResumable()) {
                next.add(new FileTransfer(transfer.id, transfer.name, transfer.direction,
                        transfer.bytesDone, transfer.totalBytes, nextState, false,
                        transfer.clipboard));
                changed = true;
            } else {
                next.add(transfer);
            }
        }
        if (!changed) {
            failLocal("file transfer", text("ws_err_transfer_not_resumable",
                    "That transfer cannot be resumed."));
            return false;
        }
        transfers = Collections.unmodifiableList(next);
        if (wired) {
            fileTransferHandler.resumeTransfer(nativeId);
            lastMessage = text("ws_msg_transfer_resuming", "Resuming transfer…");
        } else {
            lastMessage = text("ws_msg_transfer_resumed", "Transfer resumed.");
        }
        notifyChanged();
        return true;
    }

    public void cancelTransfer(String transferId) {
        List<FileTransfer> next = new ArrayList<>();
        boolean changed = false;
        for (FileTransfer transfer : transfers) {
            if (transfer.id.equals(transferId) && transfer.canCancel()) {
                next.add(new FileTransfer(transfer.id, transfer.name, transfer.direction,
                        transfer.bytesDone, transfer.totalBytes, "cancelled", false,
                        transfer.clipboard));
                changed = true;
            } else {
                next.add(transfer);
            }
        }
        if (!changed) return;
        // A separate Stat or PrepareUpload can be pending while a paused
        // transfer is cancelled. Only its own completion may clear that flag.
        transfers = Collections.unmodifiableList(next);
        Long nativeId = parseNativeTransferId(transferId);
        if (nativeId != null && fileTransferHandler != null) {
            fileTransferHandler.cancelTransfer(nativeId);
        }
        notifyChanged();
    }

    /** Applies one native file-pump progress/state event to the transfers list. */
    public void applyFileEvent(@NonNull WorkSessionBridge.FileEvent event) {
        applyFileEvent(event, false);
    }

    /** Applies one native file-pump event, recording whether it is a clipboard-files transfer. */
    public void applyFileEvent(@NonNull WorkSessionBridge.FileEvent event, boolean clipboard) {
        if (event == null) return;
        String id = Long.toUnsignedString(event.id);
        List<FileTransfer> next = new ArrayList<>();
        boolean replaced = false;
        for (FileTransfer transfer : transfers) {
            if (transfer.id.equals(id)) {
                // Never let a late native download "done" overwrite an already-cancelled transfer
                // without verified SAF publication.
                if ("download".equals(event.direction) && "done".equals(event.state)
                        && "cancelled".equals(transfer.state)) {
                    return;
                }
                String state = event.state;
                next.add(new FileTransfer(id, event.name.isEmpty() ? transfer.name : event.name,
                        event.direction, event.bytesDone,
                        event.totalBytes > 0 ? event.totalBytes : transfer.totalBytes,
                        state, "resumable".equals(state), transfer.clipboard || clipboard));
                replaced = true;
            } else {
                next.add(transfer);
            }
        }
        if (!replaced) {
            next.add(new FileTransfer(id, event.name, event.direction, event.bytesDone,
                    event.totalBytes, event.state, "resumable".equals(event.state), clipboard));
        }
        transfers = Collections.unmodifiableList(next);
        if ("done".equals(event.state) || "failed".equals(event.state)
                || "cancelled".equals(event.state) || "resumable".equals(event.state)) {
            fileOperationInFlight = false;
        }
        if ("failed".equals(event.state) && event.message != null) {
            lastError = event.message;
        }
        notifyChanged();
    }

    @Nullable
    private static Long parseNativeTransferId(@Nullable String id) {
        if (id == null || id.isEmpty()) return null;
        try {
            long value = Long.parseUnsignedLong(id);
            return value != 0 ? value : null;
        } catch (NumberFormatException ignored) {
            return null;
        }
    }

    /** Clears a stuck {@code negotiating} state when synchronous resume negotiation is rejected. */
    public void clearResumeNegotiation(long id, boolean keepResumable, @Nullable String message) {
        String key = Long.toUnsignedString(id);
        boolean changed = false;
        List<FileTransfer> next = new ArrayList<>();
        for (FileTransfer transfer : transfers) {
            if (transfer.id.equals(key) && "negotiating".equals(transfer.state)) {
                next.add(new FileTransfer(transfer.id, transfer.name, transfer.direction,
                        transfer.bytesDone, transfer.totalBytes,
                        keepResumable ? "resumable" : "failed", keepResumable,
                        transfer.clipboard));
                changed = true;
            } else {
                next.add(transfer);
            }
        }
        if (changed) {
            transfers = Collections.unmodifiableList(next);
            fileOperationInFlight = false;
            lastMessage = null;
            if (message != null && !message.isEmpty()) {
                lastError = message;
            }
            notifyChanged();
        }
    }

    /** Updates one transfer after Java finished publishing a downloaded file or failed to. */
    public void completeTransferPublication(long id, boolean success, @Nullable String message) {
        completeTransferPublication(id, success, false, message);
    }

    /** Updates one transfer after Java finishes, cancels, or fails verified SAF publication. */
    public void completeTransferPublication(long id, boolean success, boolean cancelled,
                                            @Nullable String message) {
        String key = Long.toUnsignedString(id);
        List<FileTransfer> next = new ArrayList<>();
        boolean changed = false;
        for (FileTransfer transfer : transfers) {
            if (transfer.id.equals(key)) {
                if (transfer.isCancelled()) {
                    next.add(transfer);
                } else {
                    String nextState = cancelled ? "cancelled" : (success ? "done" : "failed");
                    next.add(new FileTransfer(transfer.id, transfer.name, transfer.direction,
                            transfer.bytesDone, transfer.totalBytes, nextState, false,
                            transfer.clipboard));
                    changed = true;
                }
            } else {
                next.add(transfer);
            }
        }
        if (!changed) {
            fileOperationInFlight = false;
            return;
        }
        transfers = Collections.unmodifiableList(next);
        fileOperationInFlight = false;
        if (cancelled) {
            if (message != null && !message.isEmpty()) lastError = message;
        } else if (success) {
            lastMessage = text("ws_msg_download_saved", "Download saved.");
        } else {
            lastError = message == null
                    ? text("ws_err_download_save_failed", "Could not save the downloaded file.")
                    : message;
        }
        notifyChanged();
    }

    /** True when the given transfer id has already been marked cancelled. */
    public boolean isTransferCancelled(long id) {
        String key = Long.toUnsignedString(id);
        for (FileTransfer transfer : transfers) {
            if (transfer.id.equals(key)) return transfer.isCancelled();
        }
        return false;
    }

    // ------------------------------------------------------------------
    // Shared-folder browser and upload preparation
    // ------------------------------------------------------------------

    private void requireLiveFileAccess(boolean upload, boolean clipboard)
            throws NativeApiException {
        if (!hasLiveControlAttachment()) {
            throw new NativeApiException(NativeApiException.Kind.UNAVAILABLE,
                    text("ws_err_control_unavailable",
                            "This PC can’t offer second desktop control right now."));
        }
        if (clipboard) {
            if (upload) {
                if (!grants.canClipboardWrite()) {
                    throw new NativeApiException(NativeApiException.Kind.UNAVAILABLE,
                            text("ws_err_clipboard_write_denied",
                                    "“Write clipboard” is off for this device on the PC."));
                }
                if (!grants.canFilesWrite()) {
                    throw new NativeApiException(NativeApiException.Kind.UNAVAILABLE,
                            text("ws_err_files_write_denied",
                                    "“Write files” is off for this device on the PC."));
                }
            } else {
                if (!grants.canClipboardRead()) {
                    throw new NativeApiException(NativeApiException.Kind.UNAVAILABLE,
                            text("ws_err_clipboard_read_denied",
                                    "“Read clipboard” is off for this device on the PC."));
                }
                if (!grants.canFilesRead()) {
                    throw new NativeApiException(NativeApiException.Kind.UNAVAILABLE,
                            text("ws_err_files_read_denied",
                                    "“Read files” is off for this device on the PC."));
                }
            }
            return;
        }
        if (upload ? !grants.canFilesWrite() : !grants.canFilesRead()) {
            throw new NativeApiException(NativeApiException.Kind.UNAVAILABLE,
                    text(upload ? "ws_err_files_write_denied" : "ws_err_files_read_denied",
                            upload ? "“Write files” is off for this device on the PC."
                                    : "“Read files” is off for this device on the PC."));
        }
    }

    public void refreshShares() {
        final String attachment = attachmentToken;
        final long gen = generation != 0 ? generation : 1;
        final AttachmentIdentity bound = currentIdentity;
        if (attachment == null || attachment.isEmpty() || bound == null) {
            failLocal("files", text("ws_err_connect_first", "Connect to the second desktop first."));
            return;
        }
        if (!hasLiveControlAttachment()) {
            failLocal("files", text("ws_err_control_unavailable",
                    "This PC can’t offer second desktop control right now."));
            return;
        }
        if (!grants.canFilesRead() && !grants.canFilesWrite()) {
            failLocal("files", text("ws_err_files_grant_required",
                    "“Read files” must be on for this device to browse shared folders."));
            return;
        }
        final long request = nextRequestId();
        latestSharesRequest = request;
        runForAttachment("files", bound, () -> {
            if (!hasLiveControlAttachment()) {
                throw new NativeApiException(NativeApiException.Kind.UNAVAILABLE,
                        text("ws_err_control_unavailable",
                                "This PC can’t offer second desktop control right now."));
            }
            if (!grants.canFilesRead() && !grants.canFilesWrite()) {
                throw new NativeApiException(NativeApiException.Kind.UNAVAILABLE,
                        text("ws_err_files_grant_required",
                                "“Read files” must be on for this device to browse shared folders."));
            }
            return NativeWorkstation.FilesRequest.listShares(attachment, gen, request)
                    .post(client);
        }, reply -> {
            if (request != latestSharesRequest || !canBrowseFiles()) return;
            applyShares(reply);
            notifyChanged();
        }, null);
    }

    public void openShare(@NonNull NativeWorkstation.ShareSummary share) {
        if (share == null) return;
        if (!hasAttachment()) {
            failLocal("files", text("ws_err_connect_first", "Connect to the second desktop first."));
            return;
        }
        if (!hasLiveControlAttachment()) {
            failLocal("files", text("ws_err_control_unavailable",
                    "This PC can’t offer second desktop control right now."));
            return;
        }
        if (!grants.canFilesRead()) {
            failLocal("files", text("ws_err_files_read_denied",
                    "“Read files” is off for this device on the PC."));
            return;
        }
        if (!shares.contains(share)) return;
        browseEpoch++;
        currentShareId = share.shareId;
        currentShareName = share.name;
        currentShareReadOnly = share.readOnly;
        browseTrail.clear();
        browseTrail.add(new BrowseCrumb(share.shareId, null, share.name));
        directoryEntries = Collections.emptyList();
        nextDirectoryCursor = null;
        loadDirectoryPage(share.shareId, null, null, false);
    }

    public void openDirectory(@NonNull NativeWorkstation.FileEntrySummary entry) {
        if (entry == null || !entry.isDir || currentShareId == null) return;
        if (!hasLiveControlAttachment() || !grants.canFilesRead()) {
            loadDirectoryPage(currentShareId, null, null, false);
            return;
        }
        browseEpoch++;
        browseTrail.add(new BrowseCrumb(currentShareId, entry.entryId, entry.name));
        directoryEntries = Collections.emptyList();
        nextDirectoryCursor = null;
        loadDirectoryPage(currentShareId, entry.entryId, null, false);
    }

    public void navigateUp() {
        if (currentShareId == null || browseTrail.size() <= 1) return;
        if (!hasLiveControlAttachment() || !grants.canFilesRead()) {
            loadDirectoryPage(currentShareId, null, null, false);
            return;
        }
        browseEpoch++;
        browseTrail.remove(browseTrail.size() - 1);
        BrowseCrumb current = browseTrail.get(browseTrail.size() - 1);
        directoryEntries = Collections.emptyList();
        nextDirectoryCursor = null;
        loadDirectoryPage(current.shareId, current.directoryEntryId, null, false);
    }

    public void loadMoreDirectoryEntries() {
        if (currentShareId == null || nextDirectoryCursor == null) return;
        Long parent = browseTrail.isEmpty() ? null
                : browseTrail.get(browseTrail.size() - 1).directoryEntryId;
        loadDirectoryPage(currentShareId, parent, nextDirectoryCursor, true);
    }

    public void refreshDirectory() {
        if (currentShareId == null) {
            refreshShares();
            return;
        }
        if (!hasLiveControlAttachment() || !grants.canFilesRead()) {
            loadDirectoryPage(currentShareId, null, null, false);
            return;
        }
        browseEpoch++;
        Long parent = browseTrail.isEmpty() ? null
                : browseTrail.get(browseTrail.size() - 1).directoryEntryId;
        loadDirectoryPage(currentShareId, parent, null, false);
    }

    private void loadDirectoryPage(long shareId, @Nullable Long parentEntry,
                                   @Nullable String cursor, boolean append) {
        final String attachment = attachmentToken;
        final long gen = generation != 0 ? generation : 1;
        final AttachmentIdentity bound = currentIdentity;
        if (attachment == null || attachment.isEmpty() || bound == null) {
            failLocal("files", text("ws_err_connect_first", "Connect to the second desktop first."));
            return;
        }
        if (!hasLiveControlAttachment()) {
            failLocal("files", text("ws_err_control_unavailable",
                    "This PC can’t offer second desktop control right now."));
            return;
        }
        if (!grants.canFilesRead()) {
            failLocal("files", text("ws_err_files_read_denied",
                    "“Read files” is off for this device on the PC."));
            return;
        }
        final long expectedBrowseEpoch = browseEpoch;
        final long request = nextRequestId();
        runForAttachment("files", bound, () -> {
            requireLiveFileAccess(false, false);
            return NativeWorkstation.FilesRequest.listDirectory(
                    attachment, gen, request, shareId, parentEntry, cursor).post(client);
        }, reply -> {
            if (!hasLiveControlAttachment() || !grants.canFilesRead()) return;
            if (browseEpoch != expectedBrowseEpoch) return;
            if (currentShareId == null || currentShareId != shareId) return;
            Long currentParent = browseTrail.isEmpty() ? null
                    : browseTrail.get(browseTrail.size() - 1).directoryEntryId;
            if (!Objects.equals(currentParent, parentEntry)) return;
            if (reply.policyRevision != 0) filesPolicyRevision = reply.policyRevision;
            if (append) {
                List<NativeWorkstation.FileEntrySummary> combined =
                        new ArrayList<>(directoryEntries);
                combined.addAll(reply.entries);
                directoryEntries = Collections.unmodifiableList(combined);
            } else {
                directoryEntries = reply.entries;
            }
            nextDirectoryCursor = reply.nextCursor;
            notifyChanged();
        }, null);
    }

    /** Resolves one download with the live Stat reply before starting RWBN kind 11. */
    public void downloadEntry(@NonNull NativeWorkstation.FileEntrySummary entry) {
        downloadEntry(entry, null);
    }

    /** Resolves one download and saves it to the user-picked SAF document {@code targetUri}. */
    public void downloadEntry(@NonNull NativeWorkstation.FileEntrySummary entry,
                              @Nullable Uri targetUri) {
        Long share = currentShareId;
        if (share == null) {
            failLocal("download", text("ws_err_open_share_first", "Open a shared folder first."));
            return;
        }
        downloadEntry(share, entry, targetUri, currentIdentity);
    }

    /** Resolves one download for an explicit share (used after the SAF picker round trip). */
    public void downloadEntry(long shareId, @NonNull NativeWorkstation.FileEntrySummary entry,
                              @Nullable Uri targetUri) {
        downloadEntry(shareId, entry, targetUri, currentIdentity);
    }

    /** Resolves one download bound strictly to {@code expectedIdentity}. */
    public void downloadEntry(long shareId, @NonNull NativeWorkstation.FileEntrySummary entry,
                              @Nullable Uri targetUri,
                              @Nullable AttachmentIdentity expectedIdentity) {
        if (entry == null || entry.isDir) return;
        if (expectedIdentity != null && !matchesAttachment(expectedIdentity)) {
            return;
        }
        final String attachment = attachmentToken;
        final long gen = generation != 0 ? generation : 1;
        final AttachmentIdentity bound = currentIdentity;
        if (attachment == null || attachment.isEmpty() || bound == null) {
            failLocal("download", text("ws_err_connect_first", "Connect to the second desktop first."));
            return;
        }
        if (!hasLiveControlAttachment()) {
            failLocal("download", text("ws_err_control_unavailable",
                    "This PC can’t offer second desktop control right now."));
            return;
        }
        if (hasActiveFileTransfer()) {
            failLocal("download", text("ws_err_transfer_in_progress",
                    "Finish or cancel the active file transfer first."));
            return;
        }
        final Long share = shareId;
        if (!grants.canFilesRead()) {
            failLocal("download", text("ws_err_files_read_denied",
                    "“Read files” is off for this device on the PC."));
            return;
        }
        if (!capabilities.filesDownload) {
            failLocal("download", text("ws_err_files_download_not_advertised",
                    "This host does not advertise file downloads."));
            return;
        }
        if (fileTransferHandler == null) {
            failLocal("download", text("ws_err_transport_not_attached",
                    "Second desktop file transport is not attached."));
            return;
        }
        fileOperationInFlight = true;
        final long request = nextRequestId();
        final long selected = readRevision;
        runForAttachment("download", bound, () -> {
            requireLiveFileAccess(false, false);
            requireFileSelection(selected, readRevision);
            return NativeWorkstation.FilesRequest.stat(
                    attachment, gen, request, share, entry.entryId).post(client);
        }, reply -> {
            fileOperationInFlight = false;
            if (selected != readRevision) {
                failLocal("download", text("ws_err_download_aborted", "Download was cancelled before saving."));
                return;
            }
            if (reply.policyRevision != 0) filesPolicyRevision = reply.policyRevision;
            NativeWorkstation.FileEntrySummary live = reply.entry;
            if (live == null || live.sha256 == null || live.sha256.isEmpty()) {
                failLocal("download", text("ws_err_download_metadata_missing",
                        "The host did not return download metadata for this file."));
                return;
            }
            if (!hasLiveControlAttachment()) {
                failLocal("download", text("ws_err_control_unavailable",
                        "This PC can’t offer second desktop control right now."));
                return;
            }
            if (!capabilities.filesDownload || !grants.canFilesRead()) {
                failLocal("download", text("ws_err_files_read_denied",
                        "“Read files” is off for this device on the PC."));
                return;
            }
            if (fileTransferHandler != null) {
                fileTransferHandler.startDownload(share, live, reply.policyRevision, targetUri);
            }
            notifyChanged();
        }, () -> fileOperationInFlight = false);
    }

    /** Prepares an approved upload destination and hands the reservation to the controller. */
    public void prepareUpload(long shareId, @Nullable Long parentEntry, @NonNull String name,
                              long size, @NonNull String sha256, @NonNull String stagingPath) {
        prepareUpload(shareId, parentEntry, name, size, sha256, stagingPath, currentIdentity);
    }

    /** Prepares an approved upload strictly bound to {@code expectedIdentity}. */
    public void prepareUpload(long shareId, @Nullable Long parentEntry, @NonNull String name,
                              long size, @NonNull String sha256, @NonNull String stagingPath,
                              @Nullable AttachmentIdentity expectedIdentity) {
        if (expectedIdentity != null && !matchesAttachment(expectedIdentity)) {
            deleteQuietly(stagingPath);
            return;
        }
        final String attachment = attachmentToken;
        final long gen = generation != 0 ? generation : 1;
        final AttachmentIdentity bound = currentIdentity;
        if (attachment == null || attachment.isEmpty() || bound == null) {
            deleteQuietly(stagingPath);
            failLocal("upload", text("ws_err_connect_first", "Connect to the second desktop first."));
            return;
        }
        if (!hasLiveControlAttachment()) {
            deleteQuietly(stagingPath);
            failLocal("upload", text("ws_err_control_unavailable",
                    "This PC can’t offer second desktop control right now."));
            return;
        }
        if (hasActiveFileTransfer()) {
            deleteQuietly(stagingPath);
            failLocal("upload", text("ws_err_transfer_in_progress",
                    "Finish or cancel the active file transfer first."));
            return;
        }
        if (!grants.canFilesWrite()) {
            deleteQuietly(stagingPath);
            failLocal("upload", text("ws_err_files_write_denied",
                    "“Write files” is off for this device on the PC."));
            return;
        }
        if (fileTransferHandler == null) {
            deleteQuietly(stagingPath);
            failLocal("upload", text("ws_err_transport_not_attached",
                    "Second desktop file transport is not attached."));
            return;
        }
        fileOperationInFlight = true;
        final long request = nextRequestId();
        final long selected = writeRevision;
        runForAttachment("upload", bound, () -> {
            requireLiveFileAccess(true, false);
            requireFileSelection(selected, writeRevision);
            return NativeWorkstation.FilesRequest.prepareUpload(
                    attachment, gen, request, shareId, parentEntry, name, size, sha256)
                    .post(client);
        }, reply -> {
                    fileOperationInFlight = false;
                    if (selected != writeRevision) {
                        deleteQuietly(stagingPath);
                        failLocal("upload", text("ws_files_state_cancelled", "Cancelled"));
                        return;
                    }
                    if (reply.policyRevision != 0) filesPolicyRevision = reply.policyRevision;
                    if (reply.upload == null) {
                        deleteQuietly(stagingPath);
                        failLocal("upload", text("ws_err_upload_reservation_missing",
                                "The host did not reserve an upload destination."));
                        return;
                    }
                    if (!hasLiveControlAttachment()) {
                        deleteQuietly(stagingPath);
                        failLocal("upload", text("ws_err_control_unavailable",
                                "This PC can’t offer second desktop control right now."));
                        return;
                    }
                    if (!grants.canFilesWrite()) {
                        deleteQuietly(stagingPath);
                        failLocal("upload", text("ws_err_files_write_denied",
                                "“Write files” is off for this device on the PC."));
                        return;
                    }
                    if (fileTransferHandler != null) {
                        fileTransferHandler.startUpload(reply.upload, name, size, sha256,
                                stagingPath);
                    }
                    notifyChanged();
                }, () -> {
                    fileOperationInFlight = false;
                    deleteQuietly(stagingPath);
                });
    }

    private void requireFileSelection(long selected, long current) throws NativeApiException {
        if (selected != current) {
            throw new NativeApiException(NativeApiException.Kind.UNAVAILABLE,
                    text("ws_files_state_cancelled", "Cancelled"));
        }
    }

    private void clearDirectory() {
        browseEpoch++;
        browseTrail.clear();
        directoryEntries = Collections.emptyList();
        currentShareId = null;
        currentShareName = null;
        currentShareReadOnly = false;
        nextDirectoryCursor = null;
    }

    private void clearSharedFolders() {
        latestSharesRequest = 0;
        shares = Collections.emptyList();
        clearDirectory();
    }

    private void applyShares(NativeWorkstation.FilesReply reply) {
        boolean policyChanged = filesPolicyRevision != 0 && reply.policyRevision != 0
                && filesPolicyRevision != reply.policyRevision;
        if (reply.policyRevision != 0) filesPolicyRevision = reply.policyRevision;
        shares = reply.shares;
        if (policyChanged) {
            readRevision++;
            writeRevision++;
            clearDirectory();
        }
        if (currentShareId == null) return;
        for (NativeWorkstation.ShareSummary share : shares) {
            if (currentShareId == share.shareId && Objects.equals(currentShareName, share.name)) {
                currentShareReadOnly = share.readOnly;
                return;
            }
        }
        clearDirectory();
    }


    private void resetBrowserAccess() {
        pendingBrowserRequest = 0;
        if (issuedBrowserGrant != null
                && text("ws_msg_browser_grant_issued", "Browser code ready.").equals(lastMessage)) {
            lastMessage = null;
        }
        issuedBrowserGrant = null;
        browserGrants = Collections.emptyList();
    }

    /** Applies a status projection received elsewhere without contacting the host. */
    public void applyStatusJson(@NonNull Json.Obj status) {
        applyStatus(status);
        notifyChanged();
    }

    /** Applies a viewer listing received elsewhere without contacting the host. */
    public void applyViewersJson(@NonNull Json.Obj viewersJson) {
        if (viewersJson == null) return;
        final AttachmentIdentity owner = currentIdentity;
        if (owner == null || !hasAttachment() || !matchesAttachment(owner)) return;
        try {
            if (viewersJson.has("generation") && !viewersJson.isNull("generation")
                    && viewersJson.getUnsignedLong("generation") != generation) {
                return;
            }
            if (viewersJson.has("revision") && !viewersJson.isNull("revision")
                    && Long.compareUnsigned(viewersJson.getUnsignedLong("revision"), revision) < 0) {
                return;
            }
        } catch (RuntimeException malformed) {
            return;
        }
        parseViewersSnapshot(viewersJson, hasLiveControlAttachment());
        notifyChanged();
    }

    /** Applies a display listing received elsewhere without contacting the host. */
    public void applyDisplaysJson(@NonNull Json.Obj displaysJson) {
        parseDisplays(displaysJson);
        notifyChanged();
    }

    /** Applies an application listing received elsewhere without contacting the host. */
    public void applyAppsJson(@NonNull Json.Obj appsJson) {
        parseApps(appsJson);
        notifyChanged();
    }

    /** Applies a manage listing received elsewhere without contacting the host. */
    public void applyManageJson(@NonNull Json.Obj manageJson) {
        parseManage(manageJson);
        notifyChanged();
    }

    /** Applies a browser grant listing received elsewhere without contacting the host. */
    public void applyBrowserJson(@NonNull Json.Obj browserJson) {
        // A listing cannot introduce a code. Only an explicit issue reply may do that.
        if (!canInviteBrowser() || browserJson.getUnsignedLong("generation") != generation) return;
        parseBrowserListing(browserJson);
        notifyChanged();
    }

    // ------------------------------------------------------------------
    // Status and lifetime routes
    // ------------------------------------------------------------------

    /** GET /workstation/status. Read-only; never starts a workstation or stream. */
    public void refreshStatus() {
        refreshStatusThen(null);
    }

    /** Refreshes authenticated host status and invokes {@code onFreshStatus} on success. */
    public void refreshStatusThen(@Nullable Runnable onFreshStatus) {
        askStatus(onFreshStatus, null);
    }

    private void askStatus(@Nullable Runnable onFreshStatus, @Nullable String errorToKeep) {
        final long call = ++latestStatusRequest;
        final long expectedEpoch = attachmentEpoch;
        statusAsked = true;
        runForAttachment("status", null, client::workstationStatusJson, json -> {
            if (call != latestStatusRequest) return;
            statusAsked = false;
            // An answer from before the attachment changed says nothing, but nobody waits for it now.
            boolean current = attachmentEpoch == expectedEpoch;
            if (current) applyStatus(json);
            if (errorToKeep != null) lastError = errorToKeep;
            notifyChanged();
            if (current && onFreshStatus != null) onFreshStatus.run();
        }, () -> {
            if (call == latestStatusRequest) statusAsked = false;
        });
    }

    /** The newest question for the status has neither an answer nor failed yet. */
    boolean isStatusAsked() {
        return statusAsked;
    }

    /** True while an explicit start, resume, watch, or unattached handoff is awaiting the PC. */
    public boolean isStarting() {
        return attachInFlight;
    }

    /** Immediately cancels any in-flight start/resume/watch and aborts its socket on the host. */
    public void cancelStart() {
        if (!cancelAttachQuietly()) return;
        lastError = null;
        lastMessage = null;
        notifyChanged();
    }

    private boolean cancelAttachQuietly() {
        boolean had = attachInFlight || activeAttachHandle != null;
        latestAttachRequest = 0;
        attachInFlight = false;
        NativeApiTransport.WorkstationSessionHandle handle = activeAttachHandle;
        activeAttachHandle = null;
        if (handle != null) handle.cancel();
        return had;
    }

    /** POST /workstation/session start. Explicit user action only. */
    public void start() {
        final long request = nextRequestId();
        final long gen = generation != 0 ? generation : 1;
        final long expectedGen = generation;
        final long expectedRevision = revision;
        latestAttachRequest = request;
        runAttach("start", request, attachmentEpoch, handle -> client.workstationSession(
                NativeWorkstation.SessionRequest.start(gen, request, expectedGen,
                        expectedRevision), handle),
                reply -> applySessionReply(reply, "start"));
    }

    /** POST /workstation/session resume, restoring the detached workstation. */
    public void resume() {
        final long request = nextRequestId();
        final long gen = generation != 0 ? generation : 1;
        final long expectedGen = generation;
        final long expectedRevision = revision;
        latestAttachRequest = request;
        runAttach("resume", request, attachmentEpoch, handle -> client.workstationSession(
                NativeWorkstation.SessionRequest.resume(gen, request, expectedGen, expectedRevision),
                handle),
                reply -> applySessionReply(reply, "resume"));
    }

    /** POST /workstation/session watch, joining the shared presentation as a viewer. */
    public void watch() {
        final long request = nextRequestId();
        final long gen = generation != 0 ? generation : 1;
        final long expectedGen = generation;
        final long expectedRevision = revision;
        latestAttachRequest = request;
        runAttach("watch", request, attachmentEpoch, handle -> client.workstationSession(
                NativeWorkstation.SessionRequest.watch(gen, request, expectedGen, expectedRevision),
                handle),
                reply -> applySessionReply(reply, "watch"));
    }

    private interface AttachCall<T> {
        T call(NativeApiTransport.WorkstationSessionHandle handle) throws NativeApiException;
    }

    private <T> void runAttach(String action, long request, long expectedEpoch, AttachCall<T> call,
                               java.util.function.Consumer<T> onSuccess) {
        NativeApiTransport.WorkstationSessionHandle previous = activeAttachHandle;
        if (previous != null) previous.cancel();
        final NativeApiTransport.WorkstationSessionHandle handle =
                client.createWorkstationSessionHandle();
        activeAttachHandle = handle;
        attachInFlight = true;
        lastError = null;
        lastMessage = null;
        notifyChanged();
        attachWorker.execute(() -> {
            try {
                T result = call.call(handle);
                main.execute(() -> {
                    if (request != latestAttachRequest || attachmentEpoch != expectedEpoch) return;
                    attachInFlight = false;
                    if (activeAttachHandle == handle) activeAttachHandle = null;
                    lastError = null;
                    onSuccess.accept(result);
                });
            } catch (NativeApiException error) {
                main.execute(() -> {
                    if (request != latestAttachRequest || attachmentEpoch != expectedEpoch) return;
                    attachInFlight = false;
                    if (activeAttachHandle == handle) activeAttachHandle = null;
                    reportError(action, error);
                });
            } catch (RuntimeException error) {
                NativeApiException wrapped = new NativeApiException(
                        NativeApiException.Kind.MALFORMED,
                        error.getMessage() == null ? "The PC sent an unreadable reply."
                                : error.getMessage());
                main.execute(() -> {
                    if (request != latestAttachRequest || attachmentEpoch != expectedEpoch) return;
                    attachInFlight = false;
                    if (activeAttachHandle == handle) activeAttachHandle = null;
                    reportError(action, wrapped);
                });
            }
        });
    }

    /** A view-only visit cannot release the controller, even on a device with a control grant. */
    public boolean canReleaseControl() {
        return hasLiveControlAttachment();
    }

    /** A confirmation for a previous visit must never request control of a new one. */
    void releaseControl(@Nullable AttachmentIdentity confirmed) {
        if (!matchesAttachment(confirmed) || !canReleaseControl()) {
            failLocal("handoff", text("ws_err_control_unavailable",
                    "This PC can’t offer second desktop control right now."));
            return;
        }
        handoff();
    }

    /** Release this controller's visit or request control from another paired device. */
    public void handoff() {
        if ((hasAttachment() && !canReleaseControl()) || (hasStatus && !grants.control)) {
            failLocal("handoff", text("ws_err_control_unavailable",
                    "This PC can’t offer second desktop control right now."));
            return;
        }
        final String attachment = attachmentToken;
        final long request = nextRequestId();
        final long expectedGen = generation;
        final long expectedRevision = revision;
        final long gen = expectedGen != 0 ? expectedGen : 1;
        latestAttachRequest = request;
        if (currentIdentity == null) {
            runAttach("handoff", request, attachmentEpoch, handle -> client.workstationSession(
                    NativeWorkstation.SessionRequest.handoff(
                            attachment, gen, request, expectedGen, expectedRevision), handle),
                    reply -> applySessionReply(reply, "handoff"));
        } else {
            leave("handoff");
            run("handoff", () -> client.workstationSession(NativeWorkstation.SessionRequest.handoff(
                    attachment, gen, request, expectedGen, expectedRevision)),
                    reply -> applySessionReply(reply, "handoff"));
        }
    }

    /** POST /workstation/session disconnect: ends this visit; work keeps running. */
    public void disconnect() {
        final String attachment = attachmentToken;
        if (attachment == null || attachment.isEmpty()) {
            failLocal("disconnect", text("ws_err_connect_first", "Connect to the second desktop first."));
            return;
        }
        latestAttachRequest = 0;
        final long request = nextRequestId();
        final long gen = generation != 0 ? generation : 1;
        leave("disconnect");
        run("disconnect", () -> client.workstationSession(NativeWorkstation.SessionRequest.disconnect(
                attachment, gen, request, generation, revision)),
                reply -> applySessionReply(reply, "disconnect"));
    }

    /** POST /workstation/session restart; requires the explicit confirmation flag. Never reboots the PC. */
    public void restart(boolean confirmRestart) {
        final String attachment = attachmentToken;
        if (attachment == null || attachment.isEmpty()) {
            failLocal("restart", text("ws_err_connect_first", "Connect to the second desktop first."));
            return;
        }
        final long request = nextRequestId();
        final long gen = generation != 0 ? generation : 1;
        run("restart", () -> client.workstationSession(NativeWorkstation.SessionRequest.restart(
                attachment, gen, request, generation, revision, confirmRestart)),
                reply -> applySessionReply(reply, "restart"));
    }

    /** POST /workstation/session end; requires the explicit sign-out confirmation flag. */
    public void end(boolean confirmEnd) {
        final String attachment = attachmentToken;
        if (attachment == null || attachment.isEmpty()) {
            failLocal("end", text("ws_err_connect_first", "Connect to the second desktop first."));
            return;
        }
        latestAttachRequest = 0;
        final long request = nextRequestId();
        final long gen = generation != 0 ? generation : 1;
        leave("end");
        lastError = null;
        lastMessage = text("ws_msg_ending", "Signing out of the second desktop…");
        notifyChanged();
        run("end", () -> client.workstationSession(NativeWorkstation.SessionRequest.end(
                attachment, gen, request, generation, revision, confirmEnd)),
                reply -> applySessionReply(reply, "end"));
    }

    // ------------------------------------------------------------------
    // Viewers, displays, apps, manage and browser routes
    // ------------------------------------------------------------------

    public void refreshViewers() {
        final AttachmentIdentity owner = currentIdentity;
        final String attachment = attachmentToken;
        if (owner == null || attachment == null || attachment.isEmpty()
                || !matchesAttachment(owner)) {
            failLocal("viewers", text("ws_err_connect_first",
                    "Connect to the second desktop first."));
            return;
        }
        if (pendingViewerRequest != 0) return;
        final long wireGeneration = owner.generation != 0 ? owner.generation : 1;
        final long request = nextRequestId();
        pendingViewerRequest = request;
        pendingViewerMutation = false;
        notifyChanged();
        runForAttachment("viewers", owner, () -> client.workstationViewers(
                NativeWorkstation.OperationRequest.viewersList(
                        attachment, wireGeneration, request)),
                json -> {
                    if (pendingViewerRequest != request) return;
                    finishViewerRequest(request);
                    if (acceptsViewerReply(json, owner, request, false)) {
                        parseViewersSnapshot(json, hasLiveControlAttachment());
                        lastError = null;
                    }
                    notifyChanged();
                }, () -> {
                    if (finishViewerRequest(request)) notifyChanged();
                });
    }

    /** Invites one currently eligible paired device chosen by name in the UI. */
    public void inviteViewer(@Nullable Invitee invitee) {
        if (invitee == null) {
            failLocal("invite viewer", text("ws_err_viewers_stale",
                    "The list of viewers has changed."));
            return;
        }
        inviteViewer(invitee.device);
    }

    public void inviteViewer(@Nullable String device) {
        final AttachmentIdentity owner = currentIdentity;
        final String attachment = attachmentToken;
        if (owner == null || attachment == null || attachment.isEmpty()
                || !matchesAttachment(owner)) {
            failLocal("invite viewer", text("ws_err_connect_first",
                    "Connect to the second desktop first."));
            return;
        }
        if (!hasLiveControlAttachment()) {
            failLocal("invite viewer", text("ws_err_viewers_controller_only",
                    "Only the device in control can manage viewers."));
            return;
        }
        if (device == null || device.isEmpty()
                || device.length() > MAX_INVITEE_DEVICE_LENGTH) {
            failLocal("invite viewer", text("ws_err_viewers_stale",
                    "The list of viewers has changed."));
            return;
        }
        final Invitee target = findInvitee(device);
        if (target == null) {
            failLocal("invite viewer", text("ws_err_viewers_stale",
                    "The list of viewers has changed."));
            return;
        }
        if (target.invited) {
            failLocal("invite viewer", text("ws_err_viewer_invited",
                    "An invitation is already pending for that device."));
            return;
        }
        if (pendingViewerRequest != 0) return;
        final long wireGeneration = owner.generation != 0 ? owner.generation : 1;
        final long request = nextRequestId();
        final Json.Obj body = envelope(attachment, wireGeneration, request,
                Json.obj().put("op", "invite").put("device", device));
        pendingViewerRequest = request;
        pendingViewerMutation = true;
        notifyChanged();
        runForAttachment("invite viewer", owner,
                () -> client.workstationRoute("viewers", body), json -> {
                    if (pendingViewerRequest != request) return;
                    finishViewerRequest(request);
                    if (acceptsViewerReply(json, owner, request, true)) {
                        parseViewersSnapshot(json, true);
                        lastMessage = text("ws_msg_viewer_invited", "Viewer invited.");
                        lastError = null;
                    }
                    notifyChanged();
                }, () -> {
                    if (finishViewerRequest(request)) notifyChanged();
                });
    }

    public void removeViewer(long visit) {
        final AttachmentIdentity owner = currentIdentity;
        final String attachment = attachmentToken;
        if (owner == null || attachment == null || attachment.isEmpty()
                || !matchesAttachment(owner)) {
            failLocal("remove viewer", text("ws_err_connect_first",
                    "Connect to the second desktop first."));
            return;
        }
        if (!hasLiveControlAttachment()) {
            failLocal("remove viewer", text("ws_err_viewers_controller_only",
                    "Only the device in control can manage viewers."));
            return;
        }
        if (visit == 0L || !hasViewerVisit(visit)) {
            failLocal("remove viewer", text("ws_err_viewers_stale",
                    "The list of viewers has changed."));
            return;
        }
        if (pendingViewerRequest != 0) return;
        final long wireGeneration = owner.generation != 0 ? owner.generation : 1;
        final long request = nextRequestId();
        final Json.Obj body = envelope(attachment, wireGeneration, request,
                Json.obj().put("op", "remove").put("viewer", unsigned(visit)));
        pendingViewerRequest = request;
        pendingViewerMutation = true;
        notifyChanged();
        runForAttachment("remove viewer", owner,
                () -> client.workstationRoute("viewers", body), json -> {
                    if (pendingViewerRequest != request) return;
                    finishViewerRequest(request);
                    if (acceptsViewerReply(json, owner, request, true)) {
                        parseViewersSnapshot(json, true);
                        lastMessage = text("ws_msg_viewer_removed", "Viewer removed.");
                        lastError = null;
                    }
                    notifyChanged();
                }, () -> {
                    if (finishViewerRequest(request)) notifyChanged();
                });
    }

    private boolean finishViewerRequest(long request) {
        if (pendingViewerRequest == request) {
            pendingViewerRequest = 0;
            pendingViewerMutation = false;
            return true;
        }
        return false;
    }

    private boolean acceptsViewerReply(@Nullable Json.Obj json,
                                       @NonNull AttachmentIdentity owner,
                                       long request, boolean requireControl) {
        if (json == null || !matchesAttachment(owner)) return false;
        if (owner.generation != generation) return false;
        if (requireControl && !hasLiveControlAttachment()) return false;
        try {
            if (!json.has("request_id") || json.isNull("request_id")
                    || json.getUnsignedLong("request_id") != request) {
                return false;
            }
            if (!json.has("generation") || json.isNull("generation")
                    || json.getUnsignedLong("generation") != owner.generation) {
                return false;
            }
            if (!json.has("revision") || json.isNull("revision")) return false;
            if (Long.compareUnsigned(json.getUnsignedLong("revision"), revision) < 0) {
                return false;
            }
        } catch (RuntimeException malformed) {
            return false;
        }
        return true;
    }

    @Nullable
    private Invitee findInvitee(@NonNull String device) {
        if (!hasLiveControlAttachment() || inviteeGeneration != generation) return null;
        for (Invitee invitee : invitees) {
            if (invitee.device.equals(device)) return invitee;
        }
        return null;
    }

    private boolean hasViewerVisit(long visit) {
        for (Member viewer : viewers) {
            if (viewer.visit == visit) return true;
        }
        return false;
    }

    private void clearViewerEligibility() {
        invitees = Collections.emptyList();
        inviteeListPresent = false;
        inviteeGeneration = 0;
        viewerListLoaded = false;
        if (pendingViewerMutation) {
            pendingViewerRequest = 0;
            pendingViewerMutation = false;
        }
    }

    private void resetViewerAccess() {
        clearViewerEligibility();
        pendingViewerRequest = 0;
        pendingViewerMutation = false;
    }

    public void refreshDisplays() {
        final String attachment = attachmentToken;
        final long gen = generation != 0 ? generation : 1;
        if (attachment == null || attachment.isEmpty()) {
            failLocal("displays", text("ws_err_connect_first", "Connect to the second desktop first."));
            return;
        }
        final long request = nextRequestId();
        run("displays", () -> client.workstationDisplays(
                NativeWorkstation.OperationRequest.displaysGet(attachment, gen, request)),
                json -> {
                    parseDisplays(json);
                    notifyChanged();
                });
    }

    public void applyDisplays(@NonNull List<Display> next) {
        final String attachment = attachmentToken;
        final long gen = generation != 0 ? generation : 1;
        final AttachmentIdentity bound = currentIdentity;
        if (attachment == null || attachment.isEmpty() || bound == null) {
            failLocal("apply displays", text("ws_err_connect_first",
                    "Connect to the second desktop first."));
            return;
        }
        if (next == null || next.isEmpty()) {
            failLocal("apply displays", text("ws_err_display_required",
                    "At least one virtual display is required."));
            return;
        }
        if (next.size() > 1) {
            failLocal("apply displays", text("ws_err_single_virtual_monitor",
                    "This PC supports one virtual display."));
            return;
        }
        Display panel = next.get(0);
        if (panel == null) {
            failLocal("apply displays", text("ws_err_display_required",
                    "At least one virtual display is required."));
            return;
        }
        if (displays.isEmpty()) {
            failLocal("apply displays", text("ws_err_display_refresh_required",
                    "Refresh displays before applying a display layout."));
            return;
        }
        if (panel.id != displays.get(0).id) {
            failLocal("apply displays", text("ws_err_display_id_mismatch",
                    "The virtual display ID must match the active monitor."));
            return;
        }
        if (!panel.primary || panel.x != 0 || panel.y != 0) {
            failLocal("apply displays", text("ws_err_display_primary_origin",
                    "Keep the virtual display as the main display at (0, 0)."));
            return;
        }
        if (!isValidOrientation(panel.orientation)) {
            failLocal("apply displays", text("ws_err_display_orientation",
                    "Display orientation is invalid."));
            return;
        }
        if (panel.width < 200 || panel.width > 8192 || panel.height < 200 || panel.height > 8192
                || (panel.width % 2) != 0) {
            failLocal("apply displays", text("ws_err_display_bounds",
                    "Display size must stay within 200–8192 with an even width."));
            return;
        }
        if (panel.isPortrait() ? panel.height < panel.width : panel.width < panel.height) {
            failLocal("apply displays", text("ws_err_display_orientation_size",
                    "Display width and height must match its orientation."));
            return;
        }
        if (panel.scalePct < 100 || panel.scalePct > 500) {
            failLocal("apply displays", text("ws_err_display_scale",
                    "Display scale must be between 100% and 500%."));
            return;
        }
        final long request = nextRequestId();
        Json.Arr array = Json.arr();
        array.add(Json.obj()
                .put("id", unsigned(panel.id))
                .put("x", panel.x)
                .put("y", panel.y)
                .put("width", panel.width)
                .put("height", panel.height)
                .put("scale_pct", panel.scalePct)
                .put("orientation", panel.orientation)
                .put("primary", panel.primary));
        Json.Obj body = envelope(attachment, gen, request, Json.obj()
                .put("op", "apply")
                .put("expected_revision", unsigned(revision))
                .put("displays", array));
        runForAttachment("apply displays", bound, () -> client.workstationRoute("displays", body),
                json -> {
                    parseDisplays(json);
                    lastMessage = text("ws_msg_display_applied", "Display layout applied.");
                    notifyChanged();
                }, null);
    }

    private static boolean isValidOrientation(@Nullable String orientation) {
        return "landscape".equals(orientation)
                || "portrait".equals(orientation)
                || "landscape_flipped".equals(orientation)
                || "portrait_flipped".equals(orientation);
    }

    /**
     * Asks for Work in the size of the screen that {@code context} is on.
     *
     * @param chosen Somebody pressed the button. Without it a refusal isn't shown: the PC only
     *     keeps the size it has.
     */
    public void matchScreenOf(@NonNull Context context, boolean chosen) {
        DisplayMetrics metrics = context.getResources().getDisplayMetrics();
        int width = metrics.widthPixels, height = metrics.heightPixels;
        int refreshMillihz = 60000;
        DisplayManager manager = (DisplayManager) context.getSystemService(Context.DISPLAY_SERVICE);
        android.view.Display screen = manager == null ? null
                : manager.getDisplay(android.view.Display.DEFAULT_DISPLAY);
        if (context instanceof android.app.Activity activity) {
            // The whole current window, including the space the system bars give back.
            // A Chromebook window or one side of split screen can be smaller than the display.
            if (android.os.Build.VERSION.SDK_INT >= 30) {
                android.graphics.Rect bounds = activity.getWindowManager().getCurrentWindowMetrics().getBounds();
                width = bounds.width();
                height = bounds.height();
                screen = activity.getDisplay();
            } else if (!activity.isInMultiWindowMode()) {
                screen = activity.getWindowManager().getDefaultDisplay();
                android.graphics.Point real = new android.graphics.Point();
                screen.getRealSize(real);
                width = real.x;
                height = real.y;
            }
        }
        if (screen != null) {
            float refresh = screen.getRefreshRate();
            if (refresh > 0.5f && refresh < 1000f) refreshMillihz = Math.round(refresh * 1000f);
        }
        // The PC takes even widths only.
        matchClientDisplay(Math.max(1, width) & ~1, Math.max(1, height), refreshMillihz, false, chosen);
    }

    public void matchClientDisplay(int width, int height, int refreshMillihz, boolean hdr) {
        matchClientDisplay(width, height, refreshMillihz, hdr, true);
    }

    private void matchClientDisplay(int width, int height, int refreshMillihz, boolean hdr,
                                    boolean chosen) {
        final String attachment = attachmentToken;
        final long gen = generation != 0 ? generation : 1;
        final AttachmentIdentity bound = currentIdentity;
        if (attachment == null || attachment.isEmpty() || bound == null) {
            failLocal("match display", text("ws_err_connect_first",
                    "Connect to the second desktop first."));
            return;
        }
        if (!chosen) {
            // Nobody asked for this, so a very small window is no error.
            width = Math.max(200, Math.min(width, 8192));
            height = Math.max(200, Math.min(height, 8192));
        }
        if (width < 200 || width > 8192 || height < 200 || height > 8192 || (width % 2) != 0) {
            failLocal("match display", text("ws_err_display_bounds",
                    "Display size must stay within 200–8192 with an even width."));
            return;
        }
        if (refreshMillihz <= 0) {
            failLocal("match display", text("ws_err_display_refresh",
                    "Display refresh rate must be positive."));
            return;
        }
        if (hdr) {
            failLocal("match display", text("ws_err_display_hdr_unsupported",
                    "HDR is not supported on the Rubylight 8.0 single virtual display."));
            return;
        }
        final long request = nextRequestId();
        Json.Obj body = envelope(attachment, gen, request, Json.obj()
                .put("op", "match_client")
                .put("preferred", Json.obj()
                        .put("width", width)
                        .put("height", height)
                        .put("refresh_millihz", refreshMillihz)
                        .put("hdr", false)));
        runForAttachment("match display", bound, () -> {
            try {
                return client.workstationRoute("displays", body);
            } catch (NativeApiException refused) {
                if (chosen) throw refused;
                LimeLog.info("Work keeps its size: " + refused.getMessage());
                return null;
            }
        }, json -> {
            if (json == null) return;
            parseDisplays(json);
            if (chosen) {
                lastMessage = text("ws_msg_display_matched", "Matched the client display.");
            }
            notifyChanged();
        }, null);
    }

    public void refreshApps() {
        final String attachment = attachmentToken;
        final long gen = generation != 0 ? generation : 1;
        if (attachment == null || attachment.isEmpty()) {
            failLocal("apps", text("ws_err_connect_first", "Connect to the second desktop first."));
            return;
        }
        final long request = nextRequestId();
        run("apps", () -> client.workstationApps(
                NativeWorkstation.OperationRequest.appsList(attachment, gen, request)),
                json -> {
                    parseApps(json);
                    notifyChanged();
                });
    }

    /**
     * Reads the programs again beside everything else. {@code then} gets them, or null if there was
     * no answer, which is no error to anybody. Only a list that changed is told to the listeners.
     */
    void readApps(@NonNull java.util.function.Consumer<List<App>> then) {
        final String attachment = attachmentToken;
        final AttachmentIdentity bound = currentIdentity;
        if (attachment == null || attachment.isEmpty() || bound == null) {
            then.accept(null);
            return;
        }
        final long gen = generation != 0 ? generation : 1;
        final long request = nextRequestId();
        worker.execute(() -> {
            Json.Obj answer = null;
            try {
                if (matchesAttachment(bound)) {
                    answer = client.workstationApps(
                            NativeWorkstation.OperationRequest.appsList(attachment, gen, request));
                }
            } catch (NativeApiException | RuntimeException ignored) {
                // The next read or the next status says what is wrong.
            }
            final Json.Obj json = answer;
            main.execute(() -> {
                if (json == null || !matchesAttachment(bound)) {
                    then.accept(null);
                    return;
                }
                List<App> before = apps;
                try {
                    parseApps(json);
                } catch (RuntimeException malformed) {
                    then.accept(null);
                    return;
                }
                boolean same = before.size() == apps.size();
                for (int i = 0; same && i < before.size(); i++) {
                    same = before.get(i).sameAs(apps.get(i));
                }
                then.accept(apps);
                if (!same) notifyChanged();
            });
        });
    }

    public void launchApp(long appId) {
        final String attachment = attachmentToken;
        final long gen = generation != 0 ? generation : 1;
        if (attachment == null || attachment.isEmpty()) {
            failLocal("launch app", text("ws_err_connect_first", "Connect to the second desktop first."));
            return;
        }
        final long request = nextRequestId();
        run("launch app", () -> client.workstationApps(
                NativeWorkstation.OperationRequest.appsLaunch(attachment, gen, request, appId)),
                json -> {
                    parseApps(json);
                    lastMessage = text("ws_msg_app_launch_requested",
                            "Launch requested for app %1$d.", appId);
                    notifyChanged();
                    for (Listener listener : listeners) listener.onAppLaunched(appId);
                });
    }

    public void closeAppWindow(long appId) {
        final String attachment = attachmentToken;
        final long gen = generation != 0 ? generation : 1;
        if (attachment == null || attachment.isEmpty()) {
            failLocal("close window", text("ws_err_connect_first", "Connect to the second desktop first."));
            return;
        }
        final long request = nextRequestId();
        run("close window", () -> client.workstationApps(
                NativeWorkstation.OperationRequest.appsCloseWindow(attachment, gen, request, appId)),
                json -> {
                    parseApps(json);
                    lastMessage = text("ws_msg_app_window_closed",
                            "Window closed for app %1$d.", appId);
                    notifyChanged();
                });
    }

    public void transferApp(long appId, long presentation) {
        final String attachment = attachmentToken;
        final long gen = generation != 0 ? generation : 1;
        if (attachment == null || attachment.isEmpty()) {
            failLocal("transfer app", text("ws_err_connect_first", "Connect to the second desktop first."));
            return;
        }
        final long request = nextRequestId();
        Json.Obj body = envelope(attachment, gen, request, Json.obj()
                .put("op", "transfer")
                .put("app_id", unsigned(appId))
                .put("presentation", unsigned(presentation)));
        run("transfer app", () -> client.workstationRoute("apps", body), json -> {
            parseApps(json);
            lastMessage = text("ws_msg_app_transfer_requested",
                    "Transfer requested for app %1$d.", appId);
            notifyChanged();
        });
    }

    public void refreshManage() {
        final String attachment = attachmentToken;
        final long gen = generation != 0 ? generation : 1;
        if (attachment == null || attachment.isEmpty()) {
            failLocal("manage", text("ws_err_connect_first", "Connect to the second desktop first."));
            return;
        }
        final long request = nextRequestId();
        run("manage", () -> client.workstationManage(
                NativeWorkstation.OperationRequest.manageListProcesses(attachment, gen, request)),
                json -> {
                    parseManage(json);
                    notifyChanged();
                });
    }

    /** POST /workstation/manage list_peripherals; refreshes peripheral attachment state. */
    public void refreshPeripherals() {
        final String attachment = attachmentToken;
        final long gen = generation != 0 ? generation : 1;
        if (attachment == null || attachment.isEmpty()) {
            failLocal("peripherals", text("ws_err_connect_first", "Connect to the second desktop first."));
            return;
        }
        final long request = nextRequestId();
        final Json.Obj body = envelope(attachment, gen, request,
                Json.obj().put("op", "list_peripherals"));
        run("peripherals", () -> client.workstationRoute("manage", body), json -> {
            parseManage(json);
            notifyChanged();
        });
    }

    public void openTerminal() {
        if (!grants.terminal) {
            failLocal("terminal", text("ws_err_terminal_grant_required",
                    "“Integrated terminal” must be on for this device to use the terminal."));
            return;
        }
        final String attachment = attachmentToken;
        final long gen = generation != 0 ? generation : 1;
        if (attachment == null || attachment.isEmpty()) {
            failLocal("terminal", text("ws_err_connect_first", "Connect to the second desktop first."));
            return;
        }
        final long request = nextRequestId();
        run("terminal", () -> client.workstationManage(
                NativeWorkstation.OperationRequest.manageOpenTerminal(attachment, gen, request)),
                json -> {
                    parseManage(json);
                    lastMessage = text("ws_msg_terminal_opened",
                            "Opened a terminal on the second desktop.");
                    notifyChanged();
                });
    }

    public void terminateProcess(int pid, long createdUnixMs) {
        final String attachment = attachmentToken;
        final long gen = generation != 0 ? generation : 1;
        if (attachment == null || attachment.isEmpty()) {
            failLocal("terminate process", text("ws_err_connect_first", "Connect to the second desktop first."));
            return;
        }
        final long request = nextRequestId();
        Json.Obj body = envelope(attachment, gen, request, Json.obj()
                .put("op", "terminate_process")
                .put("pid", pid)
                .put("created_unix_ms", unsigned(createdUnixMs)));
        run("terminate process", () -> client.workstationRoute("manage", body), json -> {
            parseManage(json);
            lastMessage = text("ws_msg_process_terminated", "Process %1$d terminated.", pid);
            notifyChanged();
        });
    }

    public void attachPeripheral(long peripheralId) {
        peripheralAction("attach_peripheral", peripheralId);
    }

    public void detachPeripheral(long peripheralId) {
        peripheralAction("detach_peripheral", peripheralId);
    }

    private void peripheralAction(String op, long peripheralId) {
        final String attachment = attachmentToken;
        final long gen = generation != 0 ? generation : 1;
        if (attachment == null || attachment.isEmpty()) {
            failLocal("peripheral", text("ws_err_connect_first", "Connect to the second desktop first."));
            return;
        }
        final long request = nextRequestId();
        Json.Obj body = envelope(attachment, gen, request, Json.obj()
                .put("op", op)
                .put("peripheral", unsigned(peripheralId)));
        run("peripheral", () -> client.workstationRoute("manage", body), json -> {
            parseManage(json);
            lastMessage = text("ws_msg_peripheral_updated", "Peripheral updated.");
            notifyChanged();
        });
    }

    /** Toggles one granted peripheral class by attaching or detaching its known devices. */
    public void setPeripheralClassEnabled(@NonNull String peripheralClass, boolean enabled) {
        if (!grants.hasPeripheral(peripheralClass)) {
            failLocal("peripheral", text("ws_err_peripheral_not_granted",
                    "“%1$s” is off for this device on the PC.", peripheralClass));
            return;
        }
        peripheralClassEnabled.put(peripheralClass, enabled);
        boolean found = false;
        for (Peripheral peripheral : peripherals) {
            if (!peripheral.peripheralClass.equals(peripheralClass)) continue;
            found = true;
            if (enabled && !peripheral.attached) attachPeripheral(peripheral.id);
            else if (!enabled && peripheral.attached) detachPeripheral(peripheral.id);
        }
        if (!found) notifyChanged();
    }

    public void issueBrowserGrant(int seconds) {
        changeBrowserAccess(seconds, null);
    }

    public void revokeBrowserGrant(@NonNull String token) {
        changeBrowserAccess(0, token);
    }

    private void changeBrowserAccess(int seconds, @Nullable String token) {
        final AttachmentIdentity owner = currentAttachmentIdentity();
        final String attachment = attachmentToken;
        if (owner == null || attachment == null) {
            failLocal("browser grant", text("ws_err_connect_first", "Connect to the second desktop first."));
            return;
        }
        if (browserRequestPending()) return;
        final boolean issue = token == null;
        final IssuedBrowserGrant current = issuedBrowserGrant();
        if (!canInviteBrowser() || (issue ? current != null
                : current == null || !current.token.equals(token))) {
            browserAccessError();
            return;
        }

        final long request = nextRequestId();
        // Both count from this request, whatever is chosen for the next one.
        final long sent = SystemClock.elapsedRealtime();
        final long deadline = sent + seconds * 1000L;
        final String failure = browserErrorMessage();
        pendingBrowserRequest = request;
        lastError = null;
        lastMessage = null;
        notifyChanged();
        this.<Json.Obj>runForAttachment("browser grant", owner, () -> {
            if (pendingBrowserRequest != request) return null;
            try {
                return client.workstationBrowser(issue
                        ? NativeWorkstation.OperationRequest.browserIssue(
                                attachment, owner.generation, request, seconds)
                        : NativeWorkstation.OperationRequest.browserRevoke(
                                attachment, owner.generation, request, token));
            } catch (NativeApiException error) {
                // Preserve TLS and authorization failures for the controller's revocation
                // checks. Server text and diagnostics can quote the original code.
                throw new NativeApiException(error.getKind(), failure, error.getHttpStatus(),
                        null, null, error.getRetryAfterMs());
            } catch (RuntimeException malformed) {
                throw new NativeApiException(NativeApiException.Kind.MALFORMED, failure);
            }
        }, reply -> {
            if (pendingBrowserRequest != request || !canInviteBrowser()) return;
            pendingBrowserRequest = 0;
            try {
                if (reply == null || reply.getUnsignedLong("request_id") != request
                        || reply.getUnsignedLong("generation") != owner.generation
                        || (reply.optObject("issued") != null) != issue) {
                    browserAccessError();
                    return;
                }
                IssuedBrowserGrant next = null;
                if (issue) {
                    Json.Obj issued = reply.getObject("issued");
                    String code = issued.getString("token");
                    long expires = issued.getUnsignedLong("expires_unix_ms");
                    long now = SystemClock.elapsedRealtime();
                    // The host stamps expiry with its own wall clock, which can disagree
                    // with this device's. Validity uses only the monotonic deadline taken
                    // when the request was sent, so a slow reply never earns more time.
                    long lifetime = deadline - now;
                    if (code.isEmpty() || expires <= 0 || lifetime <= 0) {
                        browserAccessError();
                        return;
                    }
                    next = new IssuedBrowserGrant(code, expires, Math.min(deadline,
                            sent + NightjarUiPolicyJni.workBrowserCodeSeconds() * 1000L), deadline);
                }
                parseBrowserListing(reply);
                issuedBrowserGrant = next;
            } catch (RuntimeException malformed) {
                browserAccessError();
                return;
            }
            lastMessage = issue ? text("ws_msg_browser_grant_issued", "Browser code ready.")
                    : text("ws_msg_browser_grant_revoked", "Browser access ended.");
            notifyChanged();
        }, () -> {
            if (pendingBrowserRequest == request) pendingBrowserRequest = 0;
        });
    }

    private void browserAccessError() {
        failLocal("browser grant", browserErrorMessage());
    }

    private String browserErrorMessage() {
        return text("ws_browser_error",
                "Couldn’t update browser access.");
    }

    // ------------------------------------------------------------------
    // Parsing and dispatch
    // ------------------------------------------------------------------

    private <T> void run(String action, Call<T> call, java.util.function.Consumer<T> onSuccess) {
        final AttachmentIdentity bound = "status".equals(action)
                || "start".equals(action) || "resume".equals(action) || "watch".equals(action)
                ? null : currentIdentity;
        runForAttachment(action, bound, call, onSuccess, null);
    }

    private <T> void runForAttachment(String action, @Nullable AttachmentIdentity expected,
                                      Call<T> call, java.util.function.Consumer<T> onSuccess,
                                      @Nullable Runnable onAbortOrError) {
        worker.execute(() -> {
            if (expected != null && !matchesAttachment(expected)) {
                if (onAbortOrError != null) main.execute(onAbortOrError);
                return;
            }
            try {
                T result = call.call();
                main.execute(() -> {
                    if (expected != null && !matchesAttachment(expected)) {
                        if (onAbortOrError != null) onAbortOrError.run();
                        return;
                    }
                    lastError = null;
                    onSuccess.accept(result);
                });
            } catch (NativeApiException error) {
                main.execute(() -> {
                    if (onAbortOrError != null) onAbortOrError.run();
                    if (expected != null && !matchesAttachment(expected)) return;
                    reportError(action, error);
                });
            } catch (RuntimeException error) {
                NativeApiException wrapped = new NativeApiException(
                        NativeApiException.Kind.MALFORMED,
                        error.getMessage() == null ? "The PC sent an unreadable reply." : error.getMessage());
                main.execute(() -> {
                    if (onAbortOrError != null) onAbortOrError.run();
                    if (expected != null && !matchesAttachment(expected)) return;
                    reportError(action, wrapped);
                });
            }
        });
    }

    private void invalidateAttachmentState() {
        resetBrowserAccess();
        resetViewerAccess();
        attachmentEpoch++;
        currentIdentity = null;
        continuedAttachmentIdentity = null;
        clearSharedFolders();
        fileOperationInFlight = false;
        fullDesktopTransitionInFlight = false;
        presentationRollbackSeq++;
        pendingPresentation = null;
        fileOffers = Collections.emptyList();
        displays = Collections.emptyList();
        displaysRevision = 0L;
    }

    private String text(@NonNull String key, @NonNull String fallback, Object... args) {
        TextProvider provider = textProvider;
        if (provider != null) {
            String resolved = provider.resolve(key, args);
            if (resolved != null && !resolved.isEmpty()) return resolved;
        }
        return args != null && args.length > 0 ? String.format(java.util.Locale.US, fallback, args) : fallback;
    }

    /**
     * The PC writes a refusal in English. The code beside it names the app's own words; an older
     * PC sends none, so match its known sentences.
     */
    @Nullable
    private String said(@NonNull NativeWorkstation.Refused refused) {
        String code = refused.code;
        if (code.isEmpty()) code = codeForKnownMessage(refused.message);
        return code.isEmpty() ? refused.message : text("ws_refused_" + code, refused.message);
    }

    @NonNull
    private static String codeForKnownMessage(@Nullable String message) {
        if (message == null) return "";
        String trimmed = message.trim();
        if ("Full desktop presentation is not available on this host.".equals(trimmed)) {
            return "desktop_unavailable";
        }
        if (NO_WINDOW_AT_START.equals(trimmed) || NO_WINDOW_AT_START_NEW.equals(trimmed)) {
            return "no_window_start";
        }
        if (NO_WINDOW_RIGHT_NOW.equals(trimmed) || NO_WINDOW_RIGHT_NOW_NEW.equals(trimmed)) {
            return "no_window";
        }
        if ("An active Work Grant is required.".equals(trimmed)
                || "An active Work grant is required.".equals(trimmed)
                || "An active second desktop grant is required.".equals(trimmed)
                || "This device's Work grant does not allow that action.".equals(trimmed)
                || "This device's second desktop grant does not allow that action.".equals(trimmed)) {
            return "not_allowed";
        }
        if ("The second desktop changed on the PC, so check its status before continuing.".equals(trimmed)) {
            return "changed";
        }
        if ("The second desktop isn’t running on this PC.".equals(trimmed)
                || "No second desktop session is active on this PC.".equals(trimmed)) {
            return "not_running";
        }
        if ("The PC declined. Wait 60 seconds before asking again.".equals(trimmed)) {
            return "approval_cooldown";
        }
        return "";
    }

    private static boolean isTimeoutError(@NonNull NativeApiException error) {
        String msg = error.getMessage();
        if (msg == null) return false;
        String lower = msg.toLowerCase(java.util.Locale.ROOT);
        return lower.contains("timed out")
                || lower.contains("timeout")
                || lower.contains("wouldblock")
                || lower.contains("try again")
                || lower.contains("os error 11")
                || lower.contains("os error 10060")
                || lower.contains("eagain")
                || lower.contains("etimedout");
    }

    @Nullable
    private String describeError(@NonNull NativeApiException error) {
        switch (error.getKind()) {
            case CANCELLED:
                return null;
            case NETWORK:
                return isTimeoutError(error)
                        ? text("ws_err_timeout", "The PC did not answer in time.")
                        : text("native_error_unreachable", "Cannot reach the PC.");
            case TLS:
                return text("native_error_unreachable", "Cannot reach the PC.");
            case UNAVAILABLE: {
                String msg = error.getMessage();
                if (msg == null || msg.isEmpty() || msg.startsWith("The Rust library ")) {
                    return text("native_error_unreachable", "Cannot reach the PC.");
                }
                return msg;
            }
            case API: {
                String known = codeForKnownMessage(error.getMessage());
                if (!known.isEmpty()) {
                    return text("ws_refused_" + known,
                            text("ws_err_action_failed", "The second desktop couldn’t complete that request."));
                }
                String code = error.getCode();
                if ("permission_required".equals(code) || "host_control_required".equals(code)) {
                    return text("ws_refused_not_allowed",
                            "This device's second desktop grant does not allow that action.");
                }
                if ("no_session".equals(code)) {
                    return text("ws_refused_not_running",
                            "The second desktop isn’t running on this PC.");
                }
                if ("revision_conflict".equals(code)) {
                    return text("ws_refused_changed",
                            "The second desktop changed on the PC.");
                }
                if ("not_session_owner".equals(code)) {
                    return text("ws_refused_not_attached",
                            "This device isn’t connected to the second desktop.");
                }
                if ("session_busy".equals(code) || "temporarily_unavailable".equals(code)) {
                    return text("native_error_busy",
                            "The PC is busy. Try again in a moment.");
                }
                return text("ws_err_action_failed", "The second desktop couldn’t complete that request.");
            }
            case INVALID_ARGUMENT:
                return error.getMessage() == null
                        ? text("ws_err_action_failed", "The second desktop couldn’t complete that request.")
                        : error.getMessage();
            default:
                return text("ws_err_action_failed", "The second desktop couldn’t complete that request.");
        }
    }

    private static void deleteQuietly(@Nullable String path) {
        if (path != null && !path.isEmpty()) WorkFileStore.deleteQuietly(new File(path));
    }

    private void reportError(String action, NativeApiException error) {
        if ("end".equals(action)) ending = false;
        // No answer is part of the lost connection, and that message already says what to do.
        if (!("status".equals(action) && isLossOpen()
                && error.getKind() == NativeApiException.Kind.NETWORK)) {
            lastError = describeError(error);
            lastMessage = null;
        } else if (isEnding() && ++endUnanswered >= END_UNANSWERED_MOST) {
            // More likely the network is away, and the PC may never have heard of the end.
            ending = false;
            sayConnectionLost();
        }
        notifyError(action, error);
        notifyChanged();
        askWhetherLeft(action);
    }

    /** Asks once whether the visit goes on, and lets the reason for the question stand. */
    private void askWhetherLeft(String action) {
        if (!action.equals(leaving) || !hasAttachment()) return;
        leavingFailed = true;
        askStatus(null, lastError);
    }

    void failLocal(String action, String message) {
        NativeApiException error = new NativeApiException(
                NativeApiException.Kind.INVALID_ARGUMENT, message);
        lastError = message;
        lastMessage = null;
        notifyError(action, error);
        notifyChanged();
    }

    private void notifyChanged() {
        for (Listener current : listeners) current.onWorkStateChanged(this);
    }

    private void notifyError(String action, NativeApiException error) {
        for (Listener current : listeners) current.onWorkError(action, error);
    }

    private synchronized long nextRequestId() {
        requestId++;
        return requestId;
    }

    private static Number unsigned(long bits) {
        if (bits >= 0) return bits;
        return BigInteger.valueOf(bits & Long.MAX_VALUE).setBit(Long.SIZE - 1);
    }

    private static Json.Obj envelope(String attachment, long generation, long requestId,
                                     Json.Obj operation) {
        Json.Obj root = Json.obj();
        if (attachment != null && !attachment.isEmpty()) {
            root.put("attachment", attachment);
        }
        root.put("generation", unsigned(generation))
                .put("request_id", unsigned(requestId))
                .put("operation", operation);
        return root;
    }

    private void applySessionReply(NativeWorkstation.SessionReply reply, String action) {
        if (reply.isTicket() && reply.ticket != null) {
            leaving = null;
            ending = false;
            NativeWorkstation.AttachmentTicket ticket = reply.ticket;
            boolean callerRelease = "handoff".equals(action) && isReleasedTicket(ticket);
            boolean disconnect = "disconnect".equals(action);
            boolean handoff = "handoff".equals(action);
            boolean end = "end".equals(action);
            if (disconnect || callerRelease || end) {
                if (disconnect) {
                    RetainedContinuity captured = captureContinuity();
                    if (captured != null) {
                        retainedContinuity = captured;
                        continuedAttachmentIdentity = null;
                    } else {
                        discardRetainedResumeState();
                    }
                } else {
                    // Handoff and end invalidate the ownership history; never carry state.
                    discardRetainedResumeState();
                }
                lastTicket = ticket;
                lastRefusal = null;
                role = ticket.role;
                invalidateAttachmentState();
                attachmentToken = null;
                presentationKind = PresentationKind.APPS;
            } else {
                boolean allowContinuity = "resume".equals(action)
                        || "start".equals(action) || "restart".equals(action);
                boolean continued = allowContinuity && retainedContinuity != null
                        && retainedMatchesTicket(retainedContinuity, ticket);
                long previousGeneration = generation;
                boolean generationChanged = previousGeneration != 0L
                        && ticket.generation != previousGeneration;
                boolean hadRetained = retainedContinuity != null;
                boolean discard = hadRetained || generationChanged;
                retainedContinuity = null;
                if (continued) {
                    transfers = retainedTransfersForResume(transfers);
                    fileOffers = Collections.emptyList();
                } else if (discard) {
                    transfers = Collections.emptyList();
                    fileOffers = Collections.emptyList();
                }
                lastTicket = ticket;
                lastRefusal = null;
                role = ticket.role;
                resetBrowserAccess();
                resetViewerAccess();
                attachmentEpoch++;
                attachmentToken = ticket.token;
                generation = ticket.generation;
                if (previousGeneration != 0L && ticket.generation != previousGeneration) {
                    displays = Collections.emptyList();
                    displaysRevision = 0L;
                }
                AttachmentIdentity newIdentity = new AttachmentIdentity(stateInstanceId,
                        attachmentEpoch, ticket.generation, filesPolicyRevision,
                        ticket.role, ticket.scope);
                currentIdentity = newIdentity;
                ownVisit = null;
                lossOpen = false;
                continuedAttachmentIdentity = continued ? newIdentity : null;
                if (!continued && discard) notifyRetainedFilesDiscarded();
                presentationKind = NativeWorkstation.PRESENTATION_DESKTOP.equals(ticket.scope)
                        ? PresentationKind.FULL_DESKTOP
                        : PresentationKind.APPS;
                clearSharedFolders();
                fileOperationInFlight = false;
                fullDesktopTransitionInFlight = false;
                pendingPresentation = null;
                if ("ended".equals(phase) || "detached".equals(phase) || "unknown".equals(phase)) {
                    phase = "active";
                }
            }
            if ("disconnect".equals(action)) {
                phase = "detached";
                lastMessage = text("ws_msg_disconnected",
                        "The second desktop is still running on the PC.");
            } else if ("handoff".equals(action)) {
                if (callerRelease) {
                    phase = "detached";
                } else {
                    phase = "active";
                }
                lastMessage = text("ws_msg_handed_off", "Control handed off.");
            } else if ("end".equals(action)) {
                phase = "ended";
                lastMessage = text("ws_msg_ended", "Signed out of the second desktop.");
            } else if ("restart".equals(action)) {
                lastMessage = text("ws_msg_restarting", "Restarting second desktop apps…");
            } else if ("resume".equals(action)) {
                lastMessage = text("ws_msg_resumed", "Resumed the second desktop.");
            } else if ("watch".equals(action)) {
                lastMessage = text("ws_msg_watching", "Viewing the second desktop.");
            } else {
                lastMessage = text("ws_msg_started", "Started the second desktop.");
            }
        } else if (reply.isRefused()) {
            if ("end".equals(action)) ending = false;
            lastRefusal = reply.refused;
            refusedPresentation = false;
            lastError = said(reply.refused);
            lastMessage = null;
        }
        notifyChanged();
        if (reply.isRefused()) askWhetherLeft(action);
    }

    private void applyStatus(Json.Obj json) {
        long previousGeneration = generation;
        long previousRevision = revision;
        boolean hadRead = canReadFiles();
        boolean hadWrite = canWriteFiles();
        boolean hadClipboardRead = canAcceptClipboardFiles();
        boolean hadClipboardWrite = canSendClipboardFiles();
        hasStatus = true;
        if (json.has("revision")) revision = json.getUnsignedLong("revision");
        if (json.has("generation")) generation = json.getUnsignedLong("generation");
        phase = json.optString("phase", "unknown");
        ready = json.optBoolean("ready", false);
        pcEnding = json.optBoolean("ending", false);
        controller = parseMember(json.optObject("controller"), 0);
        followOwnVisit();
        // A label and join time are display metadata. Only retain a known
        // visit from the same authoritative audience, never across revisions.
        List<Member> previousViewers = previousGeneration == generation
                && previousRevision == revision && json.has("revision") && json.has("generation")
                ? new ArrayList<>(viewers) : Collections.emptyList();
        List<Member> nextViewers = new ArrayList<>();
        Json.Arr rawViewers = json.optArray("viewers");
        int rawViewerCount = rawViewers == null ? 0
                : Math.min(rawViewers.length(), MAX_VIEWER_ROWS);
        for (int i = 0; i < rawViewerCount; i++) {
            Json.Obj rawViewer = rawViewers.optObject(i);
            Member member = parseMember(rawViewer, readVisit(rawViewer));
            if (member == null) continue;
            long visit = member.visit;
            if (member.visit == 0) {
                for (int j = 0; j < previousViewers.size(); j++) {
                    Member old = previousViewers.get(j);
                    if (old.visit != 0 && old.role.equals(member.role)
                            && old.device.equals(member.device)
                            && old.sinceUnixMs == member.sinceUnixMs) {
                        visit = old.visit;
                        previousViewers.remove(j);
                        break;
                    }
                }
            }
            nextViewers.add(visit == member.visit ? member
                    : new Member(member.role, member.device, member.sinceUnixMs, visit, member.away));
        }
        viewers = Collections.unmodifiableList(nextViewers);
        Json.Obj caller = json.optObject("caller");
        if (caller != null) {
            Set<String> peripheralGrants = new LinkedHashSet<>();
            Json.Arr rawPeripherals = caller.optArray("peripherals");
            for (int i = 0; rawPeripherals != null && i < rawPeripherals.length(); i++) {
                peripheralGrants.add(rawPeripherals.getString(i));
            }
            grants = new Grants(caller.optString("role", "unknown"),
                    caller.optBoolean("wan", false),
                    caller.optBoolean("control", false),
                    caller.optBoolean("terminal", false),
                    caller.optBoolean("clipboard_read", false),
                    caller.optBoolean("clipboard_write", false),
                    caller.optBoolean("files_read", false),
                    caller.optBoolean("files_write", false),
                    caller.optBoolean("notifications", false),
                    caller.optBoolean("approval_required", false),
                    peripheralGrants);
            if (role == null) role = grants.role;
        } else {
            grants = Grants.NONE;
        }
        if (hadRead && !canReadFiles()) readRevision++;
        if (hadWrite && !canWriteFiles()) writeRevision++;
        if (hadClipboardRead && !canAcceptClipboardFiles()) clipboardReadRevision++;
        if (hadClipboardWrite && !canSendClipboardFiles()) clipboardWriteRevision++;
        if (!canBrowseFiles()) clearSharedFolders();
        else if (!canReadFiles() && currentShareId != null) clearDirectory();
        if (!canInviteBrowser()) resetBrowserAccess();
        if (!hasLiveControlAttachment()
                || (inviteeGeneration != 0 && inviteeGeneration != generation)) {
            clearViewerEligibility();
        }
        displayCount = json.optInt("displays", displayCount);
        appCount = json.optInt("apps", appCount);
        peripheralsAttached = json.optInt("peripherals_attached", peripheralsAttached);
        capabilities = NativeWorkstation.Capabilities.fromJson(json);
        pcVideoLimits = VideoLimits.read(json.optObject("capabilities"));
        securityKeyCapability = capabilities.securityKey;
        Json.Obj rawTelemetry = json.optObject("telemetry");
        telemetry = rawTelemetry == null ? null : new Telemetry(
                rawTelemetry.optInt("video_rate_millihz", 0),
                rawTelemetry.optInt("bitrate_kbps", 0),
                rawTelemetry.optLong("sample_age_ms", 0));
        boolean offeredToResume = retainedContinuity != null;
        reconcileRetainedContinuityAfterStatus();
        followEnd(offeredToResume);
        // Nobody comes back by itself then. The offer to resume stays.
        if (!hasAttachment() && "pc_locked".equals(json.optString("disconnected", ""))) {
            lastMessage = text("ws_msg_pc_locked", "The PC was locked.");
        }
    }

    /** Until the PC has begun to end Work, its status names this visit as before. */
    private void followEnd(boolean offeredToResume) {
        // The PC answers an End at once; its status says when the sign-out is over.
        if (pcEnding) {
            ending = true;
            lastMessage = text("ws_msg_ending", "Signing out of the second desktop…");
            return;
        }
        boolean ended = "ended".equals(phase);
        if (ended && (ending || offeredToResume)) {
            lastMessage = text("ws_msg_ended", "Signed out of the second desktop.");
        } else if (!ending || isLossOpen() || hasAttachment() && "active".equals(phase)) {
            return;
        } else if ("detached".equals(phase)) {
            // It never heard of the end.
            sayConnectionLost();
        } else {
            lastMessage = null;
        }
        ending = false;
    }

    /**
     * Right after a lost connection the PC may not have noticed it yet and names this device as
     * before. That is neither somebody else's visit nor the end of the offer to resume.
     */
    private void followOwnVisit() {
        lossOpen = false;
        if (hasAttachment()) {
            if (leavingFailed && isOwnVisit(controller)) leaving = null;
            // The first entry only: a later one can belong to somebody who took over.
            if (ownVisit == null && currentIdentity != null
                    && "control".equals(currentIdentity.role)) {
                ownVisit = controller;
            }
        } else if (retainedContinuity != null && "active".equals(phase) && isOwnVisit(controller)) {
            lossOpen = true;
            phase = "detached";
            controller = null;
        }
    }

    private boolean isOwnVisit(@Nullable Member named) {
        return ownVisit != null && named != null && ownVisit.device.equals(named.device)
                && ownVisit.sinceUnixMs == named.sinceUnixMs;
    }

    private void reconcileRetainedContinuityAfterStatus() {
        boolean dead = "blocked".equals(phase) || "ended".equals(phase);
        if (dead) {
            if (hasAttachment()) {
                retainedContinuity = null;
                continuedAttachmentIdentity = null;
                notifyRetainedFilesDiscarded();
            } else if (retainedContinuity != null || !transfers.isEmpty()
                    || !fileOffers.isEmpty()) {
                discardRetainedResumeState();
            }
            return;
        }
        if (hasAttachment() && currentIdentity != null
                && "control".equals(currentIdentity.role)
                && (!grants.control || "none".equals(grants.role)
                        || "revoked".equals(grants.role))) {
            retainedContinuity = null;
            continuedAttachmentIdentity = null;
            notifyRetainedFilesDiscarded();
            return;
        }
        RetainedContinuity retained = retainedContinuity;
        if (retained == null) return;
        boolean phaseOk = "detached".equals(phase) || "active".equals(phase);
        boolean callerControl = grants.control && "control".equals(grants.role);
        boolean genOk = continuationGeneration(retained.generation, generation)
                && Long.compareUnsigned(revision, retained.statusRevision) >= 0;
        boolean hostOk = !retained.hostFingerprint.isEmpty()
                && retained.hostFingerprint.equals(hostPairingFingerprint());
        boolean continuous = phaseOk && callerControl && controller == null && genOk && hostOk
                && grantsMatchSnapshot(retained, grants);
        if (!continuous) discardRetainedResumeState();
    }

    @Nullable
    private static Member parseMember(@Nullable Json.Obj json, long visit) {
        if (json == null) return null;
        return new Member(json.optString("role", "unknown"),
                boundedText(json.optString("device", ""), MAX_DISPLAY_NAME_LENGTH),
                json.optLong("since_unix_ms", 0), visit, json.optBoolean("away", false));
    }

    private static long readVisit(@Nullable Json.Obj json) {
        if (json == null || !json.has("visit") || json.isNull("visit")) return 0L;
        try {
            return json.getUnsignedLong("visit");
        } catch (RuntimeException malformed) {
            return 0L;
        }
    }

    private static List<Member> extractViewers(Json.Obj json) {
        List<Member> next = new ArrayList<>();
        Json.Arr raw = json == null ? null : json.optArray("viewers");
        int count = raw == null ? 0 : Math.min(raw.length(), MAX_VIEWER_ROWS);
        for (int i = 0; i < count; i++) {
            Json.Obj item = raw.optObject(i);
            if (item == null) continue;
            try {
                long visit = readVisit(item);
                String role = strictString(item, "role");
                String device = strictString(item, "device");
                next.add(new Member(role == null ? "viewer" : role,
                        device == null ? "" : boundedText(device, MAX_DISPLAY_NAME_LENGTH),
                        item.optLong("since_unix_ms", 0), visit, item.optBoolean("away", false)));
            } catch (RuntimeException malformed) {
                // A malformed row never blocks the rest of the bounded snapshot.
            }
        }
        return next;
    }

    private static List<Invitee> extractInvitees(Json.Obj json) {
        List<Invitee> next = new ArrayList<>();
        Json.Arr raw = json == null ? null : json.optArray("invitees");
        if (raw == null) return next;
        Set<String> seenDevices = new LinkedHashSet<>();
        int count = Math.min(raw.length(), MAX_INVITEE_ROWS);
        for (int i = 0; i < count; i++) {
            Json.Obj item = raw.optObject(i);
            if (item == null) continue;
            String device = strictString(item, "device");
            if (device == null || device.isEmpty()
                    || device.length() > MAX_INVITEE_DEVICE_LENGTH) {
                continue;
            }
            if (!seenDevices.add(device)) continue;
            String name = strictString(item, "name");
            boolean invited = false;
            Object invitedRaw = item.raw("invited");
            if (invitedRaw instanceof Boolean) invited = (Boolean) invitedRaw;
            next.add(new Invitee(device,
                    name == null ? "" : boundedText(name, MAX_DISPLAY_NAME_LENGTH),
                    invited));
        }
        return next;
    }

    @Nullable
    private static String strictString(@Nullable Json.Obj json, String key) {
        if (json == null) return null;
        Object value = json.raw(key);
        return value instanceof String ? (String) value : null;
    }

    @NonNull
    private static String boundedText(@Nullable String value, int maxChars) {
        if (value == null) return "";
        if (value.length() <= maxChars) return value;
        int end = Math.max(0, maxChars);
        if (end > 0 && Character.isHighSurrogate(value.charAt(end - 1))) end--;
        return value.substring(0, end);
    }

    private void parseViewersSnapshot(@NonNull Json.Obj json, boolean allowInvitees) {
        if (json.has("revision") && !json.isNull("revision")) {
            try {
                long nextRevision = json.getUnsignedLong("revision");
                if (Long.compareUnsigned(nextRevision, revision) >= 0) {
                    revision = nextRevision;
                }
            } catch (RuntimeException malformed) {
                // Ignore a malformed revision rather than regressing cached state.
            }
        }
        viewers = Collections.unmodifiableList(extractViewers(json));
        boolean inviteesPresent = json.raw("invitees") instanceof Json.Arr;
        if (allowInvitees && inviteesPresent) {
            invitees = Collections.unmodifiableList(extractInvitees(json));
            inviteeGeneration = generation;
            inviteeListPresent = true;
        } else {
            invitees = Collections.emptyList();
            inviteeGeneration = 0;
            inviteeListPresent = false;
        }
        viewerListLoaded = true;
    }

    private void parseDisplays(Json.Obj json) {
        if (json.has("revision")) displaysRevision = json.getUnsignedLong("revision");
        if (json.has("generation")) generation = json.getUnsignedLong("generation");
        takeNewerRevision(json);
        List<Display> next = new ArrayList<>();
        Json.Arr raw = json.optArray("displays");
        for (int i = 0; raw != null && i < raw.length(); i++) {
            Json.Obj item = raw.getObject(i);
            next.add(new Display(
                    item.getUnsignedLong("id"),
                    item.optInt("x", 0),
                    item.optInt("y", 0),
                    item.optInt("width", 0),
                    item.optInt("height", 0),
                    item.optInt("scale_pct", 100),
                    item.optString("orientation", "landscape"),
                    item.optBoolean("primary", false)));
        }
        displays = Collections.unmodifiableList(next);
        displayCount = displays.size();
    }

    private void parseApps(Json.Obj json) {
        if (json.has("revision")) appsRevision = json.getUnsignedLong("revision");
        if (json.has("generation")) generation = json.getUnsignedLong("generation");
        takeNewerRevision(json);
        List<App> next = new ArrayList<>();
        Json.Arr raw = json.optArray("apps");
        for (int i = 0; raw != null && i < raw.length(); i++) {
            Json.Obj item = raw.getObject(i);
            Long presentation = item.has("presentation") && !item.isNull("presentation")
                    ? item.getUnsignedLong("presentation") : null;
            next.add(new App(item.getUnsignedLong("app_id"),
                    item.optString("state", "unknown"), presentation));
        }
        apps = Collections.unmodifiableList(next);
        appCount = apps.size();
    }

    private void parseManage(Json.Obj json) {
        if (json.has("revision")) revision = json.getUnsignedLong("revision");
        if (json.has("generation")) generation = json.getUnsignedLong("generation");
        List<Process> nextProcesses = new ArrayList<>();
        Json.Arr rawProcesses = json.optArray("processes");
        for (int i = 0; rawProcesses != null && i < rawProcesses.length(); i++) {
            Json.Obj item = rawProcesses.getObject(i);
            nextProcesses.add(new Process(item.getInt("pid"),
                    item.getUnsignedLong("created_unix_ms"),
                    item.optString("kind", "unknown")));
        }
        processes = Collections.unmodifiableList(nextProcesses);
        List<Peripheral> nextPeripherals = new ArrayList<>();
        Json.Arr rawPeripherals = json.optArray("peripherals");
        for (int i = 0; rawPeripherals != null && i < rawPeripherals.length(); i++) {
            Json.Obj item = rawPeripherals.getObject(i);
            nextPeripherals.add(new Peripheral(item.getUnsignedLong("id"),
                    item.optString("class", "unknown"),
                    item.optBoolean("attached", false)));
        }
        peripherals = Collections.unmodifiableList(nextPeripherals);
        Json.Obj rawTerminal = json.optObject("terminal");
        terminal = rawTerminal == null ? null : new Terminal(
                rawTerminal.getUnsignedLong("app_id"),
                rawTerminal.getUnsignedLong("since_unix_ms"));
        int attached = 0;
        for (Peripheral peripheral : peripherals) if (peripheral.attached) attached++;
        peripheralsAttached = attached;
    }

    private void parseBrowserListing(Json.Obj json) {
        List<BrowserGrant> next = new ArrayList<>();
        Json.Arr raw = json.optArray("grants");
        for (int i = 0; raw != null && i < raw.length(); i++) {
            Json.Obj item = raw.getObject(i);
            Long lastUsed = item.has("last_used_unix_ms") && !item.isNull("last_used_unix_ms")
                    ? item.getUnsignedLong("last_used_unix_ms") : null;
            next.add(new BrowserGrant(item.getUnsignedLong("expires_unix_ms"), lastUsed));
        }
        browserGrants = Collections.unmodifiableList(next);
        takeNewerRevision(json);
    }

    /**
     * The PC counts on with every program started and every display changed, and refuses End, Disconnect,
     * Restart, Hand off and Apply displays from a device that names an older number. An older answer never
     * lowers it.
     */
    private void takeNewerRevision(Json.Obj json) {
        if (!json.has("revision")) return;
        long fresh = json.getUnsignedLong("revision");
        if (Long.compareUnsigned(fresh, revision) > 0) revision = fresh;
    }

    private static int clamp(int value, int min, int max) {
        return Math.max(min, Math.min(max, value));
    }

    @Override
    public String toString() {
        return "WorkHostState{phase=" + phase + ",ready=" + ready
                + ",hasAttachment=" + hasAttachment() + "}";
    }
}
