/** Nightjar's typed Paired Work session control transport. */
package com.limelight.nativeapi;

import androidx.annotation.Nullable;

import com.limelight.nvstream.jni.Json;

import java.math.BigInteger;
import java.util.ArrayList;
import java.util.Collections;
import java.util.List;

/**
 * Paired Work controller session control ({@code /api/native/v1/workstation/*}). Gate on the
 * host's current native {@code workstation.control.v1} listing and this device's live Work grant
 * (view or control); gaming grants alone never enable it. The opaque attachment travels only in
 * the bounded request body and is never put into a URL, log line or cache. The session reply is a
 * ticket or a structured refusal; the other routes answer their full state or a structured error.
 */
public final class NativeWorkstation {
    /** The native feature string that advertises these endpoints. */
    public static final String FEATURE = "workstation.control.v1";
    /** The client's request body bound, matching the host's 16 KiB limit. */
    public static final int MAX_REQUEST_BYTES = 16 * 1024;
    /** The ALPN every attachment ticket names. */
    public static final String WORK_ALPN = "rubylight-work/1";
    /** Additive peripheral class for controller-only security keys (WebAuthn). */
    public static final String PERIPHERAL_SECURITY_KEY = "security_key";
    /** Authoritative presentation target for approved application windows. */
    public static final String PRESENTATION_APPS = "apps";
    /** Authoritative presentation target for the full isolated desktop. */
    public static final String PRESENTATION_DESKTOP = "desktop";

    private NativeWorkstation() {
    }

    // Keep the full u64 bit pattern in Java longs. Emit an unsigned decimal
    // integer on the wire, including when Java's sign bit is set.
    private static Number unsigned(long bits) {
        if (bits >= 0) return bits;
        return BigInteger.valueOf(bits & Long.MAX_VALUE).setBit(Long.SIZE - 1);
    }

    private static long optUnsignedLong(Json.Obj json, String key, long fallback) {
        if (json == null || !json.has(key) || json.isNull(key)) return fallback;
        try {
            return json.getUnsignedLong(key);
        } catch (Json.SyntaxException ignored) {
            return json.optLong(key, fallback);
        }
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

    /** One typed request for {@code POST /workstation/session}. */
    public static final class SessionRequest {
        private final String attachment;
        private final long generation;
        private final long requestId;
        private final long expectedGeneration;
        private final long expectedRevision;
        private final Json.Obj action;

        private SessionRequest(String attachment, long generation, long requestId,
                               long expectedGeneration, long expectedRevision, Json.Obj action) {
            this.attachment = attachment;
            this.generation = generation;
            this.requestId = requestId;
            this.expectedGeneration = expectedGeneration;
            this.expectedRevision = expectedRevision;
            this.action = action;
        }

        /** Brings the workstation up (or takes control of a detached one). No attachment yet. */
        public static SessionRequest start(long generation, long requestId) {
            return start(generation, requestId, 0, 0);
        }

        /** Brings the workstation up with the caller's observed status baseline. */
        public static SessionRequest start(long generation, long requestId,
                                           long expectedGeneration, long expectedRevision) {
            return new SessionRequest(null, generation, requestId,
                    expectedGeneration, expectedRevision, Json.obj().put("action", "start"));
        }

        /** Reattaches to a detached workstation as its controller. No attachment yet. */
        public static SessionRequest resume(long generation, long requestId,
                                            long expectedGeneration, long expectedRevision) {
            return new SessionRequest(null, generation, requestId,
                    expectedGeneration, expectedRevision, Json.obj().put("action", "resume"));
        }

        /** Joins as a viewer; a view grant suffices. No attachment yet. */
        public static SessionRequest watch(long generation, long requestId,
                                           long expectedGeneration, long expectedRevision) {
            return new SessionRequest(null, generation, requestId,
                    expectedGeneration, expectedRevision, Json.obj().put("action", "watch"));
        }

        /**
         * Releases control when this device is attached, or asks to continue the live
         * workstation here when unaffiliated (the empty attachment omits the token). Work and
         * viewers stay throughout.
         */
        public static SessionRequest handoff(String attachment, long generation, long requestId,
                                             long expectedGeneration, long expectedRevision) {
            return new SessionRequest(attachment, generation, requestId,
                    expectedGeneration, expectedRevision, Json.obj().put("action", "handoff"));
        }

        /** Ends this device's own visit; work keeps running. */
        public static SessionRequest disconnect(String attachment, long generation, long requestId,
                                                long expectedGeneration, long expectedRevision) {
            return new SessionRequest(attachment, generation, requestId,
                    expectedGeneration, expectedRevision, Json.obj().put("action", "disconnect"));
        }

        /** Stops and restarts the workstation's apps; the PC is never rebooted. Needs the flag. */
        public static SessionRequest restart(String attachment, long generation, long requestId,
                                             long expectedGeneration, long expectedRevision,
                                             boolean confirmRestart) {
            return new SessionRequest(attachment, generation, requestId, expectedGeneration,
                    expectedRevision, Json.obj().put("action", "restart")
                            .put("confirm_restart", confirmRestart));
        }

        /** Signs the workstation out; unsaved work may be lost. Needs the flag. */
        public static SessionRequest end(String attachment, long generation, long requestId,
                                         long expectedGeneration, long expectedRevision,
                                         boolean confirmEnd) {
            return new SessionRequest(attachment, generation, requestId, expectedGeneration,
                    expectedRevision, Json.obj().put("action", "end")
                            .put("confirm_end", confirmEnd));
        }

        /**
         * Atomically switches workstation presentation between approved apps ({@code "apps"}) and
         * the full isolated desktop ({@code "desktop"}) with host-enforced viewer consent.
         */
        public static SessionRequest switchPresentation(
                String attachment, long generation, long requestId,
                long expectedGeneration, long expectedRevision,
                String target, boolean disconnectViewers, List<Long> reauthorizeViewers) {
            if (!PRESENTATION_APPS.equals(target) && !PRESENTATION_DESKTOP.equals(target)) {
                throw new IllegalArgumentException("target must be apps or desktop");
            }
            boolean hasReauth = reauthorizeViewers != null && !reauthorizeViewers.isEmpty();
            if (PRESENTATION_APPS.equals(target) && (disconnectViewers || hasReauth)) {
                throw new IllegalArgumentException(
                        "switching back to apps does not accept viewer sharing decisions");
            }
            if (disconnectViewers && hasReauth) {
                throw new IllegalArgumentException(
                        "cannot disconnect and reauthorize viewers at the same time");
            }
            Json.Obj action = Json.obj()
                    .put("action", "switch_presentation")
                    .put("target", target);
            if (disconnectViewers) {
                action.put("disconnect_viewers", true);
            }
            if (hasReauth) {
                Json.Arr arr = Json.arr();
                for (Long viewerId : reauthorizeViewers) {
                    if (viewerId == null || viewerId == 0L) {
                        throw new IllegalArgumentException("viewer id must be nonzero");
                    }
                    arr.add(unsigned(viewerId));
                }
                action.put("reauthorize_viewers", arr);
            }
            return new SessionRequest(attachment, generation, requestId,
                    expectedGeneration, expectedRevision, action);
        }

        Json.Obj toJson() {
            Json.Obj root = Json.obj();
            if (attachment != null && !attachment.isEmpty()) {
                root.put("attachment", attachment);
            }
            root.put("generation", unsigned(generation))
                    .put("request_id", unsigned(requestId))
                    .put("expected_generation", unsigned(expectedGeneration))
                    .put("expected_revision", unsigned(expectedRevision))
                    .put("action", action);
            return root;
        }

        @Override
        public String toString() {
            return "NativeWorkstation.SessionRequest{generation=" + generation
                    + ",requestId=" + requestId + "}";
        }
    }

    /** One typed request for the other five {@code /workstation/*} routes. */
    public static final class OperationRequest {
        private final String attachment;
        private final long generation;
        private final long requestId;
        private final Json.Obj operation;

        private OperationRequest(String attachment, long generation, long requestId,
                                 Json.Obj operation) {
            this.attachment = attachment;
            this.generation = generation;
            this.requestId = requestId;
            this.operation = operation;
        }

        /** {@code POST /workstation/viewers} list ({@code {"op":"list"}}). */
        public static OperationRequest viewersList(String attachment, long generation, long requestId) {
            return new OperationRequest(attachment, generation, requestId, Json.obj().put("op", "list"));
        }

        /** {@code POST /workstation/displays} get ({@code {"op":"get"}}). */
        public static OperationRequest displaysGet(String attachment, long generation, long requestId) {
            return new OperationRequest(attachment, generation, requestId, Json.obj().put("op", "get"));
        }

        /** {@code POST /workstation/apps} list ({@code {"op":"list"}}). */
        public static OperationRequest appsList(String attachment, long generation, long requestId) {
            return new OperationRequest(attachment, generation, requestId, Json.obj().put("op", "list"));
        }

        /** {@code POST /workstation/apps} launch ({@code {"op":"launch"}}). */
        public static OperationRequest appsLaunch(String attachment, long generation, long requestId,
                                                  long appId) {
            return new OperationRequest(attachment, generation, requestId,
                    Json.obj().put("op", "launch").put("app_id", unsigned(appId)));
        }

        /** {@code POST /workstation/apps} close one app's window ({@code {"op":"close_window"}}). */
        public static OperationRequest appsCloseWindow(String attachment, long generation, long requestId,
                                                       long appId) {
            return new OperationRequest(attachment, generation, requestId,
                    Json.obj().put("op", "close_window").put("app_id", unsigned(appId)));
        }

        /** {@code POST /workstation/manage} list processes ({@code {"op":"list_processes"}}). */
        public static OperationRequest manageListProcesses(String attachment, long generation,
                                                           long requestId) {
            return new OperationRequest(attachment, generation, requestId,
                    Json.obj().put("op", "list_processes"));
        }

        /** {@code POST /workstation/manage} open the terminal; needs the terminal grant. */
        public static OperationRequest manageOpenTerminal(String attachment, long generation,
                                                          long requestId) {
            return new OperationRequest(attachment, generation, requestId,
                    Json.obj().put("op", "open_terminal"));
        }

        /** {@code POST /workstation/browser} issue ({@code {"op":"issue"}}). */
        public static OperationRequest browserIssue(String attachment, long generation, long requestId,
                                                    long seconds) {
            return new OperationRequest(attachment, generation, requestId,
                    Json.obj().put("op", "issue").put("seconds", seconds));
        }

        /** {@code POST /workstation/browser} revoke ({@code {"op":"revoke"}}). */
        public static OperationRequest browserRevoke(String attachment, long generation, long requestId,
                                                     String token) {
            return new OperationRequest(attachment, generation, requestId,
                    Json.obj().put("op", "revoke").put("token", token));
        }

        Json.Obj toJson() {
            return envelope(attachment, generation, requestId, operation);
        }

        @Override
        public String toString() {
            return "NativeWorkstation.OperationRequest{generation=" + generation
                    + ",requestId=" + requestId + "}";
        }
    }

    /**
     * True only for the optional host resume binding: exactly 32 lowercase hexadecimal
     * characters and not all zeroes. It is an opaque equality hint, never a credential.
     */
    public static boolean isValidResumeBinding(@Nullable String binding) {
        if (binding == null || binding.length() != RESUME_BINDING_LENGTH) return false;
        boolean nonzero = false;
        for (int i = 0; i < binding.length(); i++) {
            char c = binding.charAt(i);
            if (c >= '0' && c <= '9') {
                if (c != '0') nonzero = true;
            } else if (c >= 'a' && c <= 'f') {
                nonzero = true;
            } else {
                return false;
            }
        }
        return nonzero;
    }

    private static final int RESUME_BINDING_LENGTH = 32;

    /** The attachment ticket from a session action. */
    public static final class AttachmentTicket {
        /** Opaque; never logged or cached. */
        public final String token;
        public final long generation;
        /** {@code "control"} or {@code "viewer"}. */
        public final String role;
        /** Opaque presentation scope the ticket covers. */
        public final String scope;
        public final String workAlpn;
        public final int workPort;
        /**
         * Optional opaque equality hint for local resume state. Never a credential and never
         * included in {@link #toString()}; null when omitted or not a JSON string.
         */
        @Nullable public final String resumeBinding;
        /** True when the host included the optional {@code resume_binding} field at all. */
        public final boolean resumeBindingPresent;
        /** True only when {@link #resumeBinding} has the contract's 32 lowercase hex shape. */
        public final boolean resumeBindingValid;

        AttachmentTicket(Json.Obj json) {
            this.token = json.getString("attachment_token");
            this.generation = json.getUnsignedLong("generation");
            this.role = json.getString("role");
            this.scope = json.getString("scope");
            this.workAlpn = json.getString("work_alpn");
            this.workPort = json.getInt("work_port");
            this.resumeBindingPresent = json.has("resume_binding");
            Object rawBinding = json.raw("resume_binding");
            this.resumeBinding = rawBinding instanceof String ? (String) rawBinding : null;
            this.resumeBindingValid = resumeBindingPresent
                    && isValidResumeBinding(resumeBinding);
        }

        @Override
        public String toString() {
            return "NativeWorkstation.AttachmentTicket{generation=" + generation
                    + ",role=" + role + "}";
        }
    }

    /** A structured refusal from {@code POST /workstation/session}. */
    public static final class Refused {
        public final String reason;
        /** Plain English the UI can show as it is. */
        public final String message;
        /** Which sentence that is, for the UI's own text; empty from older hosts. */
        public final String code;

        Refused(Json.Obj json) {
            this.reason = json.getString("reason");
            this.message = json.getString("message");
            this.code = json.optString("code", "");
        }

        @Override
        public String toString() {
            return "NativeWorkstation.Refused{reason=" + reason + "}";
        }
    }

    /** The host's answer for {@code POST /workstation/session}: a ticket or a refusal. */
    public static final class SessionReply {
        public final long requestId;
        public final AttachmentTicket ticket;
        public final Refused refused;

        private SessionReply(long requestId, AttachmentTicket ticket, Refused refused) {
            this.requestId = requestId;
            this.ticket = ticket;
            this.refused = refused;
        }

        static SessionReply parse(Json.Obj json) {
            String result = json.getString("result");
            long requestId = json.getUnsignedLong("request_id");
            if ("ticket".equals(result)) {
                return new SessionReply(requestId, new AttachmentTicket(json.getObject("ticket")), null);
            }
            if ("refused".equals(result)) {
                Json.Obj refused = Json.obj()
                        .put("reason", json.getString("reason"))
                        .put("message", json.getString("message"))
                        .put("code", json.optString("code", ""));
                return new SessionReply(requestId, null, new Refused(refused));
            }
            throw new Json.SyntaxException("unknown workstation session reply: " + result);
        }

        public boolean isTicket() { return ticket != null; }
        public boolean isRefused() { return refused != null; }

        @Override
        public String toString() {
            return "NativeWorkstation.SessionReply{requestId=" + requestId + "}";
        }
    }

    /** Optional additive workstation capabilities; defaults to false for older hosts. */
    public static final class Capabilities {
        /** True only when the host passed live child-session security-key isolation checks. */
        public final boolean securityKey;
        /** Host input pipeline accepts RWIP v1 kind 7 wheel records. */
        public final boolean wheelInput;
        /** Host input pipeline accepts RWIP v1 kind 8 pen records (subject to Tablet grant). */
        public final boolean penInput;
        /** Host clipboard channel supports RGBA image items in addition to text. */
        public final boolean clipboardImage;
        /** Host file service supports outbound shared-folder downloads. */
        public final boolean filesDownload;
        /** Host accepts authenticated cancellation of individual Work transfers. */
        public final boolean fileCancel;
        /** Host can run and stream multiple approved app windows concurrently. */
        public final boolean multiApp;
        /** Host isolated audio worker supports client-to-host microphone forwarding. */
        public final boolean microphone;
        /** Host supports full-desktop presentation mode in addition to app windows. */
        public final boolean desktopPresentation;
        /** Host says when it stops one of the windows, if the video request asks for it. */
        public final boolean windowEnd;
        /** The PC's owner wants Work in the size of the controlling device's screen. */
        public final boolean matchScreen;
        /** An unused browser code lapses after an hour, however long the visit may last. */
        public final boolean browserCodeExpiry;
        public final boolean desktopPressRefused;

        public Capabilities(Json.Obj raw) {
            this.securityKey = raw != null && raw.optBoolean("security_key", false);
            this.wheelInput = raw != null && raw.optBoolean("wheel_input", false);
            this.penInput = raw != null && raw.optBoolean("pen_input", false);
            this.clipboardImage = raw != null && raw.optBoolean("clipboard_image", false);
            this.filesDownload = raw != null && raw.optBoolean("files_download", false);
            this.fileCancel = raw != null && raw.optBoolean("file_cancel", false);
            this.multiApp = raw != null && raw.optBoolean("multi_app", false);
            this.microphone = raw != null && raw.optBoolean("microphone", false);
            this.desktopPresentation = raw != null && raw.optBoolean("desktop_presentation", false);
            this.windowEnd = raw != null && raw.optBoolean("window_end", false);
            this.matchScreen = raw != null && raw.optBoolean("match_screen", false);
            this.desktopPressRefused = raw != null && raw.optBoolean("desktop_press_refused", false);
            this.browserCodeExpiry = raw != null && raw.optBoolean("browser_code_expiry", false);
        }

        public static Capabilities fromJson(Json.Obj json) {
            Json.Obj raw = json == null ? null : json.optObject("capabilities");
            return new Capabilities(raw);
        }

        public boolean isEmpty() {
            return !securityKey && !wheelInput && !penInput && !clipboardImage && !filesDownload && !fileCancel
                    && !multiApp && !microphone && !desktopPresentation && !windowEnd
                    && !browserCodeExpiry && !desktopPressRefused;
        }
    }

    // ------------------------------------------------------------------
    // Shared-folder browsing and upload preparation (POST /workstation/files)
    // ------------------------------------------------------------------

    /** One administrator-approved shared folder; opaque ids and display label only. */
    public static final class ShareSummary {
        public final long shareId;
        public final String name;
        public final boolean readOnly;

        ShareSummary(Json.Obj json) {
            this.shareId = json.getUnsignedLong("share_id");
            this.name = json.getString("name");
            this.readOnly = json.optBoolean("read_only", false);
        }
    }

    /** One directory or file entry inside an approved share; no OS path travels. */
    public static final class FileEntrySummary {
        public final long entryId;
        public final String name;
        public final boolean isDir;
        public final long size;
        public final long version;
        public final long modifiedUnixMs;
        public final String sha256;

        FileEntrySummary(Json.Obj json) {
            this.entryId = json.getUnsignedLong("entry_id");
            this.name = json.getString("name");
            this.isDir = json.optBoolean("is_dir", false);
            this.size = json.optLong("size", 0L);
            this.version = optUnsignedLong(json, "version", 0L);
            this.modifiedUnixMs = json.optLong("modified_unix_ms", 0L);
            this.sha256 = json.has("sha256") && !json.isNull("sha256")
                    ? json.optString("sha256", null) : null;
        }
    }

    /** Host upload reservation for RWBN kind 11 direct uploads. */
    public static final class PreparedUpload {
        public final long shareId;
        public final long sourceId;
        public final long destinationId;
        public final long version;
        public final long policyRevision;

        PreparedUpload(Json.Obj json) {
            this.shareId = json.getUnsignedLong("share_id");
            this.sourceId = json.getUnsignedLong("source_id");
            this.destinationId = json.getUnsignedLong("destination_id");
            this.version = json.getUnsignedLong("version");
            this.policyRevision = json.getUnsignedLong("policy_revision");
        }
    }

    /** Typed response from POST /workstation/files. */
    public static final class FilesReply {
        public final long revision;
        public final long generation;
        public final long requestId;
        public final long policyRevision;
        public final List<ShareSummary> shares;
        public final List<FileEntrySummary> entries;
        public final String nextCursor;
        public final FileEntrySummary entry;
        public final PreparedUpload upload;

        FilesReply(Json.Obj json) {
            this.revision = json.getUnsignedLong("revision");
            this.generation = json.getUnsignedLong("generation");
            this.requestId = json.getUnsignedLong("request_id");
            this.policyRevision = optUnsignedLong(json, "policy_revision", 0L);
            Json.Arr rawShares = json.optArray("shares");
            List<ShareSummary> parsedShares = new ArrayList<>();
            for (int i = 0; rawShares != null && i < rawShares.length(); i++) {
                parsedShares.add(new ShareSummary(rawShares.getObject(i)));
            }
            this.shares = Collections.unmodifiableList(parsedShares);
            Json.Arr rawEntries = json.optArray("entries");
            List<FileEntrySummary> parsedEntries = new ArrayList<>();
            for (int i = 0; rawEntries != null && i < rawEntries.length(); i++) {
                parsedEntries.add(new FileEntrySummary(rawEntries.getObject(i)));
            }
            this.entries = Collections.unmodifiableList(parsedEntries);
            this.nextCursor = json.has("next_cursor") && !json.isNull("next_cursor")
                    ? json.optString("next_cursor", null) : null;
            this.entry = json.has("entry") && !json.isNull("entry")
                    ? new FileEntrySummary(json.getObject("entry")) : null;
            this.upload = json.has("upload") && !json.isNull("upload")
                    ? new PreparedUpload(json.getObject("upload")) : null;
        }
    }

    /** One strict POST /workstation/files request. */
    public static final class FilesRequest {
        private final String attachment;
        private final long generation;
        private final long requestId;
        private final Json.Obj operation;

        private FilesRequest(String attachment, long generation, long requestId,
                             Json.Obj operation) {
            this.attachment = attachment;
            this.generation = generation;
            this.requestId = requestId;
            this.operation = operation;
        }

        public static FilesRequest listShares(String attachment, long generation,
                                              long requestId) {
            return new FilesRequest(attachment, generation, requestId,
                    Json.obj().put("op", "list_shares"));
        }

        public static FilesRequest listDirectory(String attachment, long generation,
                                                 long requestId, long share, Long parentEntry,
                                                 String cursor) {
            Json.Obj op = Json.obj().put("op", "list_directory").put("share", unsigned(share));
            if (parentEntry != null) op.put("parent_entry", unsigned(parentEntry));
            if (cursor != null && !cursor.isEmpty()) op.put("cursor", cursor);
            return new FilesRequest(attachment, generation, requestId, op);
        }

        public static FilesRequest stat(String attachment, long generation, long requestId,
                                        long share, long entry) {
            return new FilesRequest(attachment, generation, requestId,
                    Json.obj().put("op", "stat").put("share", unsigned(share))
                            .put("entry", unsigned(entry)));
        }

        public static FilesRequest prepareUpload(String attachment, long generation,
                                                 long requestId, long share, Long parentEntry,
                                                 String name, long size, String sha256) {
            Json.Obj op = Json.obj().put("op", "prepare_upload").put("share", unsigned(share))
                    .put("name", name).put("size", unsigned(size)).put("sha256", sha256);
            if (parentEntry != null) op.put("parent_entry", unsigned(parentEntry));
            return new FilesRequest(attachment, generation, requestId, op);
        }

        public Json.Obj toJson() {
            return envelope(attachment, generation, requestId, operation);
        }

        /** Sends this request through the native API and parses the strictly typed reply. */
        public FilesReply post(NativeApiClient client) throws NativeApiException {
            if (client == null) {
                throw new NativeApiException(NativeApiException.Kind.INVALID_ARGUMENT,
                        "workstation files: missing client");
            }
            String body;
            try {
                body = toJson().toString();
            } catch (Json.SyntaxException e) {
                throw new NativeApiException(NativeApiException.Kind.INVALID_ARGUMENT,
                        "workstation files: invalid request");
            }
            if (body.getBytes(java.nio.charset.StandardCharsets.UTF_8).length
                    > MAX_REQUEST_BYTES) {
                throw new NativeApiException(NativeApiException.Kind.INVALID_ARGUMENT,
                        "workstation files request exceeds " + MAX_REQUEST_BYTES + " bytes");
            }
            String envelope = client.requestRaw("workstation.files", body);
            try {
                Json.Obj json = Json.parseObjectWithUnsignedLongs(envelope);
                Json.Obj ok = json.optObject("ok");
                if (ok != null) return new FilesReply(ok);
                Json.Obj error = json.optObject("error");
                if (error == null) {
                    throw new NativeApiException(NativeApiException.Kind.MALFORMED,
                            "Invalid workstation files reply");
                }
                throw new NativeApiException(NativeApiException.Kind.of(error.optString("kind")),
                        error.optString("message", "Native API error"),
                        error.optInt("http_status", 0),
                        error.isNull("code") ? null : error.optString("code", null),
                        error.isNull("setting") ? null : error.optString("setting", null),
                        error.optLong("retry_after_ms"),
                        error.isNull("title") ? null : error.optString("title", null),
                        error.isNull("next_step") ? null : error.optString("next_step", null),
                        error.isNull("technical_detail") ? null
                                : error.optString("technical_detail", null));
            } catch (Json.SyntaxException e) {
                throw new NativeApiException(NativeApiException.Kind.MALFORMED,
                        "Invalid workstation files reply");
            }
        }
    }

    /** The workstation's status: phase, members and this device's grants. */
    public static final class Status {
        public final long revision;
        public final long generation;
        /** {@code "active"}, {@code "detached"}, {@code "blocked"} or {@code "ended"}. */
        public final String phase;
        public final boolean ready;
        public final Json.Obj controller;
        public final List<Json.Obj> viewers;
        public final Json.Obj caller;
        public final Capabilities capabilities;

        Status(Json.Obj json) {
            this.revision = json.getUnsignedLong("revision");
            this.generation = json.getUnsignedLong("generation");
            this.phase = json.getString("phase");
            this.ready = json.optBoolean("ready", false);
            this.controller = json.isNull("controller") ? null : json.getObject("controller");
            Json.Arr rawViewers = json.optArray("viewers");
            List<Json.Obj> viewers = new ArrayList<>();
            for (int i = 0; rawViewers != null && i < rawViewers.length(); i++) {
                viewers.add(rawViewers.getObject(i));
            }
            this.viewers = Collections.unmodifiableList(viewers);
            this.caller = json.getObject("caller");
            this.capabilities = Capabilities.fromJson(json);
        }

        @Override
        public String toString() {
            return "NativeWorkstation.Status{revision=" + revision + ",phase=" + phase + "}";
        }
    }
}
