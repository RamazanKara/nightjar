/** Offline tests for the JNI Work session bridge JSON, workspace handle and teardown paths. */
package com.limelight.workstation;

import static org.junit.Assert.assertArrayEquals;
import static org.junit.Assert.assertEquals;
import static org.junit.Assert.assertFalse;
import static org.junit.Assert.assertNotNull;
import static org.junit.Assert.assertNull;
import static org.junit.Assert.assertTrue;

import android.view.MotionEvent;
import com.limelight.LimeLog;
import com.limelight.nativeapi.HostEndpoint;
import com.limelight.nativeapi.NativeWorkstation;
import com.limelight.nvstream.jni.Json;

import org.junit.Test;

import java.lang.reflect.Constructor;
import java.util.ArrayList;
import java.util.Arrays;
import java.util.List;

/** Exercises the bridge without loading {@code nightjar_core} through a recording native fake. */
public class JniWorkSessionBridgeTest {
    private static final String TOKEN = "secret-attachment-token-do-not-leak";
    private static final String HOST_PEM =
            "-----BEGIN CERTIFICATE-----\nAAAA\n-----END CERTIFICATE-----\n";
    private static final byte[] CLIENT_CERT = {1, 2, 3};
    private static final byte[] CLIENT_KEY = {9, 8, 7, 6};
    private static final String SNAPSHOT_WITH_SURFACES = "{"
            + "\"phase\":\"attached\",\"role\":\"control\",\"generation\":5,\"revision\":3,"
            + "\"workspace_handle\":22,\"focused\":{\"window\":7,\"incarnation\":9},"
            + "\"held_input_count\":0,\"channels_live\":true,\"active_transfers\":0,"
            + "\"surfaces\":["
            + "{\"window\":7,\"incarnation\":9,\"kind\":\"application\",\"parent\":null,"
            + "\"modal\":false,\"x\":0,\"y\":0,\"width\":1280,\"height\":720,"
            + "\"scale_pct\":100,\"focused\":true},"
            + "{\"window\":8,\"incarnation\":10,\"kind\":\"monitor\",\"parent\":null,"
            + "\"modal\":false,\"x\":0,\"y\":0,\"width\":1920,\"height\":1080,"
            + "\"scale_pct\":100,\"focused\":false}]}";

    private static class RecordingNative implements JniWorkSessionBridge.NativeBridge {
        final List<String> calls = new ArrayList<>();
        String openReply = "{\"ok\":{\"handle\":11,\"workspace_handle\":22,\"generation\":5,"
                + "\"role\":\"control\",\"phase\":\"attached\"}}";
        String closeReply = "{\"ok\":{\"closed\":true,\"released_count\":1,\"phase\":\"detached\"}}";
        String surfacesReply = "{\"ok\":{\"phase\":\"attached\",\"role\":\"control\","
                + "\"generation\":5,\"revision\":0,\"workspace_handle\":22,\"focused\":null,"
                + "\"held_input_count\":0,\"channels_live\":true,\"active_transfers\":0,"
                + "\"surfaces\":[]}}";
        String pollReply = "{\"ok\":{\"event\":\"none\",\"service\":null,"
                + "\"phase\":\"attached\",\"workspace_handle\":22}}";
        boolean keyReply = true;
        boolean pointerReply = true;
        String releaseReply = "{\"ok\":{\"released_count\":2,\"held_input_count\":0}}";
        String applyReply;
        String focusReply;
        String controlReply;
        int drainVideoStatus = JniWorkSessionBridge.VIDEO_DRAIN_EMPTY;
        long[] drainVideoMeta;
        long drainAudioReply = 0L;
        String pollClipboardReply = "{\"ok\":null}";
        String copyClipboardReply = "{\"ok\":{\"phase\":\"attached\",\"surfaces\":[]}}";
        String noteLocalClipboardChangeReply = "{\"ok\":7}";
        String pollWebAuthnReply = "{\"ok\":null}";
        String respondWebAuthnReply = "{\"ok\":true}";
        String cancelWebAuthnReply = "{\"ok\":true}";
        long pollWebAuthnHandle;
        int pollWebAuthnCount;
        long respondWebAuthnHandle;
        int respondWebAuthnCount;
        byte[] respondedCeremonyId;
        byte[] respondedCbor;
        long cancelWebAuthnHandle;
        int cancelWebAuthnCount;
        byte[] cancelledCeremonyId;
        byte[] drainVideoPayload = "frame".getBytes(java.nio.charset.StandardCharsets.UTF_8);
        short[] drainAudioPayload = {1, 2, 3, 4};
        Runnable onDrainAudio;
        byte[] drainedVideo;
        long[] drainedVideoMeta;
        short[] drainedAudio;
        String copiedText;
        int drainVideoCount;
        int drainAudioCount;
        long pollClipboardHandle;
        int pollClipboardCount;
        int copyClipboardCount;
        long noteLocalClipboardChangeHandle;
        int noteLocalClipboardChangeCount;

        Object[] open;
        String openBinding;
        String reconnectBinding;
        long suspendHandle;
        int suspendCount;
        String suspendReply = "{\"ok\":{\"phase\":\"detached\",\"surfaces\":[]}}";
        long applyPresentationHandle;
        String applyPresentationToken;
        long applyPresentationGeneration;
        String applyPresentationRole;
        String applyPresentationScope;
        String applyPresentationBinding;
        int applyPresentationCount;
        String applyPresentationReply =
                "{\"ok\":{\"generation\":5,\"role\":\"control\",\"phase\":\"attached\"}}";
        long closeHandle;
        String closeReason;
        int closeCount;
        long surfacesHandle;
        long pollHandle;
        long keyHandle;
        int keyCode;
        boolean keyDown;
        long pointerHandle;
        long pointerWindow;
        long pointerIncarnation;
        int pointerViewWidth;
        int pointerViewHeight;
        float pointerX;
        float pointerY;
        int pointerAction;
        int pointerButton;
        int pointerCount;
        long releaseHandle;
        String controlJson;

        @Override
        public String open(String address, int httpPort, int httpsPort, int workPort,
                           String serverCertificatePem, String uniqueId,
                           byte[] clientCertificateDer, byte[] clientPrivateKeyPkcs8,
                           String attachmentToken, long generation, String role, String scope,
                           boolean workspacesOffered) {
            calls.add("open");
            open = new Object[]{address, httpPort, httpsPort, workPort, serverCertificatePem,
                    uniqueId, clientCertificateDer, clientPrivateKeyPkcs8, attachmentToken,
                    generation, role, scope, workspacesOffered};
            return openReply;
        }

        @Override
        public String openWithBinding(String address, int httpPort, int httpsPort, int workPort,
                                      String serverCertificatePem, String uniqueId,
                                      byte[] clientCertificateDer,
                                      byte[] clientPrivateKeyPkcs8,
                                      String attachmentToken, long generation, String role,
                                      String scope, boolean workspacesOffered,
                                      String resumeBinding) {
            String reply = open(address, httpPort, httpsPort, workPort, serverCertificatePem,
                    uniqueId, clientCertificateDer, clientPrivateKeyPkcs8, attachmentToken,
                    generation, role, scope, workspacesOffered);
            openBinding = resumeBinding;
            return reply;
        }

        @Override
        public String close(long handle, String reason) {
            calls.add("close");
            closeCount++;
            closeHandle = handle;
            closeReason = reason;
            return closeReply;
        }

        @Override
        public String surfaces(long handle) {
            calls.add("surfaces");
            surfacesHandle = handle;
            return surfacesReply;
        }

        @Override
        public String applySnapshot(long handle, String snapshotJson) {
            calls.add("applySnapshot");
            return applyReply;
        }

        @Override
        public String focusSurface(long handle, long windowId, long incarnation) {
            calls.add("focusSurface");
            return focusReply;
        }

        @Override
        public boolean sendKey(long handle, int hidCode, boolean down) {
            calls.add("sendKey");
            keyHandle = handle;
            keyCode = hidCode;
            keyDown = down;
            return keyReply;
        }

        @Override
        public boolean sendPointer(long handle, long windowId, long incarnation, int viewWidth,
                                   int viewHeight, float x, float y, int actionCode, int button) {
            calls.add("sendPointer");
            pointerCount++;
            pointerHandle = handle;
            pointerWindow = windowId;
            pointerIncarnation = incarnation;
            pointerViewWidth = viewWidth;
            pointerViewHeight = viewHeight;
            pointerX = x;
            pointerY = y;
            pointerAction = actionCode;
            pointerButton = button;
            return pointerReply;
        }

        @Override
        public String releaseInput(long handle) {
            calls.add("releaseInput");
            releaseHandle = handle;
            return releaseReply;
        }

        @Override
        public String poll(long handle) {
            calls.add("poll");
            pollHandle = handle;
            return pollReply;
        }

        @Override
        public String controlChannel(long handle, String opJson) {
            calls.add("controlChannel");
            controlJson = opJson;
            return controlReply;
        }

        @Override
        public int drainVideoFrame(long handle, byte[] out, long[] metaOut) {
            calls.add("drainVideoFrame");
            drainVideoCount++;
            drainedVideo = out;
            drainedVideoMeta = metaOut;
            if (drainVideoStatus == JniWorkSessionBridge.VIDEO_DRAIN_EMPTY) {
                return JniWorkSessionBridge.VIDEO_DRAIN_EMPTY;
            }
            if (drainVideoStatus == JniWorkSessionBridge.VIDEO_DRAIN_ERROR) {
                return JniWorkSessionBridge.VIDEO_DRAIN_ERROR;
            }
            if (drainVideoMeta != null && metaOut != null
                    && metaOut.length >= JniWorkSessionBridge.VIDEO_META_LEN) {
                System.arraycopy(drainVideoMeta, 0, metaOut, 0,
                        JniWorkSessionBridge.VIDEO_META_LEN);
            }
            int required = drainVideoMeta != null
                    ? (int) drainVideoMeta[JniWorkSessionBridge.VIDEO_META_LENGTH]
                    : (drainVideoPayload == null ? 0 : drainVideoPayload.length);
            if (drainVideoStatus == JniWorkSessionBridge.VIDEO_DRAIN_NEED_BUFFER
                    || out == null || out.length < required) {
                return JniWorkSessionBridge.VIDEO_DRAIN_NEED_BUFFER;
            }
            if (drainVideoPayload != null && out.length >= drainVideoPayload.length) {
                System.arraycopy(drainVideoPayload, 0, out, 0, drainVideoPayload.length);
            }
            return JniWorkSessionBridge.VIDEO_DRAIN_OK;
        }

        @Override
        public long drainAudioBlock(long handle, short[] out) {
            calls.add("drainAudioBlock");
            drainAudioCount++;
            drainedAudio = out;
            if (drainAudioReply > 0L && drainedAudio != null
                    && drainAudioPayload != null && drainedAudio.length >= drainAudioPayload.length) {
                System.arraycopy(drainAudioPayload, 0, drainedAudio, 0,
                        drainAudioPayload.length);
            }
            if (onDrainAudio != null) onDrainAudio.run();
            return drainAudioReply;
        }

        @Override
        public String pollClipboard(long handle) {
            calls.add("pollClipboard");
            pollClipboardCount++;
            pollClipboardHandle = handle;
            return pollClipboardReply;
        }

        @Override
        public String copyClipboardText(long handle, String text) {
            calls.add("copyClipboardText");
            copyClipboardCount++;
            copiedText = text;
            return copyClipboardReply;
        }

        @Override
        public String noteLocalClipboardChange(long handle) {
            calls.add("noteLocalClipboardChange");
            noteLocalClipboardChangeCount++;
            noteLocalClipboardChangeHandle = handle;
            return noteLocalClipboardChangeReply;
        }

        @Override
        public String pollWebAuthn(long handle) {
            calls.add("pollWebAuthn");
            pollWebAuthnCount++;
            pollWebAuthnHandle = handle;
            return pollWebAuthnReply;
        }

        @Override
        public String respondWebAuthn(long handle, byte[] ceremonyId, byte[] cborResponse) {
            calls.add("respondWebAuthn");
            respondWebAuthnCount++;
            respondWebAuthnHandle = handle;
            respondedCeremonyId = ceremonyId == null ? null : ceremonyId.clone();
            respondedCbor = cborResponse == null ? null : cborResponse.clone();
            return respondWebAuthnReply;
        }

        @Override
        public String cancelWebAuthn(long handle, byte[] ceremonyId) {
            calls.add("cancelWebAuthn");
            cancelWebAuthnCount++;
            cancelWebAuthnHandle = handle;
            cancelledCeremonyId = ceremonyId == null ? null : ceremonyId.clone();
            return cancelWebAuthnReply;
        }

        String capabilitiesReply = "{\"ok\":{\"phase\":\"attached\",\"surfaces\":[]}}";
        boolean wheelReply = true;
        boolean penReply = true;
        String releasePenReply = "{\"ok\":true}";
        String clipboardImagePeekReply = "{\"ok\":null}";
        String clipboardImageDrainReply = "{\"ok\":null}";
        String copyClipboardImageReply = "{\"ok\":{\"phase\":\"attached\",\"surfaces\":[]}}";
        byte[] clipboardImagePayload;
        String microphoneReply = "{\"ok\":true}";
        String beginDirectReply = "{\"ok\":{\"phase\":\"attached\",\"surfaces\":[]}}";
        String resumeReply = "{\"ok\":{\"phase\":\"attached\",\"surfaces\":[]}}";
        String cancelFileReply = "{\"ok\":{\"phase\":\"attached\",\"surfaces\":[]}}";
        String pollFileEventReply = "{\"ok\":null}";
        int takeDownloadFdReply = 42;
        String reconnectReply;
        boolean[] capabilityArgs;
        int capabilityCount;
        long wheelHandle;
        long wheelWindow, wheelIncarnation;
        int wheelX, wheelY, wheelDx, wheelDy;
        int wheelCount;
        long penHandle;
        long penWindow, penIncarnation;
        int penX, penY, penPressure, penTiltX, penTiltY, penButtons, penFlags;
        int penCount;
        long takeDownloadFdHandle, takeDownloadFdId;
        long releasePenHandle;
        long clipboardImageHandle;
        int clipboardImageWidth, clipboardImageHeight;
        byte[] copiedClipboardImage;
        byte[] drainedClipboardImage;
        long microphoneHandle;
        short[] microphoneBlock;
        long directFileHandle;
        long directFileId;
        String directFileDirection;
        long directFileShare, directFileSource, directFileVersion, directFileDestination;
        long directFileSize, directFilePolicy;
        String directFileSha, directFilePath, directFileName;
        long prepareClipboardHandle, prepareClipboardId, prepareClipboardShare;
        long prepareClipboardSource, prepareClipboardVersion, prepareClipboardDestination;
        long prepareClipboardSize;
        String prepareClipboardSha, prepareClipboardPath, prepareClipboardName;
        String prepareClipboardReply = "{\"ok\":{\"phase\":\"attached\",\"surfaces\":[]}}";
        long resumeFileHandle, resumeFileId;
        long cancelFileHandle, cancelFileId;
        long pollFileEventHandle;
        long reconnectHandle;
        int reconnectPort;
        String reconnectToken;
        long reconnectGeneration;
        String reconnectRole, reconnectScope;
        int reconnectCount;

        @Override
        public String setCapabilities(long handle, boolean securityKey, boolean wheelInput,
                                      boolean penInput, boolean clipboardImage,
                                      boolean filesDownload, boolean fileCancel, boolean multiApp,
                                      boolean microphone, boolean desktopPresentation,
                                      boolean windowEnd, boolean tabletGranted) {
            calls.add("setCapabilities");
            capabilityCount++;
            capabilityArgs = new boolean[]{securityKey, wheelInput, penInput, clipboardImage,
                    filesDownload, fileCancel, multiApp, microphone, desktopPresentation,
                    windowEnd, tabletGranted};
            return capabilitiesReply;
        }

        @Override
        public boolean sendWheel(long handle, long windowId, long incarnation,
                                 int x, int y, int dx, int dy) {
            calls.add("sendWheel");
            wheelCount++;
            wheelHandle = handle;
            wheelWindow = windowId;
            wheelIncarnation = incarnation;
            wheelX = x;
            wheelY = y;
            wheelDx = dx;
            wheelDy = dy;
            return wheelReply;
        }

        @Override
        public boolean sendPen(long handle, long windowId, long incarnation,
                               int x, int y, int pressure, int tiltX, int tiltY,
                               int buttons, int flags) {
            calls.add("sendPen");
            penCount++;
            penHandle = handle;
            penWindow = windowId;
            penIncarnation = incarnation;
            penX = x;
            penY = y;
            penPressure = pressure;
            penTiltX = tiltX;
            penTiltY = tiltY;
            penButtons = buttons;
            penFlags = flags;
            return penReply;
        }

        @Override
        public String releasePen(long handle) {
            calls.add("releasePen");
            releasePenHandle = handle;
            return releasePenReply;
        }

        @Override
        public String copyClipboardImage(long handle, int width, int height, byte[] rgba) {
            calls.add("copyClipboardImage");
            clipboardImageHandle = handle;
            clipboardImageWidth = width;
            clipboardImageHeight = height;
            copiedClipboardImage = rgba == null ? null : rgba.clone();
            return copyClipboardImageReply;
        }

        @Override
        public String pollClipboardImage(long handle) {
            calls.add("pollClipboardImage");
            clipboardImageHandle = handle;
            return clipboardImagePeekReply;
        }

        @Override
        public String drainClipboardImage(long handle, byte[] out) {
            calls.add("drainClipboardImage");
            drainedClipboardImage = out;
            if (out != null && clipboardImagePayload != null
                    && out.length >= clipboardImagePayload.length) {
                System.arraycopy(clipboardImagePayload, 0, out, 0, clipboardImagePayload.length);
            }
            return clipboardImageDrainReply;
        }

        @Override
        public String sendMicrophonePcm(long handle, short[] pcm, int samples) {
            calls.add("sendMicrophonePcm");
            microphoneHandle = handle;
            microphoneBlock = pcm == null ? null : pcm.clone();
            return microphoneReply;
        }

        @Override
        public String beginDirectFile(long handle, long transferId, String direction,
                                      long share, long source, long version, long destination,
                                      long size, String sha256, long policyRevision,
                                      String stagingPath, String name) {
            calls.add("beginDirectFile");
            directFileHandle = handle;
            directFileId = transferId;
            directFileDirection = direction;
            directFileShare = share;
            directFileSource = source;
            directFileVersion = version;
            directFileDestination = destination;
            directFileSize = size;
            directFileSha = sha256;
            directFilePolicy = policyRevision;
            directFilePath = stagingPath;
            directFileName = name;
            return beginDirectReply;
        }

        @Override
        public String prepareClipboardUpload(long handle, long transferId, long share,
                                             long source, long version, long destination,
                                             long size, String sha256, String stagingPath,
                                             String name) {
            calls.add("prepareClipboardUpload");
            prepareClipboardHandle = handle;
            prepareClipboardId = transferId;
            prepareClipboardShare = share;
            prepareClipboardSource = source;
            prepareClipboardVersion = version;
            prepareClipboardDestination = destination;
            prepareClipboardSize = size;
            prepareClipboardSha = sha256;
            prepareClipboardPath = stagingPath;
            prepareClipboardName = name;
            return prepareClipboardReply;
        }

        @Override
        public String beginResumeFile(long handle, long transferId) {
            calls.add("beginResumeFile");
            resumeFileHandle = handle;
            resumeFileId = transferId;
            return resumeReply;
        }

        @Override
        public String cancelFile(long handle, long transferId) {
            calls.add("cancelFile");
            cancelFileHandle = handle;
            cancelFileId = transferId;
            return cancelFileReply;
        }

        @Override
        public String pollFileEvent(long handle) {
            calls.add("pollFileEvent");
            pollFileEventHandle = handle;
            return pollFileEventReply;
        }

        @Override
        public int takeDownloadFd(long handle, long transferId) {
            calls.add("takeDownloadFd");
            takeDownloadFdHandle = handle;
            takeDownloadFdId = transferId;
            return takeDownloadFdReply;
        }

        @Override
        public String reconnect(long handle, int workPort, String attachmentToken,
                                long generation, String role, String scope) {
            calls.add("reconnect");
            reconnectCount++;
            reconnectHandle = handle;
            reconnectPort = workPort;
            reconnectToken = attachmentToken;
            reconnectGeneration = generation;
            reconnectRole = role;
            reconnectScope = scope;
            return reconnectReply;
        }

        @Override
        public String reconnectWithBinding(long handle, int workPort, String attachmentToken,
                                           long generation, String role, String scope,
                                           String resumeBinding) {
            String reply = reconnect(handle, workPort, attachmentToken, generation, role, scope);
            reconnectBinding = resumeBinding;
            return reply;
        }

        @Override
        public String applyPresentationSwitch(long handle, String attachmentToken,
                                              long generation, String role, String scope,
                                              String resumeBinding) {
            calls.add("applyPresentationSwitch");
            applyPresentationCount++;
            applyPresentationHandle = handle;
            applyPresentationToken = attachmentToken;
            applyPresentationGeneration = generation;
            applyPresentationRole = role;
            applyPresentationScope = scope;
            applyPresentationBinding = resumeBinding;
            return applyPresentationReply;
        }

        @Override
        public String suspend(long handle) {
            calls.add("suspend");
            suspendCount++;
            suspendHandle = handle;
            return suspendReply;
        }
    }

    private static HostEndpoint endpoint() {
        return new HostEndpoint("host-uuid", "192.168.1.2", 47989, 47984, HOST_PEM,
                "unique-id", CLIENT_CERT, CLIENT_KEY);
    }

    private static NativeWorkstation.AttachmentTicket ticket(String token, String alpn, int port)
            throws Exception {
        Constructor<NativeWorkstation.AttachmentTicket> ctor =
                NativeWorkstation.AttachmentTicket.class.getDeclaredConstructor(Json.Obj.class);
        ctor.setAccessible(true);
        Json.Obj json = Json.obj()
                .put("attachment_token", token)
                .put("generation", 5L)
                .put("role", "control")
                .put("scope", "42")
                .put("work_alpn", alpn)
                .put("work_port", port);
        return ctor.newInstance(json);
    }

    private static NativeWorkstation.AttachmentTicket ticket() throws Exception {
        return ticket(TOKEN, NativeWorkstation.WORK_ALPN, 47999);
    }

    private static NativeWorkstation.AttachmentTicket boundTicket(String token, long generation,
                                                                  String binding) throws Exception {
        Constructor<NativeWorkstation.AttachmentTicket> ctor =
                NativeWorkstation.AttachmentTicket.class.getDeclaredConstructor(Json.Obj.class);
        ctor.setAccessible(true);
        Json.Obj json = Json.obj()
                .put("attachment_token", token)
                .put("generation", generation)
                .put("role", "control")
                .put("scope", "42")
                .put("resume_binding", binding)
                .put("work_alpn", NativeWorkstation.WORK_ALPN)
                .put("work_port", 47999);
        return ctor.newInstance(json);
    }

    @Test public void webAuthnPollParsesRequestAndCancelAndForwardsResponseAndCancel()
            throws Exception {
        RecordingNative nativeBridge = new RecordingNative();
        JniWorkSessionBridge bridge = new JniWorkSessionBridge(endpoint(), true, nativeBridge);
        assertTrue(bridge.attach(ticket(), new byte[0]));
        byte[] ceremony = new byte[16];
        for (int i = 0; i < ceremony.length; i++) ceremony[i] = (byte) (0x60 + i);
        byte[] cbor = new byte[]{0x02, (byte) 0xa1, 0x01, 0x02};
        String idB64 = java.util.Base64.getEncoder().encodeToString(ceremony);
        String cborB64 = java.util.Base64.getEncoder().encodeToString(cbor);

        assertNull(bridge.pollWebAuthn());
        nativeBridge.pollWebAuthnReply = "{\"ok\":{\"event\":\"request\","
                + "\"ceremony_id\":\"" + idB64 + "\",\"rp_id\":\"github.com\","
                + "\"timeout_ms\":30000,\"cbor_b64\":\"" + cborB64 + "\"}}";
        WorkSessionBridge.WebAuthnMessage request = bridge.pollWebAuthn();
        assertNotNull(request);
        assertEquals(WorkSessionBridge.WebAuthnMessage.Kind.REQUEST, request.kind);
        assertEquals("github.com", request.rpId);
        assertEquals(30000, request.timeoutMs);
        assertTrue(Arrays.equals(ceremony, request.ceremonyId()));
        assertTrue(Arrays.equals(cbor, request.cbor()));
        assertEquals(11L, nativeBridge.pollWebAuthnHandle);
        assertFalse(request.toString().contains(cborB64));

        nativeBridge.pollWebAuthnReply = "{\"ok\":{\"event\":\"cancel\","
                + "\"ceremony_id\":\"" + idB64 + "\",\"reason\":\"timeout\"}}";
        WorkSessionBridge.WebAuthnMessage cancel = bridge.pollWebAuthn();
        assertNotNull(cancel);
        assertEquals(WorkSessionBridge.WebAuthnMessage.Kind.CANCEL, cancel.kind);
        assertEquals("timeout", cancel.reason);
        assertEquals(idB64, java.util.Base64.getEncoder().encodeToString(cancel.ceremonyId()));

        byte[] response = new byte[]{0x00, (byte) 0xa1, 0x02, 0x03};
        assertTrue(bridge.respondWebAuthn(ceremony, response));
        assertEquals(11L, nativeBridge.respondWebAuthnHandle);
        assertTrue(Arrays.equals(ceremony, nativeBridge.respondedCeremonyId));
        assertTrue(Arrays.equals(response, nativeBridge.respondedCbor));
        assertTrue(bridge.cancelWebAuthn(ceremony));
        assertEquals(11L, nativeBridge.cancelWebAuthnHandle);
        assertTrue(Arrays.equals(ceremony, nativeBridge.cancelledCeremonyId));

        nativeBridge.respondWebAuthnReply = "{\"error\":\"WebAuthn ceremony id mismatch\"}";
        assertFalse(bridge.respondWebAuthn(ceremony, response));
        nativeBridge.cancelWebAuthnReply = "{\"error\":\"stale\"}";
        assertFalse(bridge.cancelWebAuthn(ceremony));
        nativeBridge.pollWebAuthnReply = "not json";
        assertNull(bridge.pollWebAuthn());
        nativeBridge.pollWebAuthnReply = "{\"ok\":{\"event\":\"request\","
                + "\"ceremony_id\":\"bad\",\"rp_id\":\"github.com\",\"timeout_ms\":1,"
                + "\"cbor_b64\":\"" + cborB64 + "\"}}";
        assertNull(bridge.pollWebAuthn());
        bridge.detach();
        assertNull(bridge.pollWebAuthn());
    }

    @Test public void workspaceVideoTracksRegistrationEvenWhenDiscoveryOfferedTheCatalog() throws Exception {
        RecordingNative nativeBridge = new RecordingNative();
        nativeBridge.openReply = nativeBridge.openReply.replace("\"workspace_handle\":22", "\"workspace_handle\":0");
        JniWorkSessionBridge bridge = new JniWorkSessionBridge(endpoint(), true, nativeBridge);
        assertTrue(bridge.attach(ticket(), new byte[]{1}));
        assertEquals(0, bridge.workspaceHandle());
        assertFalse(bridge.usesWorkspaceVideo());
        bridge.pollTransportEvent();
        assertTrue(bridge.usesWorkspaceVideo());
        bridge.detach();
        assertFalse(bridge.usesWorkspaceVideo());
    }

    @Test public void automaticKeyframeNegotiationAlsoOccupiesTheChannel() throws Exception {
        RecordingNative nativeBridge = new RecordingNative();
        JniWorkSessionBridge bridge = new JniWorkSessionBridge(endpoint(), true, nativeBridge);
        assertTrue(bridge.attach(ticket(), new byte[]{1}));
        nativeBridge.pollReply = "{\"ok\":{\"event\":\"none\",\"negotiation_pending\":true}}";
        bridge.pollTransportEvent();
        assertTrue(bridge.isNegotiationInFlight());
        nativeBridge.pollReply = "{\"ok\":{\"event\":\"video_bound\",\"service\":\"video\",\"negotiation_pending\":false}}";
        bridge.pollTransportEvent();
        assertFalse(bridge.isNegotiationInFlight());
    }

    @Test public void nativeBusyLeavesTheSwitchFreeToRetryWithItsOwnRequest() throws Exception {
        RecordingNative nativeBridge = new RecordingNative();
        JniWorkSessionBridge bridge = new JniWorkSessionBridge(endpoint(), true, nativeBridge);
        assertTrue(bridge.attach(ticket(), new byte[]{1}));
        nativeBridge.controlReply = "{\"error\":\"negotiation_pending\"}";
        assertEquals(WorkSessionBridge.ChannelResult.BUSY, bridge.beginPresentationVideo(false, 40));
        assertFalse(bridge.isNegotiationInFlight());
        nativeBridge.controlReply = "{\"ok\":{\"pending_video\":true}}";
        assertEquals(WorkSessionBridge.ChannelResult.STARTED, bridge.beginPresentationVideo(false, 41));
        assertEquals(41, Json.parseObject(nativeBridge.controlJson).getLong("presentation_request"));
        assertTrue(bridge.isNegotiationInFlight());
        nativeBridge.pollReply = "{\"ok\":{\"event\":\"video_bound\",\"service\":\"video\","
                + "\"presentation_request\":41,\"negotiation_pending\":false}}";
        bridge.pollTransportEvent();
        assertEquals(41, bridge.lastPresentationRequest());
        assertFalse(bridge.isNegotiationInFlight());
        nativeBridge.pollReply = "{\"ok\":{\"event\":\"video_bound\",\"service\":\"video\"}}";
        bridge.pollTransportEvent();
        assertEquals(0, bridge.lastPresentationRequest());
    }

    @Test public void attachOpensWithEndpointAndTicketAndExposesWorkspaceHandle() throws Exception {
        RecordingNative nativeBridge = new RecordingNative();
        JniWorkSessionBridge bridge = new JniWorkSessionBridge(endpoint(), true, nativeBridge);
        List<Long> workspaceEvents = new ArrayList<>();
        bridge.setWorkspaceListener(workspaceEvents::add);

        assertTrue(bridge.attach(ticket(), new byte[]{1}));
        assertTrue(bridge.isConnected());
        assertEquals(11L, bridge.sessionHandle());
        assertEquals(22L, bridge.workspaceHandle());
        assertEquals(Arrays.asList(22L), workspaceEvents);

        assertNotNull(nativeBridge.open);
        assertEquals("192.168.1.2", nativeBridge.open[0]);
        assertEquals(47989, nativeBridge.open[1]);
        assertEquals(47984, nativeBridge.open[2]);
        assertEquals(47999, nativeBridge.open[3]);
        assertEquals(HOST_PEM, nativeBridge.open[4]);
        assertEquals("unique-id", nativeBridge.open[5]);
        assertEquals(CLIENT_CERT, nativeBridge.open[6]);
        assertEquals(CLIENT_KEY, nativeBridge.open[7]);
        assertEquals(TOKEN, nativeBridge.open[8]);
        assertEquals(5L, nativeBridge.open[9]);
        assertEquals("control", nativeBridge.open[10]);
        assertEquals("42", nativeBridge.open[11]);
        assertEquals(true, nativeBridge.open[12]);
    }

    @Test public void detachClosesOnceAndDropsWorkspaceHandle() throws Exception {
        RecordingNative nativeBridge = new RecordingNative();
        JniWorkSessionBridge bridge = new JniWorkSessionBridge(endpoint(), true, nativeBridge);
        List<Long> workspaceEvents = new ArrayList<>();
        bridge.setWorkspaceListener(workspaceEvents::add);
        assertTrue(bridge.attach(ticket(), new byte[0]));

        bridge.detach();
        assertFalse(bridge.isConnected());
        assertEquals(1, nativeBridge.closeCount);
        assertEquals(11L, nativeBridge.closeHandle);
        assertEquals("disconnect", nativeBridge.closeReason);
        assertEquals(0L, bridge.workspaceHandle());
        assertEquals(Arrays.asList(22L, 0L), workspaceEvents);

        bridge.detach();
        assertEquals(1, nativeBridge.closeCount);
    }

    private static NativeWorkstation.AttachmentTicket presentationTicket(
            String token, long generation, String role, String scope, String binding)
            throws Exception {
        Constructor<NativeWorkstation.AttachmentTicket> ctor =
                NativeWorkstation.AttachmentTicket.class.getDeclaredConstructor(Json.Obj.class);
        ctor.setAccessible(true);
        Json.Obj json = Json.obj()
                .put("attachment_token", token)
                .put("generation", generation)
                .put("role", role)
                .put("scope", scope)
                .put("work_alpn", NativeWorkstation.WORK_ALPN)
                .put("work_port", 47999);
        if (binding != null) json.put("resume_binding", binding);
        return ctor.newInstance(json);
    }

    @Test public void confirmedPresentationSwitchForwardsExactMatchedFieldsAndRejectsStale()
            throws Exception {
        String binding1 = "fee1471200c4413891d90e8c64980b17";
        String binding2 = "b59e25a0250d4c6997dc645da1169197";
        RecordingNative nativeBridge = new RecordingNative();
        JniWorkSessionBridge bridge = new JniWorkSessionBridge(endpoint(), true, nativeBridge);
        assertTrue(bridge.attach(ticket(), new byte[0]));
        NativeWorkstation.AttachmentTicket previous =
                presentationTicket(TOKEN, 5, "control", "42", binding1);
        NativeWorkstation.AttachmentTicket next =
                presentationTicket(TOKEN, 5, "control", "desktop", binding2);
        assertTrue(bridge.applyConfirmedPresentationSwitch(previous, next));
        assertEquals(1, nativeBridge.applyPresentationCount);
        assertEquals(11L, nativeBridge.applyPresentationHandle);
        assertEquals(TOKEN, nativeBridge.applyPresentationToken);
        assertEquals(5L, nativeBridge.applyPresentationGeneration);
        assertEquals("control", nativeBridge.applyPresentationRole);
        assertEquals("desktop", nativeBridge.applyPresentationScope);
        assertEquals(binding2, nativeBridge.applyPresentationBinding);
        assertTrue(bridge.isConnected());

        int callsBefore = nativeBridge.applyPresentationCount;
        NativeWorkstation.AttachmentTicket[] invalid = {
                presentationTicket("other", 5, "control", "desktop", binding2),
                presentationTicket(TOKEN, 6, "control", "desktop", binding2),
                presentationTicket(TOKEN, 5, "viewer", "desktop", binding2),
                presentationTicket(TOKEN, 5, "control", "42", binding2),
                presentationTicket(TOKEN, 5, "control", "released", binding2),
                presentationTicket(TOKEN, 5, "control", "desktop", binding1),
                presentationTicket(TOKEN, 5, "control", "desktop", null),
                presentationTicket(TOKEN, 5, "control", "desktop",
                        "FEE1471200C4413891D90E8C64980B17"),
        };
        for (NativeWorkstation.AttachmentTicket candidate : invalid) {
            assertFalse(bridge.applyConfirmedPresentationSwitch(previous, candidate));
        }
        assertEquals(callsBefore, nativeBridge.applyPresentationCount);

        nativeBridge.applyPresentationReply =
                "{\"error\":\"work presentation switch does not match\"}";
        assertFalse(bridge.applyConfirmedPresentationSwitch(previous, next));
        nativeBridge.applyPresentationReply =
                "{\"ok\":{\"generation\":5,\"role\":\"viewer\",\"phase\":\"attached\"}}";
        assertFalse(bridge.applyConfirmedPresentationSwitch(previous, next));
        bridge.detach();
        nativeBridge.applyPresentationReply =
                "{\"ok\":{\"generation\":5,\"role\":\"control\",\"phase\":\"attached\"}}";
        assertFalse("Detached bridge rejects presentation updates",
                bridge.applyConfirmedPresentationSwitch(previous, next));
    }

    @Test public void bareTokenAndWrongAlpnOrPortFailWithoutNativeOpen() throws Exception {
        RecordingNative nativeBridge = new RecordingNative();
        JniWorkSessionBridge bridge = new JniWorkSessionBridge(endpoint(), false, nativeBridge);
        assertFalse(bridge.attach(TOKEN, new byte[0]));
        assertFalse(bridge.attach(ticket(TOKEN, "rubylight-work/2", 47999), new byte[0]));
        assertFalse(bridge.attach(ticket(TOKEN, NativeWorkstation.WORK_ALPN, 0), new byte[0]));
        assertFalse(bridge.isConnected());
        assertTrue(nativeBridge.calls.isEmpty());
    }

    @Test public void errorAndMalformedOpenRepliesFailClosed() throws Exception {
        RecordingNative nativeBridge = new RecordingNative();
        JniWorkSessionBridge bridge = new JniWorkSessionBridge(endpoint(), true, nativeBridge);

        nativeBridge.openReply = "{\"error\":\"Work TLS 1.3 connection failed: refused\"}";
        assertFalse(bridge.attach(ticket(), new byte[0]));
        assertFalse(bridge.isConnected());
        assertEquals(0L, bridge.workspaceHandle());

        nativeBridge.openReply = "not json";
        assertFalse(bridge.attach(ticket(), new byte[0]));
        assertFalse(bridge.isConnected());

        nativeBridge.openReply = null;
        assertFalse(bridge.attach(ticket(), new byte[0]));
        assertFalse(bridge.isConnected());

        nativeBridge.openReply = "{\"ok\":{\"workspace_handle\":22}}";
        assertFalse(bridge.attach(ticket(), new byte[0]));
        assertFalse(bridge.isConnected());
    }

    @Test public void pollSurfacesParsesKindsSizesAndFocus() throws Exception {
        RecordingNative nativeBridge = new RecordingNative();
        nativeBridge.surfacesReply = "{\"ok\":" + SNAPSHOT_WITH_SURFACES + "}";
        JniWorkSessionBridge bridge = new JniWorkSessionBridge(endpoint(), true, nativeBridge);
        assertTrue(bridge.attach(ticket(), new byte[0]));

        List<WorkSessionBridge.Surface> surfaces = bridge.pollSurfaces();
        assertEquals(11L, nativeBridge.pollHandle);
        assertEquals(11L, nativeBridge.surfacesHandle);
        assertEquals(2, surfaces.size());

        WorkSessionBridge.Surface app = surfaces.get(0);
        assertEquals(7L, app.surfaceId);
        assertEquals(WorkSessionBridge.SurfaceKind.APPLICATION, app.kind);
        assertEquals(7L, app.appId);
        assertEquals(WorkSessionBridge.Surface.NO_DISPLAY, app.displayId);
        assertEquals(1280, app.width);
        assertEquals(720, app.height);
        assertTrue(app.focused);

        WorkSessionBridge.Surface monitor = surfaces.get(1);
        assertEquals(8L, monitor.surfaceId);
        assertEquals(WorkSessionBridge.SurfaceKind.DISPLAY, monitor.kind);
        assertEquals(WorkSessionBridge.Surface.NO_APP, monitor.appId);
        assertEquals(8L, monitor.displayId);
        assertEquals(1920, monitor.width);
        assertEquals(1080, monitor.height);
        assertFalse(monitor.focused);
    }

    @Test public void pollConnectionLostRetainsHandleForExplicitReconnect() throws Exception {
        RecordingNative nativeBridge = new RecordingNative();
        nativeBridge.pollReply = "{\"ok\":{\"event\":\"connection_lost\",\"service\":null,"
                + "\"phase\":\"detached\",\"workspace_handle\":0}}";
        JniWorkSessionBridge bridge = new JniWorkSessionBridge(endpoint(), true, nativeBridge);
        List<Long> workspaceEvents = new ArrayList<>();
        bridge.setWorkspaceListener(workspaceEvents::add);
        assertTrue(bridge.attach(ticket(), new byte[0]));
        assertTrue(bridge.supportsReconnect());

        assertTrue(bridge.pollSurfaces().isEmpty());
        assertFalse(bridge.isConnected());
        assertEquals("connection_lost", bridge.lastPollEvent());
        assertEquals(0L, bridge.workspaceHandle());
        assertEquals("connection_lost must keep the native handle for resumable files",
                0, nativeBridge.closeCount);
        assertEquals(11L, bridge.sessionHandle());
        assertEquals(Arrays.asList(22L, 0L), workspaceEvents);
        assertFalse(nativeBridge.calls.contains("surfaces"));
        bridge.detach();
        assertEquals(1, nativeBridge.closeCount);
        assertEquals("disconnect", nativeBridge.closeReason);
    }

    @Test public void surfacesErrorDisconnectsAndInvalidSurfacesAreSkipped() throws Exception {
        RecordingNative nativeBridge = new RecordingNative();
        nativeBridge.surfacesReply = "{\"error\":\"unknown or closed Work session handle\"}";
        JniWorkSessionBridge bridge = new JniWorkSessionBridge(endpoint(), true, nativeBridge);
        assertTrue(bridge.attach(ticket(), new byte[0]));
        assertTrue(bridge.pollSurfaces().isEmpty());
        assertFalse(bridge.isConnected());
        assertEquals(0L, bridge.workspaceHandle());

        RecordingNative lenient = new RecordingNative();
        lenient.surfacesReply = "{\"ok\":{\"workspace_handle\":22,\"surfaces\":["
                + "{\"window\":\"bad\",\"incarnation\":1},"
                + "{\"window\":5,\"incarnation\":6,\"kind\":\"dialog\",\"width\":800,"
                + "\"height\":600,\"focused\":true}]}}";
        JniWorkSessionBridge tolerant = new JniWorkSessionBridge(endpoint(), true, lenient);
        assertTrue(tolerant.attach(ticket(), new byte[0]));
        List<WorkSessionBridge.Surface> surfaces = tolerant.pollSurfaces();
        assertEquals(1, surfaces.size());
        assertEquals(5L, surfaces.get(0).surfaceId);
        assertEquals(WorkSessionBridge.SurfaceKind.APPLICATION, surfaces.get(0).kind);
        assertEquals(800, surfaces.get(0).width);
    }

    @Test public void pollWorkspaceHandleUpdateNotifiesListener() throws Exception {
        RecordingNative nativeBridge = new RecordingNative();
        nativeBridge.pollReply = "{\"ok\":{\"event\":\"none\",\"service\":null,"
                + "\"phase\":\"attached\",\"workspace_handle\":33}}";
        nativeBridge.surfacesReply = "{\"ok\":{\"workspace_handle\":33,\"surfaces\":[]}}";
        JniWorkSessionBridge bridge = new JniWorkSessionBridge(endpoint(), true, nativeBridge);
        List<Long> workspaceEvents = new ArrayList<>();
        bridge.setWorkspaceListener(workspaceEvents::add);
        assertTrue(bridge.attach(ticket(), new byte[0]));
        bridge.pollSurfaces();
        assertEquals(33L, bridge.workspaceHandle());
        assertEquals(Arrays.asList(22L, 33L), workspaceEvents);
    }

    @Test public void sendKeyForwardsOnlyHidUsageOnDownAndUp() throws Exception {
        RecordingNative nativeBridge = new RecordingNative();
        JniWorkSessionBridge bridge = new JniWorkSessionBridge(endpoint(), true, nativeBridge);
        assertTrue(bridge.attach(ticket(), new byte[0]));

        int hidCode = (0x07 << 16) | 0x04;
        bridge.sendKey(WorkSessionBridge.INPUT_DOWN, 29, hidCode, 0, 10L);
        assertEquals(11L, nativeBridge.keyHandle);
        assertEquals(0x04, nativeBridge.keyCode);
        assertTrue(nativeBridge.keyDown);

        bridge.sendKey(WorkSessionBridge.INPUT_UP, 29, hidCode, 0, 20L);
        assertEquals(0x04, nativeBridge.keyCode);
        assertFalse(nativeBridge.keyDown);

        int before = nativeBridge.calls.size();
        bridge.sendKey(WorkSessionBridge.INPUT_MOVE, 29, hidCode, 0, 30L);
        bridge.sendKey(WorkSessionBridge.INPUT_DOWN, 29, 0, 0, 40L);
        assertEquals(before, nativeBridge.calls.size());
    }

    @Test public void pointerAndStylusMapActionIncarnationAndSurfaceSize() throws Exception {
        RecordingNative nativeBridge = new RecordingNative();
        nativeBridge.surfacesReply = "{\"ok\":" + SNAPSHOT_WITH_SURFACES + "}";
        JniWorkSessionBridge bridge = new JniWorkSessionBridge(endpoint(), true, nativeBridge);
        assertTrue(bridge.attach(ticket(), new byte[0]));
        bridge.pollSurfaces();

        bridge.sendPointer(WorkSessionBridge.INPUT_DOWN, 7, 40f, 60f, 1, 1f);
        assertEquals(11L, nativeBridge.pointerHandle);
        assertEquals(7L, nativeBridge.pointerWindow);
        assertEquals(9L, nativeBridge.pointerIncarnation);
        assertEquals(1280, nativeBridge.pointerViewWidth);
        assertEquals(720, nativeBridge.pointerViewHeight);
        assertEquals(40f, nativeBridge.pointerX, 0.001f);
        assertEquals(60f, nativeBridge.pointerY, 0.001f);
        assertEquals(1, nativeBridge.pointerAction);
        assertEquals(1, nativeBridge.pointerButton);

        bridge.sendPointer(WorkSessionBridge.INPUT_MOVE, 7, 50f, 70f, 1, 1f);
        assertEquals(0, nativeBridge.pointerAction);
        assertEquals(0, nativeBridge.pointerButton);

        bridge.sendPointer(WorkSessionBridge.INPUT_UP, 7, 50f, 70f, 0, 0f);
        assertEquals(2, nativeBridge.pointerAction);
        assertEquals(1, nativeBridge.pointerButton);

        // The PC's numbers: left, middle, right, back, forward.
        int[] buttons = {MotionEvent.BUTTON_PRIMARY, MotionEvent.BUTTON_TERTIARY,
                MotionEvent.BUTTON_SECONDARY, MotionEvent.BUTTON_BACK, MotionEvent.BUTTON_FORWARD};
        for (int number = 1; number <= buttons.length; number++) {
            bridge.sendPointer(WorkSessionBridge.INPUT_DOWN, 7, 50f, 70f, buttons[number - 1], 1f);
            assertEquals(1, nativeBridge.pointerAction);
            assertEquals(number, nativeBridge.pointerButton);
            bridge.sendPointer(WorkSessionBridge.INPUT_BUTTON_RELEASE, 7, 50f, 70f,
                    buttons[number - 1], 0f);
            assertEquals(2, nativeBridge.pointerAction);
            assertEquals(number, nativeBridge.pointerButton);
        }

        bridge.sendStylus(WorkSessionBridge.INPUT_DOWN, 8, 10f, 20f, 0.5f, 0f, 0f,
                0x40, true);
        assertEquals(8L, nativeBridge.pointerWindow);
        assertEquals(10L, nativeBridge.pointerIncarnation);
        assertEquals(1920, nativeBridge.pointerViewWidth);
        assertEquals(1080, nativeBridge.pointerViewHeight);
        assertEquals(1, nativeBridge.pointerAction);
        assertEquals(2, nativeBridge.pointerButton);

        int before = nativeBridge.pointerCount;
        bridge.sendPointer(WorkSessionBridge.INPUT_DOWN, 99, 1f, 1f, 1, 1f);
        assertEquals(before, nativeBridge.pointerCount);

        // On the picture from before the last list. The native session has to hear of it.
        bridge.sendPointer(WorkSessionBridge.INPUT_DOWN, 7L, 4L, 40f, 60f, 1, 1f);
        assertEquals(before + 1, nativeBridge.pointerCount);
        assertEquals(4L, nativeBridge.pointerIncarnation);
    }

    @Test public void releaseInputAndSnapshotCommandsForwardToNative() throws Exception {
        RecordingNative nativeBridge = new RecordingNative();
        nativeBridge.surfacesReply = "{\"ok\":" + SNAPSHOT_WITH_SURFACES + "}";
        nativeBridge.applyReply = "{\"ok\":" + SNAPSHOT_WITH_SURFACES + "}";
        nativeBridge.focusReply = "{\"ok\":{\"workspace_handle\":0,\"surfaces\":[]}}";
        nativeBridge.controlReply = "{\"ok\":" + SNAPSHOT_WITH_SURFACES + "}";
        JniWorkSessionBridge bridge = new JniWorkSessionBridge(endpoint(), true, nativeBridge);
        assertTrue(bridge.attach(ticket(), new byte[0]));

        bridge.releaseInput();
        assertEquals(11L, nativeBridge.releaseHandle);

        assertTrue(bridge.applySnapshotJson("{\"revision\":2,\"surfaces\":[]}"));
        assertEquals(2, bridge.pollSurfaces().size());

        assertTrue(bridge.focusSurface(7, 9));
        assertEquals(0L, bridge.workspaceHandle());

        assertTrue(bridge.controlChannel("{\"op\":\"begin_input\",\"window\":7,"
                + "\"incarnation\":9}"));
        assertEquals("{\"op\":\"begin_input\",\"window\":7,\"incarnation\":9}",
                nativeBridge.controlJson);
        assertEquals(22L, bridge.workspaceHandle());
    }

    @Test public void mediaDrainParsesVideoAudioAndClipboardWithoutLeakingContent() throws Exception {
        RecordingNative nativeBridge = new RecordingNative();
        nativeBridge.drainVideoStatus = JniWorkSessionBridge.VIDEO_DRAIN_OK;
        nativeBridge.drainVideoMeta = new long[]{
                7L, 9L, 1L, 1280L, 720L, 1234L, 1L, 55L, 3L, 5L, 624L, 441L
        };
        nativeBridge.drainAudioReply = (40_000_000L << 16) | 4L;
        nativeBridge.pollClipboardReply =
                "{\"ok\":{\"revision\":9,\"text\":\"secret remote clip\"}}";
        nativeBridge.copyClipboardReply = "{\"ok\":{\"phase\":\"attached\",\"surfaces\":[]}}";
        JniWorkSessionBridge bridge = new JniWorkSessionBridge(endpoint(), true, nativeBridge);
        assertTrue(bridge.attach(ticket(), new byte[0]));

        // First call returns NEED_BUFFER (lazy allocation), second fills the new buffer.
        WorkVideoDecoder.Frame frame = bridge.pollVideoFrame();
        assertNotNull(frame);
        assertEquals(7L, frame.window);
        assertEquals(9L, frame.incarnation);
        assertEquals("h264", frame.codec);
        assertEquals(1280, frame.width);
        assertEquals(720, frame.height);
        assertEquals(624, frame.windowWidth);
        assertEquals(441, frame.windowHeight);
        assertEquals(1234L, frame.timestampUs);
        assertTrue(frame.idr);
        assertEquals(55L, frame.revision);
        assertEquals(3, frame.frameNumber);
        assertEquals("frame", new String(frame.copyBytes(), java.nio.charset.StandardCharsets.UTF_8));
        assertEquals(2, nativeBridge.drainVideoCount);
        byte[] firstBuffer = nativeBridge.drainedVideo;
        assertTrue(firstBuffer.length >= 5);
        frame.wipe();
        assertTrue(Arrays.equals(new byte[5], Arrays.copyOf(firstBuffer, 5)));

        // Steady state: a single combined JNI call reuses the same drain buffer.
        WorkVideoDecoder.Frame again = bridge.pollVideoFrame();
        assertNotNull(again);
        assertEquals(3, nativeBridge.drainVideoCount);
        assertEquals(firstBuffer, nativeBridge.drainedVideo);
        again.wipe();

        // Unknown codec id fails closed and wipes payload.
        nativeBridge.drainVideoMeta[JniWorkSessionBridge.VIDEO_META_CODEC] = 99L;
        assertNull(bridge.pollVideoFrame());
        assertTrue(Arrays.equals(new byte[5], Arrays.copyOf(firstBuffer, 5)));
        nativeBridge.drainVideoMeta[JniWorkSessionBridge.VIDEO_META_CODEC] = 1L;
        nativeBridge.drainVideoMeta[JniWorkSessionBridge.VIDEO_META_WINDOW_HEIGHT] = 0L;
        assertNull("a window without a size", bridge.pollVideoFrame());
        nativeBridge.drainVideoMeta[JniWorkSessionBridge.VIDEO_META_WINDOW_HEIGHT] = 441L;

        nativeBridge.drainVideoStatus = JniWorkSessionBridge.VIDEO_DRAIN_EMPTY;
        assertNull(bridge.pollVideoFrame());
        nativeBridge.drainVideoStatus = JniWorkSessionBridge.VIDEO_DRAIN_ERROR;
        assertNull(bridge.pollVideoFrame());

        short[] audio = bridge.pollAudioBlock();
        assertNotNull(audio);
        assertEquals(4, audio.length);
        assertEquals(1, audio[0]);
        assertEquals(4, audio[3]);
        assertEquals(1, nativeBridge.drainAudioCount);
        for (short sample : nativeBridge.drainedAudio) {
            assertEquals("Reusable audio drain buffer is wiped", 0, sample);
        }
        nativeBridge.drainAudioReply = 0L;
        assertNull(bridge.pollAudioBlock());
        nativeBridge.drainAudioReply = -1L;
        assertNull(bridge.pollAudioBlock());
        nativeBridge.drainAudioReply = (40_000_000L << 16) | 4L;

        WorkSessionBridge.ClipboardText clipboard = bridge.pollClipboard();
        assertNotNull(clipboard);
        assertEquals(9L, clipboard.revision);
        assertEquals("secret remote clip", clipboard.text);
        assertEquals(1, nativeBridge.pollClipboardCount);
        assertFalse(clipboard.toString().contains("secret"));
        assertFalse(bridge.toString().contains("secret"));

        assertTrue(bridge.copyClipboardText("local secret"));
        assertEquals("local secret", nativeBridge.copiedText);
        assertFalse(nativeBridge.calls.contains("local secret"));
        assertFalse(bridge.toString().contains("local secret"));
        nativeBridge.copyClipboardReply = "{\"error\":\"clipboard write access is not granted\"}";
        assertFalse(bridge.copyClipboardText("denied"));
        assertFalse(bridge.copyClipboardText(""));
    }

    @Test public void audioDrainBudgetAnchorsToPreJniStartAndRejectsMalformedReplies()
            throws Exception {
        RecordingNative nativeBridge = new RecordingNative();
        final long[] now = {1_000_000_000L};
        nativeBridge.drainAudioReply = (40_000_000L << 16) | 4L;
        nativeBridge.onDrainAudio = () -> now[0] += 5_000_000L;
        JniWorkSessionBridge bridge = new JniWorkSessionBridge(endpoint(), true, nativeBridge,
                () -> now[0]);
        assertTrue(bridge.attach(ticket(), new byte[0]));

        WorkSessionBridge.AudioBlock block = bridge.pollAudioBlockWithDeadline();
        assertNotNull(block);
        assertEquals(4, block.samples.length);
        assertEquals(1, block.samples[0]);
        assertEquals(4, block.samples[3]);
        assertEquals("Deadline anchors to the Java start measured before the JNI call",
                1_000_000_000L + 40_000_000L, block.deadlineNanos);
        for (short sample : nativeBridge.drainedAudio) {
            assertEquals("Reusable audio drain buffer is wiped", 0, sample);
        }

        nativeBridge.onDrainAudio = null;
        short[] legacy = bridge.pollAudioBlock();
        assertNotNull(legacy);
        assertEquals(4, legacy.length);
        assertEquals(4, legacy[3]);

        nativeBridge.drainAudioReply = 4L;
        now[0] = 5_000L;
        WorkSessionBridge.AudioBlock expired = bridge.pollAudioBlockWithDeadline();
        assertNotNull(expired);
        assertEquals(5_000L, expired.deadlineNanos);

        long[] malformed = {
                0L,
                -1L,
                (50_000_001L << 16) | 4L,
                (1_000L << 16) | 481L,
                (1_000L << 16) | 0L
        };
        for (long reply : malformed) {
            nativeBridge.drainAudioReply = reply;
            assertNull("Malformed reply must fail closed: " + reply,
                    bridge.pollAudioBlockWithDeadline());
            for (short sample : nativeBridge.drainedAudio) {
                assertEquals("Rejected audio must be wiped: " + reply, 0, sample);
            }
        }
    }

    @Test public void localClipboardFenceReturnsNativeRevisionWithoutExportingContent()
            throws Exception {
        RecordingNative nativeBridge = new RecordingNative();
        nativeBridge.noteLocalClipboardChangeReply = "{\"ok\":9007199254740993}";
        JniWorkSessionBridge bridge = new JniWorkSessionBridge(endpoint(), true, nativeBridge);
        assertTrue(bridge.attach(ticket(), new byte[0]));

        assertEquals(9007199254740993L, bridge.noteLocalClipboardChange());
        assertEquals(1, nativeBridge.noteLocalClipboardChangeCount);
        assertEquals(11L, nativeBridge.noteLocalClipboardChangeHandle);
        assertEquals("Fence must never export clipboard text", 0, nativeBridge.copyClipboardCount);
        assertNull(nativeBridge.copiedText);

        nativeBridge.noteLocalClipboardChangeReply = "{\"error\":\"closed\"}";
        assertEquals(0L, bridge.noteLocalClipboardChange());
        nativeBridge.noteLocalClipboardChangeReply = "{\"ok\":null}";
        assertEquals(0L, bridge.noteLocalClipboardChange());

        bridge.detach();
        int calls = nativeBridge.noteLocalClipboardChangeCount;
        assertEquals(0L, bridge.noteLocalClipboardChange());
        assertEquals("Detached bridge never calls native fence", calls,
                nativeBridge.noteLocalClipboardChangeCount);
    }

    @Test public void pollEventFieldsExposeChannelStopForControllerGrants() throws Exception {
        RecordingNative nativeBridge = new RecordingNative();
        nativeBridge.pollReply = "{\"ok\":{\"event\":\"stopped\",\"service\":\"playback\","
                + "\"phase\":\"attached\",\"workspace_handle\":22}}";
        JniWorkSessionBridge bridge = new JniWorkSessionBridge(endpoint(), true, nativeBridge);
        assertTrue(bridge.attach(ticket(), new byte[0]));
        bridge.pollSurfaces();
        assertEquals("stopped", bridge.lastPollEvent());
        assertEquals("playback", bridge.lastPollService());
        bridge.detach();
        assertNull(bridge.lastPollEvent());
        assertNull(bridge.lastPollService());
    }

    @Test public void closedBridgeIgnoresInputAndNeverLeaksToken() throws Exception {
        RecordingNative nativeBridge = new RecordingNative();
        nativeBridge.openReply = "{\"error\":\"invalid client identity\"}";
        JniWorkSessionBridge bridge = new JniWorkSessionBridge(endpoint(), false, nativeBridge);
        assertFalse(bridge.attach(ticket(), new byte[0]));
        assertFalse(bridge.toString().contains(TOKEN));

        RecordingNative live = new RecordingNative();
        JniWorkSessionBridge connected = new JniWorkSessionBridge(endpoint(), false, live);
        assertTrue(connected.attach(ticket(), new byte[0]));
        connected.sendKey(WorkSessionBridge.INPUT_DOWN, 29, (0x07 << 16) | 0x04, 0, 1L);
        connected.sendPointer(WorkSessionBridge.INPUT_DOWN, 7, 1f, 1f, 1, 1f);
        connected.releaseInput();
        assertFalse(connected.toString().contains(TOKEN));
        assertFalse(connected.toString().contains("secret"));

        live.surfacesReply = "{\"ok\":" + SNAPSHOT_WITH_SURFACES + "}";
        connected.pollSurfaces();
        connected.sendKey(WorkSessionBridge.INPUT_DOWN, 29, (0x07 << 16) | 0x04, 0, 1L);
        connected.sendPointer(WorkSessionBridge.INPUT_UP, 7, 1f, 1f, 1, 1f);
        connected.detach();
        // Only the open call ever carried the token.
        assertEquals(1, countToken(live));
    }

    private static int countToken(RecordingNative nativeBridge) {
        int count = 0;
        for (Object value : nativeBridge.open) {
            if (TOKEN.equals(value)) count++;
        }
        assertFalse(nativeBridge.closeReason != null && nativeBridge.closeReason.contains(TOKEN));
        assertFalse(nativeBridge.calls.contains(TOKEN));
        return count;
    }

    @Test public void aFailingWindowIsReportedOnceEvenIfALaterPollSaysNothing() throws Exception {
        RecordingNative nativeBridge = new RecordingNative();
        nativeBridge.surfacesReply = "{\"ok\":" + SNAPSHOT_WITH_SURFACES + "}";
        JniWorkSessionBridge bridge = new JniWorkSessionBridge(endpoint(), true, nativeBridge);
        assertTrue(bridge.attach(ticket(), new byte[]{1}));
        bridge.pollSurfaces();
        assertFalse(bridge.takeWindowFailing());

        String quiet = nativeBridge.pollReply;
        nativeBridge.pollReply = quiet.replace("{\"event\"", "{\"window_failing\":true,\"event\"");
        bridge.pollTransportEvent();
        nativeBridge.pollReply = quiet;
        bridge.pollTransportEvent();
        assertTrue(bridge.takeWindowFailing());
        assertFalse(bridge.takeWindowFailing());
    }

    @Test public void aRefusedLayoutKeepsTheVideoAndTellsThatNoWindowIsOpen() throws Exception {
        RecordingNative nativeBridge = new RecordingNative();
        nativeBridge.surfacesReply = "{\"ok\":" + SNAPSHOT_WITH_SURFACES + "}";
        JniWorkSessionBridge bridge = new JniWorkSessionBridge(endpoint(), true, nativeBridge);
        assertTrue(bridge.attach(ticket(), new byte[]{1}));
        nativeBridge.pollReply = "{\"ok\":{\"event\":\"video_bound\",\"service\":\"video\"}}";
        bridge.pollTransportEvent();
        assertTrue(bridge.isVideoLive());
        assertFalse(bridge.isNoWindowOpen());

        nativeBridge.controlReply = "{\"ok\":" + SNAPSHOT_WITH_SURFACES + "}";
        assertTrue(bridge.beginVideo(false));
        nativeBridge.pollReply = "{\"ok\":{\"event\":\"video_waiting\",\"service\":\"video\","
                + "\"no_window\":true,\"no_picture\":null}}";
        bridge.pollTransportEvent();
        assertFalse(bridge.isNegotiationInFlight());
        assertTrue(bridge.isConnected());
        assertTrue(bridge.isVideoLive());
        assertTrue(bridge.isNoWindowOpen());
        assertNull(bridge.noPicture());

        nativeBridge.pollReply = "{\"ok\":{\"event\":\"none\",\"no_picture\":\"refused\",\"log\":["
                + "{\"warning\":true,\"line\":\"Work: bridge test, refused\"},"
                + "{\"warning\":false,\"line\":\"Work: bridge test, agreed\"}]}}";
        bridge.pollTransportEvent();
        assertFalse(bridge.isNoWindowOpen());
        assertEquals("refused", bridge.noPicture());
        String report = LimeLog.getRedactedLog();
        assertTrue(report, report.contains("WARNING Work: bridge test, refused"));
        assertTrue(report, report.contains("INFO Work: bridge test, agreed"));

        nativeBridge.pollReply = "{\"ok\":{\"event\":\"none\"}}";
        bridge.pollTransportEvent();
        assertNull(bridge.noPicture());
    }

    @Test public void theNativeSessionSaysWhenToAskForTheInputAndWhatWasLost() throws Exception {
        RecordingNative nativeBridge = new RecordingNative();
        nativeBridge.surfacesReply = "{\"ok\":" + SNAPSHOT_WITH_SURFACES + "}";
        nativeBridge.controlReply = "{\"ok\":" + SNAPSHOT_WITH_SURFACES + "}";
        JniWorkSessionBridge bridge = new JniWorkSessionBridge(endpoint(), true, nativeBridge);
        assertTrue(bridge.attach(ticket(), new byte[]{1}));
        nativeBridge.pollReply = "{\"ok\":{\"event\":\"none\",\"input_held_back\":true,"
                + "\"typing_note\":\"tap\"}}";
        bridge.pollTransportEvent();
        assertTrue(bridge.isInputHeldBack());
        assertEquals("tap", bridge.typingNote());

        assertTrue(bridge.chooseWindow());
        assertEquals("{\"op\":\"choose_window\"}", nativeBridge.controlJson);
        assertFalse("asks at once", bridge.isInputHeldBack());

        nativeBridge.pollReply = "{\"ok\":{\"event\":\"none\",\"input_held_back\":false,"
                + "\"typing_note\":null}}";
        bridge.pollTransportEvent();
        assertFalse(bridge.isInputHeldBack());
        assertNull(bridge.typingNote());
    }

    @Test public void wheelPenCapabilitiesClipboardImageMicrophoneAndFilesForwardStrictly()
            throws Exception {
        RecordingNative nativeBridge = new RecordingNative();
        nativeBridge.surfacesReply = "{\"ok\":" + SNAPSHOT_WITH_SURFACES + "}";
        JniWorkSessionBridge bridge = new JniWorkSessionBridge(endpoint(), true, nativeBridge);
        assertTrue(bridge.attach(ticket(), new byte[]{1}));
        bridge.pollSurfaces();

        bridge.setCapabilities(true, true, true, true, true, false, true, true, true, false, true);
        assertArrayEquals(new boolean[]{true, true, true, true, true, false, true, true, true, false, true},
                nativeBridge.capabilityArgs);

        bridge.sendWheel(7, 40, 60, 2, -3);
        assertEquals(11L, nativeBridge.wheelHandle);
        assertEquals(7L, nativeBridge.wheelWindow);
        assertEquals(9L, nativeBridge.wheelIncarnation);
        assertEquals(40, nativeBridge.wheelX);
        assertEquals(60, nativeBridge.wheelY);
        assertEquals(2, nativeBridge.wheelDx);
        assertEquals(-3, nativeBridge.wheelDy);

        bridge.sendPen(WorkSessionBridge.INPUT_DOWN, 7, 40f, 60f, 0.5f, 10, -20,
                0x05, 0x01);
        assertEquals(11L, nativeBridge.penHandle);
        assertEquals(7L, nativeBridge.penWindow);
        assertEquals(9L, nativeBridge.penIncarnation);
        assertEquals(40, nativeBridge.penX);
        assertEquals(60, nativeBridge.penY);
        assertEquals(512, nativeBridge.penPressure);
        assertEquals(10, nativeBridge.penTiltX);
        assertEquals(-20, nativeBridge.penTiltY);
        assertEquals(0x05, nativeBridge.penButtons);
        assertEquals(0x01, nativeBridge.penFlags);
        bridge.releasePen();
        assertEquals(11L, nativeBridge.releasePenHandle);

        byte[] rgba = {1, 2, 3, 4, 5, 6, 7, 8};
        assertTrue(bridge.copyClipboardImage(2, 1, rgba));
        assertEquals(2, nativeBridge.clipboardImageWidth);
        assertEquals(1, nativeBridge.clipboardImageHeight);
        assertArrayEquals(rgba, nativeBridge.copiedClipboardImage);

        String b64Rgba = java.util.Base64.getEncoder().encodeToString(rgba);
        nativeBridge.clipboardImagePeekReply = "{\"ok\":{\"revision\":9,\"width\":2,"
                + "\"height\":1,\"length\":8}}";
        nativeBridge.clipboardImageDrainReply = nativeBridge.clipboardImagePeekReply;
        nativeBridge.clipboardImagePayload = rgba.clone();
        WorkSessionBridge.ClipboardImage image = bridge.pollClipboardImage();
        assertNotNull(image);
        assertEquals(9L, image.revision);
        assertEquals(2, image.width);
        assertEquals(1, image.height);
        assertArrayEquals(rgba, image.rgba());
        image.wipe();
        assertFalse(image.toString().contains(b64Rgba));

        short[] mic = new short[240];
        mic[0] = 123;
        assertTrue(bridge.sendMicrophonePcm(mic));
        assertEquals(11L, nativeBridge.microphoneHandle);
        assertEquals(123, nativeBridge.microphoneBlock[0]);

        assertTrue(bridge.beginDirectFile(77, "download", 3, 55, 4, 55, 3, "abc", 9,
                "/tmp/a.part", "report.txt"));
        assertEquals(11L, nativeBridge.directFileHandle);
        assertEquals(77, nativeBridge.directFileId);
        assertEquals("download", nativeBridge.directFileDirection);
        assertEquals(3, nativeBridge.directFileShare);
        assertEquals(55, nativeBridge.directFileSource);
        assertEquals(55, nativeBridge.directFileDestination);
        assertEquals(3, nativeBridge.directFileSize);
        assertEquals(9, nativeBridge.directFilePolicy);
        assertEquals("/tmp/a.part", nativeBridge.directFilePath);
        assertEquals("report.txt", nativeBridge.directFileName);
        assertTrue(bridge.prepareClipboardUpload(77, 3, 55, 4, 55, 3, "abc",
                "/tmp/up.part", "upload.txt"));
        assertEquals(11L, nativeBridge.prepareClipboardHandle);
        assertEquals(77, nativeBridge.prepareClipboardId);
        assertEquals(3, nativeBridge.prepareClipboardShare);
        assertEquals(55, nativeBridge.prepareClipboardSource);
        assertEquals(4, nativeBridge.prepareClipboardVersion);
        assertEquals(55, nativeBridge.prepareClipboardDestination);
        assertEquals(3, nativeBridge.prepareClipboardSize);
        assertEquals("abc", nativeBridge.prepareClipboardSha);
        assertEquals("/tmp/up.part", nativeBridge.prepareClipboardPath);
        assertEquals("upload.txt", nativeBridge.prepareClipboardName);
        assertTrue(bridge.beginResumeFile(77));
        assertEquals(77, nativeBridge.resumeFileId);
        assertTrue(bridge.cancelFile(77));
        assertEquals(77, nativeBridge.cancelFileId);

        nativeBridge.pollFileEventReply = "{\"ok\":{\"id\":77,\"name\":\"report.txt\","
                + "\"direction\":\"download\",\"state\":\"active\",\"bytes_done\":2,"
                + "\"total_bytes\":3}}";
        WorkSessionBridge.FileEvent event = bridge.pollFileEvent();
        assertNotNull(event);
        assertEquals(77L, event.id);
        assertEquals("active", event.state);
        assertEquals(2L, event.bytesDone);
        assertEquals(3L, event.totalBytes);
        assertFalse(nativeBridge.calls.contains("report.txt"));
    }

    @Test public void connectionLostRetainsHandleAndAttachReconnectsWithFreshTicket()
            throws Exception {
        RecordingNative nativeBridge = new RecordingNative();
        nativeBridge.pollReply = "{\"ok\":{\"event\":\"connection_lost\",\"service\":null,"
                + "\"phase\":\"detached\",\"workspace_handle\":0}}";
        nativeBridge.reconnectReply = "{\"ok\":{\"handle\":11,\"workspace_handle\":33,"
                + "\"generation\":6,\"role\":\"control\",\"phase\":\"attached\"}}";
        JniWorkSessionBridge bridge = new JniWorkSessionBridge(endpoint(), true, nativeBridge);
        List<Long> workspaceEvents = new ArrayList<>();
        bridge.setWorkspaceListener(workspaceEvents::add);
        assertTrue(bridge.attach(ticket(), new byte[0]));
        assertTrue(bridge.pollSurfaces().isEmpty());
        assertFalse(bridge.isConnected());
        assertEquals(1, nativeBridge.calls.stream().filter("open"::equals).count());
        assertEquals(0, nativeBridge.closeCount);

        NativeWorkstation.AttachmentTicket fresh = ticket("fresh-token", NativeWorkstation.WORK_ALPN,
                47999);
        assertTrue(bridge.attach(fresh, new byte[0]));
        assertTrue(bridge.isConnected());
        assertEquals(1, nativeBridge.reconnectCount);
        assertEquals(11L, nativeBridge.reconnectHandle);
        assertEquals(5L, nativeBridge.reconnectGeneration);
        assertEquals("fresh-token", nativeBridge.reconnectToken);
        assertEquals(1, nativeBridge.calls.stream().filter("open"::equals).count());
        assertEquals(0, nativeBridge.closeCount);
        assertEquals(33L, bridge.workspaceHandle());
        assertEquals(Arrays.asList(22L, 0L, 33L), workspaceEvents);
    }

    @Test public void highBitUnsigned64BitIdsAndFlatClipboardImageEnvelopeRoundTripAndWipeScratch()
            throws Exception {
        RecordingNative nativeBridge = new RecordingNative();
        String high1 = "9223372036854775808"; // 1u64 << 63
        String high2 = "9223372036854775809"; // (1u64 << 63) + 1
        String maxU64 = "18446744073709551615"; // u64::MAX
        long h1 = Long.MIN_VALUE;
        long h2 = Long.MIN_VALUE + 1L;
        long max = -1L;

        nativeBridge.surfacesReply = "{\"ok\":{\"workspace_handle\":22,\"video_live\":true,"
                + "\"input_live\":true,\"pending_video\":false,\"pending_file\":false,"
                + "\"surfaces\":[{\"window\":" + high1 + ",\"incarnation\":" + maxU64
                + ",\"kind\":\"application\",\"width\":1280,\"height\":720,"
                + "\"focused\":true,\"presented\":true}]}}";
        JniWorkSessionBridge bridge = new JniWorkSessionBridge(endpoint(), true, nativeBridge);
        assertTrue(bridge.attach(ticket(), new byte[]{1}));

        List<WorkSessionBridge.Surface> surfaces = bridge.pollSurfaces();
        assertEquals(1, surfaces.size());
        assertEquals(h1, surfaces.get(0).surfaceId);
        assertEquals(max, surfaces.get(0).incarnation);
        assertTrue(surfaces.get(0).presented);
        assertTrue(bridge.isVideoLive());
        assertTrue(bridge.isInputLive());

        // High-bit unsigned IDs pass verbatim to native pointer, file, and control JSON calls.
        bridge.sendPointer(WorkSessionBridge.INPUT_DOWN, h1, max, 12f, 34f, 1, 1f);
        assertEquals(h1, nativeBridge.pointerWindow);
        assertEquals(max, nativeBridge.pointerIncarnation);

        assertTrue(bridge.beginDirectFile(h1, "download", h2, max, h1, max, 64,
                "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa",
                max, "/tmp/high.part", "high.bin"));
        assertEquals(h1, nativeBridge.directFileId);
        assertEquals(h2, nativeBridge.directFileShare);
        assertEquals(max, nativeBridge.directFileSource);
        assertEquals(max, nativeBridge.directFileDestination);
        assertEquals(max, nativeBridge.directFilePolicy);

        nativeBridge.pollFileEventReply = "{\"ok\":{\"id\":" + maxU64
                + ",\"name\":\"high.bin\",\"direction\":\"download\",\"state\":\"active\","
                + "\"bytes_done\":10,\"total_bytes\":64}}";
        WorkSessionBridge.FileEvent ev = bridge.pollFileEvent();
        assertNotNull(ev);
        assertEquals(max, ev.id);

        nativeBridge.controlReply = "{\"ok\":{\"workspace_handle\":22,\"surfaces\":[]}}";
        assertTrue(bridge.confirmVideoPresented(h1, max, h2));
        assertTrue(nativeBridge.controlJson.contains("\"window\":" + high1));
        assertTrue(nativeBridge.controlJson.contains("\"incarnation\":" + maxU64));
        assertTrue(nativeBridge.controlJson.contains("\"revision\":" + high2));

        // Flat drainClipboardImage envelope succeeds and wipes Java scratch buffer in finally.
        byte[] rgba = {11, 22, 33, 44, 55, 66, 77, 88};
        nativeBridge.clipboardImagePeekReply = "{\"ok\":{\"revision\":" + high1
                + ",\"width\":2,\"height\":1,\"length\":8}}";
        nativeBridge.clipboardImageDrainReply = "{\"ok\":{\"revision\":" + high1
                + ",\"width\":2,\"height\":1,\"length\":8}}";
        nativeBridge.clipboardImagePayload = rgba.clone();
        WorkSessionBridge.ClipboardImage img = bridge.pollClipboardImage();
        assertNotNull(img);
        assertEquals(h1, img.revision);
        assertArrayEquals(rgba, img.rgba());
        for (byte b : nativeBridge.drainedClipboardImage) {
            assertEquals("Reusable Java scratch buffer must be zeroed in finally", 0, b);
        }
        img.wipe();

        // Nested broken Rust Result envelope (ok.Ok.length) is cleanly rejected and scratch wiped.
        nativeBridge.clipboardImageDrainReply = "{\"ok\":{\"Ok\":{\"revision\":9,\"width\":2,"
                + "\"height\":1,\"length\":8}}}";
        nativeBridge.clipboardImagePayload = rgba.clone();
        assertNull(bridge.pollClipboardImage());
        for (byte b : nativeBridge.drainedClipboardImage) {
            assertEquals("Scratch buffer must be zeroed even on malformed envelope", 0, b);
        }

        // M1: High-bit 64-bit wheel and pen surface/incarnation IDs pass explicitly; mismatched wheel
        // drops, and a mismatched pen never passes for the window's present picture.
        bridge.pollSurfaces();
        bridge.sendWheel(h1, max, 10, 20, 0, -120);
        assertEquals(h1, nativeBridge.wheelWindow);
        assertEquals(max, nativeBridge.wheelIncarnation);
        bridge.sendPen(WorkSessionBridge.INPUT_DOWN, h1, max, 15f, 25f, 0.5f, 5, -5, 1, 1);
        assertEquals(h1, nativeBridge.penWindow);
        assertEquals(max, nativeBridge.penIncarnation);
        int wheelBefore = nativeBridge.wheelCount;
        bridge.sendWheel(h1, h2, 10, 20, 0, -120);
        bridge.sendPen(WorkSessionBridge.INPUT_DOWN, h1, h2, 15f, 25f, 0.5f, 5, -5, 1, 1);
        assertEquals("Mismatched wheel incarnation must be dropped", wheelBefore, nativeBridge.wheelCount);
        assertEquals(h2, nativeBridge.penIncarnation);

        // H10: Native download fd handoff is required and delegates cleanly.
        assertTrue(bridge.requiresCommittedDownloadFd());
        assertEquals(42, bridge.takeCommittedDownloadFd(h1));
        assertEquals(11L, nativeBridge.takeDownloadFdHandle);
        assertEquals(h1, nativeBridge.takeDownloadFdId);

        // H9: Empty clipboard image poll does NOT drain or touch scratch buffer; negotiation flag syncs cleanly.
        nativeBridge.clipboardImagePeekReply = "{\"ok\":null}";
        nativeBridge.drainedClipboardImage = null;
        assertNull(bridge.pollClipboardImage());
        assertNull("Empty clipboard poll must not invoke drain or wipe scratch",
                nativeBridge.drainedClipboardImage);

        nativeBridge.controlReply = "{\"ok\":{\"workspace_handle\":22,\"surfaces\":[]}}";
        assertTrue(bridge.beginVideo(false));
        assertTrue(bridge.isNegotiationInFlight());
        nativeBridge.pollReply = "{\"ok\":{\"event\":\"video_bound\",\"service\":\"video\","
                + "\"phase\":\"attached\",\"workspace_handle\":22,\"video_workspace\":false}}";
        bridge.pollSurfaces();
        assertFalse(bridge.isNegotiationInFlight());
        assertFalse(bridge.isVideoWorkspace());
    }

    @Test
    public void negotiationCompletionStrictlyCorrelatesServiceKindAndSequenceToken() throws Exception {
        final String[] pollQueue = new String[1];
        final Runnable[] onPoll = new Runnable[1];
        RecordingNative nativeBridge = new RecordingNative() {
            @Override
            public String poll(long handle) {
                if (onPoll[0] != null) {
                    Runnable hook = onPoll[0];
                    onPoll[0] = null;
                    hook.run();
                }
                return pollQueue[0] != null ? pollQueue[0] : super.poll(handle);
            }
        };
        nativeBridge.openReply = "{\"ok\":{\"handle\":11,\"workspace_handle\":22,\"surfaces\":[]}}";
        nativeBridge.surfacesReply = "{\"ok\":{\"workspace_handle\":22,\"surfaces\":[]}}";
        nativeBridge.controlReply = "{\"ok\":{\"workspace_handle\":22,\"surfaces\":[]}}";

        JniWorkSessionBridge bridge = new JniWorkSessionBridge(endpoint(), true, nativeBridge);
        assertTrue(bridge.attach(ticket(), new byte[]{1, 2, 3}));

        // 1. Video negotiation in flight: unrelated service events and stopped/video_retrying must NOT clear it!
        assertTrue(bridge.beginVideo(true));
        assertTrue(bridge.isNegotiationInFlight());

        pollQueue[0] = "{\"ok\":{\"event\":\"bound\",\"service\":\"clipboard\",\"phase\":\"attached\"}}";
        bridge.pollTransportEvent();
        assertTrue("Unrelated clipboard bound must not clear in-flight video negotiation",
                bridge.isNegotiationInFlight());

        pollQueue[0] = "{\"ok\":{\"event\":\"stopped\",\"service\":\"playback\",\"phase\":\"attached\"}}";
        bridge.pollTransportEvent();
        assertTrue("Unrelated playback stopped must not clear in-flight video negotiation",
                bridge.isNegotiationInFlight());

        pollQueue[0] = "{\"ok\":{\"event\":\"stopped\",\"service\":\"video\",\"phase\":\"attached\"}}";
        bridge.pollTransportEvent();
        assertTrue("Video stopped is not a begin_video completion",
                bridge.isNegotiationInFlight());

        pollQueue[0] = "{\"ok\":{\"event\":\"video_retrying\",\"service\":\"video\","
                + "\"phase\":\"attached\",\"video_workspace\":false}}";
        bridge.pollTransportEvent();
        assertTrue("video_retrying keeps negotiation in flight while retrying kind 5",
                bridge.isNegotiationInFlight());
        assertFalse(bridge.isVideoWorkspace());

        // Matching video_bound clears in-flight negotiation and updates video_workspace from poll!
        pollQueue[0] = "{\"ok\":{\"event\":\"video_bound\",\"service\":\"video\","
                + "\"phase\":\"attached\",\"video_workspace\":true}}";
        bridge.pollTransportEvent();
        assertFalse(bridge.isNegotiationInFlight());
        assertTrue(bridge.isVideoLive());
        assertTrue(bridge.isVideoWorkspace());

        // 2. Clipboard negotiation in flight: stale stopped(clipboard) while native still has
        // negotiation_pending=true OR unrelated bound(playback) must NOT clear it; whereas
        // revoked-consent stopped(clipboard) with negotiation_pending=false MUST clear it!
        assertTrue(bridge.controlChannel("{\"op\":\"begin_clipboard\",\"read\":false,\"write\":true,"
                + "\"files_read\":false,\"files_write\":true,\"interleaved\":true}"));
        assertTrue(bridge.isNegotiationInFlight());

        pollQueue[0] = "{\"ok\":{\"event\":\"stopped\",\"service\":\"clipboard\",\"phase\":\"attached\","
                + "\"negotiation_pending\":true}}";
        bridge.pollTransportEvent();
        assertTrue("Stale stopped(clipboard) with pending native negotiation must not clear in-flight",
                bridge.isNegotiationInFlight());

        pollQueue[0] = "{\"ok\":{\"event\":\"bound\",\"service\":\"playback\",\"phase\":\"attached\","
                + "\"negotiation_pending\":true}}";
        bridge.pollTransportEvent();
        assertTrue("Unrelated bound(playback) must not clear in-flight begin_clipboard",
                bridge.isNegotiationInFlight());

        // Revoked-consent stopped(clipboard) where native already consumed pending MUST clear it.
        pollQueue[0] = "{\"ok\":{\"event\":\"stopped\",\"service\":\"clipboard\",\"phase\":\"attached\","
                + "\"negotiation_pending\":false}}";
        bridge.pollTransportEvent();
        assertFalse("Revoked-consent stopped(clipboard) with negotiation_pending=false must clear in-flight",
                bridge.isNegotiationInFlight());

        // Re-arm clipboard negotiation for the sequence-token race check below.
        assertTrue(bridge.controlChannel("{\"op\":\"begin_clipboard\",\"read\":false,\"write\":true,"
                + "\"files_read\":false,\"files_write\":true,\"interleaved\":true}"));
        assertTrue(bridge.isNegotiationInFlight());

        // 3. Sequence token correlation: if a newer begin_* starts while an earlier poll is in flight,
        // the earlier poll's stale bound(clipboard) must NEVER clear the newer sequence token!
        pollQueue[0] = "{\"ok\":{\"event\":\"bound\",\"service\":\"clipboard\",\"phase\":\"attached\"}}";
        onPoll[0] = () -> {
            // Simulate a newer begin_clipboard starting concurrently while this poll was running!
            assertTrue(bridge.controlChannel("{\"op\":\"begin_clipboard\",\"read\":true,\"write\":true,"
                    + "\"files_read\":true,\"files_write\":true,\"interleaved\":true}"));
        };
        bridge.pollTransportEvent();
        assertTrue("Poll observed earlier sequence token and must not clear the newer begin_clipboard",
                bridge.isNegotiationInFlight());

        // Now a fresh poll observing the new sequence token clears negotiation cleanly.
        pollQueue[0] = "{\"ok\":{\"event\":\"bound\",\"service\":\"clipboard\",\"phase\":\"attached\"}}";
        bridge.pollTransportEvent();
        assertFalse("Matching service + current sequence token clears in-flight negotiation",
                bridge.isNegotiationInFlight());
    }


    @Test public void leavingDuringAReconnectOpensNoNewSession() throws Exception {
        List<JniWorkSessionBridge> leaving = new ArrayList<>();
        RecordingNative nativeBridge = new RecordingNative() {
            @Override
            public String reconnect(long handle, int workPort, String attachmentToken,
                                    long generation, String role, String scope) {
                leaving.get(0).detach();
                return super.reconnect(handle, workPort, attachmentToken, generation, role, scope);
            }
        };
        nativeBridge.reconnectReply = "{\"error\":\"unknown or closed Work session handle\"}";
        JniWorkSessionBridge bridge = new JniWorkSessionBridge(endpoint(), true, nativeBridge);
        leaving.add(bridge);
        assertTrue(bridge.attach(ticket(), new byte[0]));
        assertTrue(bridge.suspendForResume());

        assertFalse(bridge.attach(ticket("fresh-token", NativeWorkstation.WORK_ALPN, 47999),
                new byte[0]));
        assertEquals(1, nativeBridge.reconnectCount);
        assertEquals(1, nativeBridge.closeCount);
        assertEquals(1, nativeBridge.calls.stream().filter("open"::equals).count());
        assertFalse(bridge.isConnected());
        assertEquals(0L, bridge.sessionHandle());
    }

    @Test public void bindingIsForwardedToOpenReconnectAndDeliberateSuspendKeepsHandle()
            throws Exception {
        String binding = "fee1471200c4413891d90e8c64980b17";
        RecordingNative nativeBridge = new RecordingNative();
        nativeBridge.reconnectReply = "{\"ok\":{\"handle\":11,\"workspace_handle\":33,"
                + "\"generation\":6,\"role\":\"control\",\"phase\":\"attached\"}}";
        JniWorkSessionBridge bridge = new JniWorkSessionBridge(endpoint(), true, nativeBridge);
        assertTrue(bridge.attach(boundTicket("first", 5, binding), new byte[0]));
        assertEquals(binding, nativeBridge.openBinding);

        // Deliberate suspend keeps the handle for reconnect instead of closing it.
        assertTrue(bridge.suspendForResume());
        assertFalse(bridge.isConnected());
        assertEquals(11L, nativeBridge.suspendHandle);
        assertEquals(0, nativeBridge.closeCount);
        assertEquals(11L, bridge.sessionHandle());

        assertTrue(bridge.attach(boundTicket("second", 6, binding), new byte[0]));
        assertTrue(bridge.isConnected());
        assertEquals(1, nativeBridge.reconnectCount);
        assertEquals(binding, nativeBridge.reconnectBinding);
        assertEquals(0, nativeBridge.closeCount);
    }

    @Test public void identicalPollReusesSurfacesUntilTheProjectionOrAttachmentChanges() throws Exception {
        RecordingNative nativeBridge = new RecordingNative();
        nativeBridge.surfacesReply = "{\"ok\":" + SNAPSHOT_WITH_SURFACES + "}";
        JniWorkSessionBridge bridge = new JniWorkSessionBridge(endpoint(), true, nativeBridge);
        assertTrue(bridge.attach(ticket(), new byte[]{1}));
        List<WorkSessionBridge.Surface> original = bridge.pollSurfaces();
        assertEquals(2, original.size());
        nativeBridge.surfacesReply = new String(nativeBridge.surfacesReply);
        assertTrue(original == bridge.pollSurfaces());
        nativeBridge.surfacesReply = nativeBridge.surfacesReply.replace("\"focused\":true", "\"focused\":false");
        assertFalse(bridge.pollSurfaces().get(0).focused);
        List<WorkSessionBridge.Surface> changed = bridge.pollSurfaces();
        assertFalse(original == changed);
        bridge.detach();
        assertTrue(bridge.attach(ticket(), new byte[]{1}));
        assertFalse(changed == bridge.pollSurfaces());
    }

    @Test public void teardownDuringMediaDrainDiscardsAudioAndClearsBorrowedVideo() throws Exception {
        RecordingNative nativeBridge = new RecordingNative();
        JniWorkSessionBridge bridge = new JniWorkSessionBridge(endpoint(), true, nativeBridge);
        assertTrue(bridge.attach(ticket(), new byte[]{1}));
        nativeBridge.drainVideoStatus = JniWorkSessionBridge.VIDEO_DRAIN_OK;
        nativeBridge.drainVideoMeta = new long[]{7, 9, 1, 1280, 720, 1, 1, 1, 1, 5, 1280, 720};
        assertNotNull(bridge.pollVideoFrame());
        byte[] video = nativeBridge.drainedVideo;
        nativeBridge.drainAudioReply = (1_000_000L << 16) | 4L;
        nativeBridge.onDrainAudio = bridge::detach;
        assertNull(bridge.pollAudioBlockWithDeadline());
        assertArrayEquals(new byte[5], video);
        for (short sample : nativeBridge.drainedAudio) assertEquals(0, sample);
    }

    @Test public void emptyDrainClearsTheWholePendingRangeEvenAfterAShorterFrame() throws Exception {
        RecordingNative nativeBridge = new RecordingNative();
        JniWorkSessionBridge bridge = new JniWorkSessionBridge(endpoint(), true, nativeBridge);
        assertTrue(bridge.attach(ticket(), new byte[]{1}));
        nativeBridge.drainVideoStatus = JniWorkSessionBridge.VIDEO_DRAIN_OK;
        nativeBridge.drainVideoMeta = new long[]{7, 9, 1, 1280, 720, 1, 1, 1, 1, 5, 1280, 720};
        nativeBridge.drainVideoPayload = new byte[]{1, 2, 3, 4, 5};
        assertNotNull(bridge.pollVideoFrame());
        byte[] buffer = nativeBridge.drainedVideo;
        nativeBridge.drainVideoPayload = new byte[]{6, 7};
        nativeBridge.drainVideoMeta[JniWorkSessionBridge.VIDEO_META_LENGTH] = 2;
        assertNotNull(bridge.pollVideoFrame());
        nativeBridge.drainVideoStatus = JniWorkSessionBridge.VIDEO_DRAIN_EMPTY;
        assertNull(bridge.pollVideoFrame());
        assertTrue(Arrays.equals(new byte[5], buffer));
        assertNull(bridge.pollVideoFrame());
        // A failed native write has no trustworthy length, even after an empty poll.
        Arrays.fill(buffer, (byte) 99);
        nativeBridge.drainVideoStatus = JniWorkSessionBridge.VIDEO_DRAIN_ERROR;
        assertNull(bridge.pollVideoFrame());
        assertTrue(Arrays.equals(new byte[5], buffer));
    }

    @Test public void videoBufferIsZeroedOnNeedBufferNonOkAndDetachAndRefusedInputIsRateLimited()
            throws Exception {
        RecordingNative nativeBridge = new RecordingNative();
        nativeBridge.surfacesReply = "{\"ok\":" + SNAPSHOT_WITH_SURFACES + "}";
        final long[] clockNs = {1_000_000_000L};
        JniWorkSessionBridge bridge = new JniWorkSessionBridge(endpoint(), true, nativeBridge, () -> clockNs[0]);
        assertTrue(bridge.attach(ticket(), new byte[]{1}));
        bridge.pollSurfaces();

        // Populate videoBuffer via NEED_BUFFER -> OK, then verify non-OK drain zeroes it.
        java.lang.reflect.Field videoBufField = JniWorkSessionBridge.class.getDeclaredField("videoBuffer");
        videoBufField.setAccessible(true);
        java.lang.reflect.Field audioBufField = JniWorkSessionBridge.class.getDeclaredField("audioBuffer");
        audioBufField.setAccessible(true);

        byte[] initial = new byte[]{7, 8, 9, 10};
        videoBufField.set(bridge, initial);
        nativeBridge.drainVideoStatus = JniWorkSessionBridge.VIDEO_DRAIN_EMPTY;
        assertNull(bridge.pollVideoFrame());
        for (byte b : initial) {
            assertEquals("Non-OK video drain must zero videoBuffer", 0, b);
        }

        // NEED_BUFFER must zero the old videoBuffer before replacing it.
        Arrays.fill(initial, (byte) 42);
        nativeBridge.drainVideoStatus = JniWorkSessionBridge.VIDEO_DRAIN_NEED_BUFFER;
        nativeBridge.drainVideoMeta = new long[]{
                7L, 9L, 1L, 1280L, 720L, 100L, 1L, 1L, 1L, 5L, 1280L, 720L
        };
        assertNull(bridge.pollVideoFrame());
        for (byte b : initial) {
            assertEquals("NEED_BUFFER must zero the previous videoBuffer before replacing", 0, b);
        }
        byte[] replaced = (byte[]) videoBufField.get(bridge);
        assertNotNull(replaced);
        assertEquals(5, replaced.length);

        // detach() must zero and null videoBuffer and zero audioBuffer.
        Arrays.fill(replaced, (byte) 99);
        short[] audioBuf = (short[]) audioBufField.get(bridge);
        Arrays.fill(audioBuf, (short) 1234);
        bridge.detach();
        for (byte b : replaced) {
            assertEquals("detach() must zero videoBuffer", 0, b);
        }
        assertNull("detach() must clear videoBuffer reference", videoBufField.get(bridge));
        for (short s : audioBuf) {
            assertEquals("detach() must zero audioBuffer", 0, s);
        }

        // Refused input events update the rate-limited timestamp without throwing.
        assertTrue(bridge.attach(ticket(), new byte[]{1}));
        bridge.pollSurfaces();
        nativeBridge.keyReply = false;
        nativeBridge.pointerReply = false;
        java.lang.reflect.Field lastLogField =
                JniWorkSessionBridge.class.getDeclaredField("lastInputRefusedLogNs");
        lastLogField.setAccessible(true);
        java.util.concurrent.atomic.AtomicLong lastLog =
                (java.util.concurrent.atomic.AtomicLong) lastLogField.get(bridge);
        bridge.sendKey(WorkSessionBridge.INPUT_DOWN, 0, 0x070004, 0, 0);
        assertEquals(1_000_000_000L, lastLog.get());
        clockNs[0] = 1_500_000_000L;
        bridge.sendPointer(WorkSessionBridge.INPUT_MOVE, 7, 9, 10f, 10f, 0, 0f);
        assertEquals("Refused input inside 2 s window must stay rate-limited",
                1_000_000_000L, lastLog.get());
        clockNs[0] = 3_500_000_000L;
        bridge.sendKey(WorkSessionBridge.INPUT_UP, 0, 0x070004, 0, 0);
        assertEquals("Refused input after 2 s window should log again",
                3_500_000_000L, lastLog.get());
    }

}
