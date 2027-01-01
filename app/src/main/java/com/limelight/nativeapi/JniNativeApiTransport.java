package com.limelight.nativeapi;

import com.limelight.LimeLog;
import com.limelight.nvstream.jni.Json;
import com.limelight.nvstream.jni.NativeApiBridge;

import java.util.concurrent.atomic.AtomicBoolean;

/** The Rust client (libnightjar_core.so) behind {@link NativeApiTransport}. */
public final class JniNativeApiTransport implements NativeApiTransport {
    private static final class JniDvrDownloadHandle implements DvrDownloadHandle {
        final long transferId;
        private final AtomicBoolean cancelled = new AtomicBoolean();

        JniDvrDownloadHandle(long transferId) {
            this.transferId = transferId;
        }

        @Override
        public void cancel() {
            if (cancelled.compareAndSet(false, true) && transferId > 0L && NativeApiBridge.isAvailable()) {
                try {
                    NativeApiBridge.dvrDownloadCancel(transferId);
                } catch (UnsatisfiedLinkError ignored) {
                }
            }
        }

        @Override
        public boolean isCancelled() {
            return cancelled.get();
        }
    }

    @Override
    public String request(HostEndpoint host, String op, String argument) throws NativeApiException {
        if (!NativeApiBridge.isAvailable()) {
            throw new NativeApiException(NativeApiException.Kind.UNAVAILABLE, "The Rust library is not loaded");
        }
        String reply;
        try {
            reply = NativeApiBridge.request(op, host.address, host.httpPort, host.httpsPort,
                    host.serverCertificatePem, host.uniqueId, host.clientCertificateDer,
                    host.clientPrivateKeyPkcs8, argument == null ? "" : argument);
        } catch (UnsatisfiedLinkError e) {
            LimeLog.warning("Native API unavailable: " + e.getMessage());
            throw new NativeApiException(NativeApiException.Kind.UNAVAILABLE, "The Rust library lacks the native API");
        }
        if (reply == null) {
            throw new NativeApiException(NativeApiException.Kind.MALFORMED, "No answer from the native client");
        }
        return reply;
    }

    @Override
    public String workstationAgentStatus(HostEndpoint host) throws NativeApiException {
        if (!NativeApiBridge.isAvailable()) {
            throw new NativeApiException(NativeApiException.Kind.UNAVAILABLE, "The Rust library is not loaded");
        }
        String reply;
        try {
            reply = NativeApiBridge.workstationAgentStatus(host.address, host.httpPort, host.httpsPort,
                    host.serverCertificatePem, host.uniqueId, host.clientCertificateDer,
                    host.clientPrivateKeyPkcs8);
        } catch (UnsatisfiedLinkError e) {
            LimeLog.warning("Native workstation agent status bridge unavailable: " + e.getMessage());
            return NativeApiTransport.super.workstationAgentStatus(host);
        }
        if (reply == null) {
            throw new NativeApiException(NativeApiException.Kind.MALFORMED, "No answer from the native client");
        }
        return reply;
    }

    @Override
    public String workstationAgentAction(HostEndpoint host, String action) throws NativeApiException {
        if (!NativeApiBridge.isAvailable()) {
            throw new NativeApiException(NativeApiException.Kind.UNAVAILABLE, "The Rust library is not loaded");
        }
        String reply;
        try {
            reply = NativeApiBridge.workstationAgentAction(host.address, host.httpPort, host.httpsPort,
                    host.serverCertificatePem, host.uniqueId, host.clientCertificateDer,
                    host.clientPrivateKeyPkcs8, action == null ? "" : action);
        } catch (UnsatisfiedLinkError e) {
            LimeLog.warning("Native workstation agent action bridge unavailable: " + e.getMessage());
            return NativeApiTransport.super.workstationAgentAction(host, action);
        }
        if (reply == null) {
            throw new NativeApiException(NativeApiException.Kind.MALFORMED, "No answer from the native client");
        }
        return reply;
    }

    @Override
    public String workstationAgentAction(HostEndpoint host, String action, String requestId)
            throws NativeApiException {
        if (requestId == null || requestId.trim().isEmpty()) {
            return workstationAgentAction(host, action);
        }
        String payload;
        try {
            payload = Json.obj()
                    .put("action", action == null ? "" : action)
                    .put("request_id", requestId.trim())
                    .toString();
        } catch (Json.SyntaxException e) {
            throw new NativeApiException(NativeApiException.Kind.INVALID_ARGUMENT,
                    "workstation agent: " + e.getMessage());
        }
        if (!NativeApiBridge.isAvailable()) {
            throw new NativeApiException(NativeApiException.Kind.UNAVAILABLE, "The Rust library is not loaded");
        }
        String reply;
        try {
            reply = NativeApiBridge.workstationAgentAction(host.address, host.httpPort, host.httpsPort,
                    host.serverCertificatePem, host.uniqueId, host.clientCertificateDer,
                    host.clientPrivateKeyPkcs8, payload);
        } catch (UnsatisfiedLinkError e) {
            LimeLog.warning("Native workstation agent action bridge unavailable: " + e.getMessage());
            return NativeApiTransport.super.workstationAgentAction(host, action, requestId);
        }
        if (reply == null) {
            throw new NativeApiException(NativeApiException.Kind.MALFORMED, "No answer from the native client");
        }
        return reply;
    }

    private static final class JniWorkstationSessionHandle implements WorkstationSessionHandle {
        final long requestId;
        private final AtomicBoolean cancelled = new AtomicBoolean();

        JniWorkstationSessionHandle(long requestId) {
            this.requestId = requestId;
        }

        @Override
        public void cancel() {
            if (cancelled.compareAndSet(false, true) && requestId > 0L && NativeApiBridge.isAvailable()) {
                try {
                    NativeApiBridge.workstationSessionCancel(requestId);
                } catch (UnsatisfiedLinkError ignored) {
                }
            }
        }

        @Override
        public boolean isCancelled() {
            return cancelled.get();
        }
    }

    @Override
    public WorkstationSessionHandle createWorkstationSessionHandle() {
        if (!NativeApiBridge.isAvailable()) {
            return new JniWorkstationSessionHandle(-1L);
        }
        try {
            return new JniWorkstationSessionHandle(NativeApiBridge.workstationSessionCreate());
        } catch (UnsatisfiedLinkError e) {
            LimeLog.warning("Native workstation session handle unavailable: " + e.getMessage());
            return new JniWorkstationSessionHandle(-1L);
        }
    }

    @Override
    public String workstationSession(HostEndpoint host, String payload,
                                     WorkstationSessionHandle handle) throws NativeApiException {
        if (!NativeApiBridge.isAvailable()) {
            throw new NativeApiException(NativeApiException.Kind.UNAVAILABLE, "The Rust library is not loaded");
        }
        if (handle != null && handle.isCancelled()) {
            throw new NativeApiException(NativeApiException.Kind.CANCELLED, "Cancelled");
        }
        long requestId = handle instanceof JniWorkstationSessionHandle
                ? ((JniWorkstationSessionHandle) handle).requestId
                : -1L;
        if (requestId <= 0L) {
            try {
                requestId = NativeApiBridge.workstationSessionCreate();
            } catch (UnsatisfiedLinkError e) {
                return NativeApiTransport.super.workstationSession(host, payload, handle);
            }
        }
        String reply;
        try {
            reply = NativeApiBridge.workstationSessionRun(requestId, host.address, host.httpPort,
                    host.httpsPort, host.serverCertificatePem, host.uniqueId,
                    host.clientCertificateDer, host.clientPrivateKeyPkcs8,
                    payload == null ? "" : payload);
        } catch (UnsatisfiedLinkError e) {
            LimeLog.warning("Native cancellable workstation session unavailable: " + e.getMessage());
            return NativeApiTransport.super.workstationSession(host, payload, handle);
        }
        if (reply == null) {
            throw new NativeApiException(NativeApiException.Kind.MALFORMED, "No answer from the native client");
        }
        return reply;
    }

    @Override
    public DvrDownloadHandle createDvrDownloadHandle() {
        if (!NativeApiBridge.isAvailable()) {
            return new JniDvrDownloadHandle(-1L);
        }
        try {
            return new JniDvrDownloadHandle(NativeApiBridge.dvrDownloadCreate());
        } catch (UnsatisfiedLinkError e) {
            LimeLog.warning("Native DVR download handle unavailable: " + e.getMessage());
            return new JniDvrDownloadHandle(-1L);
        }
    }

    @Override
    public String downloadDvrClip(HostEndpoint host, String clipId, String destPath,
                                  DvrDownloadHandle handle,
                                  DvrDownloadProgress progress) throws NativeApiException {
        if (!NativeApiBridge.isAvailable()) {
            throw new NativeApiException(NativeApiException.Kind.UNAVAILABLE, "The Rust library is not loaded");
        }
        if (handle != null && handle.isCancelled()) {
            throw new NativeApiException(NativeApiException.Kind.CANCELLED, "Download cancelled");
        }
        long transferId = handle instanceof JniDvrDownloadHandle
                ? ((JniDvrDownloadHandle) handle).transferId
                : -1L;
        if (transferId <= 0L) {
            try {
                transferId = NativeApiBridge.dvrDownloadCreate();
            } catch (UnsatisfiedLinkError e) {
                return NativeApiTransport.super.downloadDvrClip(host, clipId, destPath, handle, progress);
            }
        }
        NativeApiBridge.DvrProgressListener jniListener = progress == null
                ? null
                : progress::onProgress;
        String reply;
        try {
            reply = NativeApiBridge.dvrDownloadRun(transferId, host.address, host.httpPort, host.httpsPort,
                    host.serverCertificatePem, host.uniqueId, host.clientCertificateDer,
                    host.clientPrivateKeyPkcs8, clipId, destPath, jniListener);
        } catch (UnsatisfiedLinkError e) {
            LimeLog.warning("Native DVR streaming download unavailable: " + e.getMessage());
            return NativeApiTransport.super.downloadDvrClip(host, clipId, destPath, handle, progress);
        }
        if (reply == null) {
            throw new NativeApiException(NativeApiException.Kind.MALFORMED, "No answer from the native client");
        }
        return reply;
    }
}
