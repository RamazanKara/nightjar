package com.limelight.nvstream.jni;

/**
 * The Rubylight native API (protocol/android, native_api.rs) over HTTPS from the Rust client.
 * Every call blocks on the network, so callers keep it off the UI thread. It never throws for
 * a failed request: the answer is always a JSON envelope, {"ok": ...} or {"error": {...}}.
 */
public final class NativeApiBridge {
    private NativeApiBridge() {}

    /** Whether libnightjar_core.so is loaded; false on a device or build without the Rust library. */
    public static boolean isAvailable() {
        return NightjarJni.isAvailable();
    }

    /** Marks every later request of this process as the second screen's (Dual screen mode; rlSecondScreen=1). */
    public static void setSecondScreen(boolean secondScreen) {
        NightjarJni.ensureLoaded();
        NightjarJni.nativeApiSetSecondScreen(secondScreen);
    }

    /**
     * @param op capabilities, library, session, session_action, radeon, radeon_write or radeon_restore
     * @param httpsPort 0 to let the client ask the host's serverinfo
     * @param serverCertificatePem the pinned certificate of the paired host
     * @param clientCertificateDer the client certificate, DER
     * @param clientPrivateKeyPkcs8 the client key, PKCS#8 DER
     * @param argument the session action (disconnect, end, close_game) or the radeon_write JSON; "" otherwise
     */
    public static String request(String op, String address, int httpPort, int httpsPort,
                                 String serverCertificatePem, String uniqueId,
                                 byte[] clientCertificateDer, byte[] clientPrivateKeyPkcs8,
                                 String argument) {
        NightjarJni.ensureLoaded();
        return NightjarJni.nativeApiRequest(op, address, httpPort, httpsPort,
                serverCertificatePem, uniqueId, clientCertificateDer, clientPrivateKeyPkcs8, argument);
    }

    /** Reads host AI agent HUD status ({@code GET /api/native/v1/workstation/agent}). */
    public static String workstationAgentStatus(String address, int httpPort, int httpsPort,
                                                String serverCertificatePem, String uniqueId,
                                                byte[] clientCertificateDer, byte[] clientPrivateKeyPkcs8) {
        NightjarJni.ensureLoaded();
        return NightjarJni.nativeApiWorkstationAgentStatus(address, httpPort, httpsPort,
                serverCertificatePem, uniqueId, clientCertificateDer, clientPrivateKeyPkcs8);
    }

    /** Executes one host AI agent control action ({@code POST /api/native/v1/workstation/agent}). */
    public static String workstationAgentAction(String address, int httpPort, int httpsPort,
                                                String serverCertificatePem, String uniqueId,
                                                byte[] clientCertificateDer, byte[] clientPrivateKeyPkcs8,
                                                String action) {
        NightjarJni.ensureLoaded();
        return NightjarJni.nativeApiWorkstationAgentAction(address, httpPort, httpsPort,
                serverCertificatePem, uniqueId, clientCertificateDer, clientPrivateKeyPkcs8, action);
    }

    /** Allocates a per-call cancellation slot for {@link #workstationSessionRun}. */
    public static long workstationSessionCreate() {
        NightjarJni.ensureLoaded();
        return NightjarJni.workstationSessionCreate();
    }

    /** Aborts one pending or in-flight {@code workstation.session} request immediately. */
    public static boolean workstationSessionCancel(long requestId) {
        NightjarJni.ensureLoaded();
        return NightjarJni.workstationSessionCancel(requestId);
    }

    /** Runs one cancellable {@code POST /workstation/session} on an unpooled client. */
    public static String workstationSessionRun(long requestId, String address, int httpPort, int httpsPort,
                                               String serverCertificatePem, String uniqueId,
                                               byte[] clientCertificateDer, byte[] clientPrivateKeyPkcs8,
                                               String argument) {
        NightjarJni.ensureLoaded();
        return NightjarJni.workstationSessionRun(requestId, address, httpPort, httpsPort,
                serverCertificatePem, uniqueId, clientCertificateDer, clientPrivateKeyPkcs8, argument);
    }

    /** Receives throttled byte progress callbacks during {@link #dvrDownloadRun}. */
    public interface DvrProgressListener {
        void onProgress(long doneBytes, long totalBytes);
    }

    /** Allocates a per-transfer cancellation slot for one DVR clip download. */
    public static long dvrDownloadCreate() {
        NightjarJni.ensureLoaded();
        return NightjarJni.dvrDownloadCreate();
    }

    /** Cancels one pending or in-flight DVR clip download by transfer id. */
    public static boolean dvrDownloadCancel(long transferId) {
        NightjarJni.ensureLoaded();
        return NightjarJni.dvrDownloadCancel(transferId);
    }

    /** Streams a DVR clip to {@code destPath} with throttled progress and per-transfer cancel. */
    public static String dvrDownloadRun(long transferId, String address, int httpPort, int httpsPort,
                                        String serverCertificatePem, String uniqueId,
                                        byte[] clientCertificateDer, byte[] clientPrivateKeyPkcs8,
                                        String clipId, String destPath, DvrProgressListener listener) {
        NightjarJni.ensureLoaded();
        return NightjarJni.dvrDownloadRun(transferId, address, httpPort, httpsPort,
                serverCertificatePem, uniqueId, clientCertificateDer, clientPrivateKeyPkcs8,
                clipId, destPath, listener);
    }
}
