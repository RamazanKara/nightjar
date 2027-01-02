package com.limelight.nativeapi;

import com.limelight.nvstream.jni.Json;

import java.util.concurrent.atomic.AtomicBoolean;

/** Carries one native API call to a host; JNI in the app, a fake in the tests. Blocking. */
public interface NativeApiTransport {
    /** Throttled byte progress listener for streaming DVR clip downloads. */
    interface DvrDownloadProgress {
        void onProgress(long doneBytes, long totalBytes);
    }

    /** Per-transfer cancellation handle for a single streaming DVR clip download. */
    interface DvrDownloadHandle {
        void cancel();

        boolean isCancelled();
    }

    /** Per-call cancellation handle for a single {@code workstation.session} request. */
    interface WorkstationSessionHandle {
        void cancel();

        boolean isCancelled();
    }

    /** Allocates a per-call cancellation handle for {@link #workstationSession}. */
    default WorkstationSessionHandle createWorkstationSessionHandle() {
        AtomicBoolean cancelled = new AtomicBoolean();
        return new WorkstationSessionHandle() {
            @Override public void cancel() { cancelled.set(true); }
            @Override public boolean isCancelled() { return cancelled.get(); }
        };
    }

    /**
     * Dispatches {@code POST /workstation/session} with an optional per-call cancellation handle.
     * Defaults to {@code request(host, "workstation.session", payload)} for fake transports.
     */
    default String workstationSession(HostEndpoint host, String payload,
                                      WorkstationSessionHandle handle) throws NativeApiException {
        if (handle != null && handle.isCancelled()) {
            throw new NativeApiException(NativeApiException.Kind.CANCELLED, "Cancelled");
        }
        return request(host, "workstation.session", payload);
    }

    /** Returns the JSON envelope {"ok": ...} or {"error": {...}}; throws only when there is no answer. */
    String request(HostEndpoint host, String op, String argument) throws NativeApiException;

    /**
     * Reads host AI agent HUD status ({@code GET /api/native/v1/workstation/agent}).
     * Defaults to {@code request(host, "workstation.agent", "")} for fake transports in tests.
     */
    default String workstationAgentStatus(HostEndpoint host) throws NativeApiException {
        return request(host, "workstation.agent", "");
    }

    /**
     * Dispatches a host AI agent supervision action ({@code POST /api/native/v1/workstation/agent}).
     * Defaults to {@code request(host, "workstation.agent.action", {"action": ...})} for tests.
     */
    default String workstationAgentAction(HostEndpoint host, String action) throws NativeApiException {
        String arg;
        try {
            arg = Json.obj().put("action", action).toString();
        } catch (Json.SyntaxException e) {
            throw new NativeApiException(NativeApiException.Kind.INVALID_ARGUMENT,
                    "workstation agent: " + e.getMessage());
        }
        return request(host, "workstation.agent.action", arg);
    }

    /**
     * Dispatches a host AI agent supervision action with an optional pending request ID
     * ({@code {"action": "approve", "request_id": "..."}}).
     */
    default String workstationAgentAction(HostEndpoint host, String action, String requestId)
            throws NativeApiException {
        if (requestId == null || requestId.trim().isEmpty()) {
            return workstationAgentAction(host, action);
        }
        String arg;
        try {
            arg = Json.obj()
                    .put("action", action)
                    .put("request_id", requestId.trim())
                    .toString();
        } catch (Json.SyntaxException e) {
            throw new NativeApiException(NativeApiException.Kind.INVALID_ARGUMENT,
                    "workstation agent: " + e.getMessage());
        }
        return request(host, "workstation.agent.action", arg);
    }

    /** Allocates a per-transfer cancellation handle for {@link #downloadDvrClip}. */
    default DvrDownloadHandle createDvrDownloadHandle() {
        AtomicBoolean cancelled = new AtomicBoolean();
        return new DvrDownloadHandle() {
            @Override public void cancel() { cancelled.set(true); }
            @Override public boolean isCancelled() { return cancelled.get(); }
        };
    }

    /**
     * Streams a DVR clip to {@code destPath} with optional per-transfer cancellation and byte
     * progress callbacks. Defaults to the single-shot {@code dvr.clips.download} request for tests.
     */
    default String downloadDvrClip(HostEndpoint host, String clipId, String destPath,
                                   DvrDownloadHandle handle,
                                   DvrDownloadProgress progress) throws NativeApiException {
        if (handle != null && handle.isCancelled()) {
            throw new NativeApiException(NativeApiException.Kind.CANCELLED, "Download cancelled");
        }
        String arg;
        try {
            arg = Json.obj().put("id", clipId).put("dest_path", destPath).toString();
        } catch (Json.SyntaxException e) {
            throw new NativeApiException(NativeApiException.Kind.INVALID_ARGUMENT,
                    "dvr download: " + e.getMessage());
        }
        return request(host, "dvr.clips.download", arg);
    }
}
