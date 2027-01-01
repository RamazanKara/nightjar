/** Deterministic in-memory {@link WorkSessionBridge} for workstation JVM tests. */
package com.limelight.workstation;

import androidx.annotation.NonNull;

import com.limelight.nativeapi.NativeWorkstation;

import java.util.ArrayList;
import java.util.Arrays;
import java.util.Collections;
import java.util.List;

/** Records every native-transport call without touching TLS or hardware. */
public class WorkTestBridge implements WorkSessionBridge {
    boolean attachResult = true;
    boolean connected;
    int attachCount;
    int detachCount;
    int releaseInputCount;
    String attachedTicket;
    byte[] attachedCert;
    final List<PresentationMode> presentationModes = new ArrayList<>();
    final List<String> calls = new ArrayList<>();
    final List<int[]> keys = new ArrayList<>();
    final List<float[]> pointers = new ArrayList<>();
    final List<float[]> styluses = new ArrayList<>();
    final List<int[]> wheels = new ArrayList<>();
    final List<float[]> pens = new ArrayList<>();
    final List<String> capabilityCalls = new ArrayList<>();
    boolean windowFailing;
    boolean noWindowOpen;
    int openWindows;
    int windowShown;
    String noPicture;
    boolean inputHeldBack;
    int chosenWindows;
    String typingNote;
    final List<short[]> microphoneBlocks = new ArrayList<>();
    final List<String> fileBegins = new ArrayList<>();
    final List<String> clipboardFileBegins = new ArrayList<>();
    final List<List<ClipboardFileEntry>> copiedClipboardFiles = new ArrayList<>();
    final List<ClipboardFileOffer> incomingClipboardFileOffers = new ArrayList<>();
    long localClipboardFenceRevision;
    int noteLocalClipboardChangeCalls;
    final List<Long> resumedFiles = new ArrayList<>();
    final List<Long> cancelledFiles = new ArrayList<>();
    final List<FileEvent> fileEvents = new ArrayList<>();
    final List<String> videoPresentedCalls = new ArrayList<>();
    final List<String> videoBlankedCalls = new ArrayList<>();
    final List<String> focusCalls = new ArrayList<>();
    final List<String> inputBegins = new ArrayList<>();
    final List<Boolean> videoBegins = new ArrayList<>();
    final List<String[]> transportEvents = new ArrayList<>();
    boolean videoLive;
    boolean inputLive;
    boolean beginInputResult = true;
    boolean videoWorkspace;
    boolean negotiationInFlight;
    boolean lastKeyframeFlag;
    String lastTransportService;
    boolean confirmVideoPresentedResult = true;
    boolean beginResumeFileResult = true;
    boolean copyClipboardFilesResult = true;
    boolean copyClipboardFilesThrows;
    boolean prepareClipboardUploadResult = true;
    boolean clipboardFilesReadLive = true;
    boolean clipboardFilesWriteLive = true;
    boolean releaseInputResetsClipboard;
    int committedDownloadFd = -1;
    boolean requireCommittedDownloadFd;
    String lastDirectFileThread;
    String lastClipboardFileThread;
    String lastResumeFileThread;
    long lastPointerSurfaceId;
    long lastPointerIncarnation;
    long lastWheelSurfaceId;
    long lastWheelIncarnation;
    long lastPenSurfaceId;
    long lastPenIncarnation;
    boolean cancelDisconnectsTransport;
    int releasePenCount;
    int lastPenAction;
    int lastPenSurface;
    int lastPenButtons;
    int lastPenFlags;
    boolean reconnectResult;
    boolean reconnectSupported;
    boolean applyPresentationSwitchResult = true;
    int applyPresentationSwitchCount;
    String appliedPresentationScope;
    String appliedPresentationBinding;
    boolean suspendForResumeResult = true;
    int suspendCount;
    int reconnectCount;
    NativeWorkstation.AttachmentTicket reconnectedTicket;
    int lastWheelSurface;
    int lastWheelX;
    int lastWheelY;
    int lastWheelDx;
    int lastWheelDy;
    boolean copiedImage;
    int copiedImageWidth;
    int copiedImageHeight;
    byte[] copiedImageRgba;
    ClipboardImage incomingImage;
    int lastPointerAction;
    int lastPointerSurface;
    int lastStylusAction;
    int lastStylusSurface;
    int lastStylusButtons;
    boolean lastStylusEraser;
    List<Surface> surfaces = Collections.emptyList();

    @Override
    public boolean attach(@NonNull String ticket, @NonNull byte[] hostCertDer) {
        attachCount++;
        calls.add("attach");
        if (!attachResult) return false;
        attachedTicket = ticket;
        attachedCert = Arrays.copyOf(hostCertDer, hostCertDer.length);
        connected = true;
        return true;
    }

    @Override
    public void detach() {
        detachCount++;
        calls.add("detach");
        connected = false;
        attachedTicket = null;
    }

    @NonNull
    @Override
    public List<Surface> pollSurfaces() {
        calls.add("pollSurfaces");
        return surfaces;
    }

    @Override
    public void sendKey(int action, int androidKeyCode, int hidCode, int metaState,
                        long eventTimeMs) {
        calls.add("sendKey");
        keys.add(new int[]{action, androidKeyCode, hidCode, metaState});
    }

    @Override
    public void sendPointer(int action, int surfaceId, float x, float y, int buttons,
                            float pressure) {
        sendPointer(action, Integer.toUnsignedLong(surfaceId), 0L, x, y, buttons, pressure);
    }

    @Override
    public void sendPointer(int action, long surfaceId, long incarnation, float x, float y,
                            int buttons, float pressure) {
        calls.add("sendPointer");
        lastPointerAction = action;
        lastPointerSurface = (int) surfaceId;
        lastPointerSurfaceId = surfaceId;
        lastPointerIncarnation = incarnation;
        pointers.add(new float[]{action, (float) surfaceId, x, y, buttons, pressure});
    }

    @Override
    public void sendStylus(int action, int surfaceId, float x, float y, float pressure,
                           float tiltRadians, float orientationRadians, int buttons,
                           boolean eraser) {
        sendStylus(action, Integer.toUnsignedLong(surfaceId), 0L, x, y, pressure,
                tiltRadians, orientationRadians, buttons, eraser);
    }

    @Override
    public void sendStylus(int action, long surfaceId, long incarnation, float x, float y,
                           float pressure, float tiltRadians, float orientationRadians,
                           int buttons, boolean eraser) {
        calls.add("sendStylus");
        lastStylusAction = action;
        lastStylusSurface = (int) surfaceId;
        lastStylusButtons = buttons;
        lastStylusEraser = eraser;
        styluses.add(new float[]{action, (float) surfaceId, x, y, pressure, tiltRadians,
                orientationRadians, buttons, eraser ? 1f : 0f});
    }

    @Override
    public void sendWheel(int surfaceId, int x, int y, int dx, int dy) {
        sendWheel(Integer.toUnsignedLong(surfaceId), 0L, x, y, dx, dy);
    }

    @Override
    public void sendWheel(long surfaceId, long incarnation, int x, int y, int dx, int dy) {
        calls.add("sendWheel");
        lastWheelSurface = (int) surfaceId;
        lastWheelSurfaceId = surfaceId;
        lastWheelIncarnation = incarnation;
        lastWheelX = x;
        lastWheelY = y;
        lastWheelDx = dx;
        lastWheelDy = dy;
        wheels.add(new int[]{(int) surfaceId, x, y, dx, dy});
    }

    @Override
    public void sendPen(int action, int surfaceId, float x, float y, float pressure,
                        int tiltX, int tiltY, int buttons, int flags) {
        sendPen(action, Integer.toUnsignedLong(surfaceId), 0L, x, y, pressure,
                tiltX, tiltY, buttons, flags);
    }

    @Override
    public void sendPen(int action, long surfaceId, long incarnation, float x, float y,
                        float pressure, int tiltX, int tiltY, int buttons, int flags) {
        calls.add("sendPen");
        lastPenAction = action;
        lastPenSurface = (int) surfaceId;
        lastPenSurfaceId = surfaceId;
        lastPenIncarnation = incarnation;
        lastPenButtons = buttons;
        lastPenFlags = flags;
        pens.add(new float[]{action, (float) surfaceId, x, y, pressure, tiltX, tiltY, buttons,
                flags});
    }

    @Override
    public void releasePen() {
        calls.add("releasePen");
        releasePenCount++;
    }

    @Override
    public void setCapabilities(boolean securityKey, boolean wheelInput, boolean penInput,
                                boolean clipboardImage, boolean filesDownload, boolean fileCancel, boolean multiApp,
                                boolean microphone, boolean desktopPresentation,
                                boolean windowEnd, boolean tabletGranted) {
        calls.add("setCapabilities");
        capabilityCalls.add((securityKey ? 1 : 0) + "," + (wheelInput ? 1 : 0) + ","
                + (penInput ? 1 : 0) + "," + (clipboardImage ? 1 : 0) + ","
                + (filesDownload ? 1 : 0) + "," + (fileCancel ? 1 : 0) + "," + (multiApp ? 1 : 0) + ","
                + (microphone ? 1 : 0) + "," + (desktopPresentation ? 1 : 0) + ","
                + (windowEnd ? 1 : 0) + ","
                + (tabletGranted ? 1 : 0));
    }

    @Override
    public boolean supportsReconnect() {
        return reconnectSupported;
    }

    @Override
    public boolean reconnect(NativeWorkstation.AttachmentTicket ticket, byte[] hostCertDer) {
        calls.add("reconnect");
        reconnectCount++;
        reconnectedTicket = ticket;
        if (!reconnectResult) return false;
        connected = true;
        attachedTicket = ticket == null ? null : ticket.token;
        return true;
    }

    @Override
    public boolean applyConfirmedPresentationSwitch(
            NativeWorkstation.AttachmentTicket previousTicket,
            NativeWorkstation.AttachmentTicket ticket) {
        calls.add("applyConfirmedPresentationSwitch");
        applyPresentationSwitchCount++;
        if (!applyPresentationSwitchResult || ticket == null || !connected) return false;
        appliedPresentationScope = ticket.scope;
        appliedPresentationBinding = ticket.resumeBinding;
        return true;
    }

    @Override
    public boolean suspendForResume() {
        calls.add("suspendForResume");
        suspendCount++;
        if (!reconnectSupported || !suspendForResumeResult) return false;
        connected = false;
        attachedTicket = null;
        return true;
    }

    @Override
    public ClipboardImage pollClipboardImage() {
        ClipboardImage image = incomingImage;
        incomingImage = null;
        return image;
    }

    @Override
    public long noteLocalClipboardChange() {
        calls.add("noteLocalClipboardChange");
        noteLocalClipboardChangeCalls++;
        return localClipboardFenceRevision;
    }

    @Override
    public boolean copyClipboardImage(int width, int height, byte[] rgba) {
        calls.add("copyClipboardImage");
        copiedImage = true;
        copiedImageWidth = width;
        copiedImageHeight = height;
        copiedImageRgba = rgba == null ? null : rgba.clone();
        return true;
    }

    @Override
    public boolean sendMicrophonePcm(short[] pcm) {
        calls.add("sendMicrophonePcm");
        if (pcm != null) microphoneBlocks.add(pcm.clone());
        return true;
    }

    @Override
    public boolean beginDirectFile(long transferId, String direction, long share, long source,
                                   long version, long destination, long size, String sha256,
                                   long policyRevision, String stagingPath, String name) {
        calls.add("beginDirectFile");
        lastDirectFileThread = Thread.currentThread().getName();
        fileBegins.add(transferId + "|" + direction + "|" + share + "|" + source + "|"
                + version + "|" + destination + "|" + size + "|" + sha256 + "|"
                + policyRevision + "|" + stagingPath + "|" + name);
        return true;
    }

    @Override
    public boolean beginResumeFile(long transferId) {
        calls.add("beginResumeFile");
        lastResumeFileThread = Thread.currentThread().getName();
        resumedFiles.add(transferId);
        return beginResumeFileResult;
    }

    @Override
    public boolean cancelFile(long transferId) {
        calls.add("cancelFile");
        cancelledFiles.add(transferId);
        if (cancelDisconnectsTransport) {
            connected = false;
        }
        return true;
    }

    @Override
    public ClipboardFileOffer pollClipboardFileOffer() {
        return incomingClipboardFileOffers.isEmpty() ? null
                : incomingClipboardFileOffers.remove(0);
    }

    @Override
    public boolean copyClipboardFiles(@NonNull List<ClipboardFileEntry> entries) {
        calls.add("copyClipboardFiles");
        copiedClipboardFiles.add(new ArrayList<>(entries));
        if (copyClipboardFilesThrows) {
            throw new RuntimeException("clipboard file offer failed");
        }
        return copyClipboardFilesResult;
    }

    @Override
    public boolean prepareClipboardUpload(long transferId, long share, long source, long version,
                                          long destination, long size, @NonNull String sha256,
                                          @NonNull String stagingPath, @NonNull String name) {
        calls.add("prepareClipboardUpload");
        return prepareClipboardUploadResult;
    }

    @Override
    public boolean beginClipboardFile(long transferId, @NonNull String direction, long share,
                                      long source, long version, long destination, long size,
                                      @NonNull String sha256, @NonNull String stagingPath,
                                      @NonNull String name) {
        calls.add("beginClipboardFile");
        lastClipboardFileThread = Thread.currentThread().getName();
        clipboardFileBegins.add(transferId + "|" + direction + "|" + share + "|" + source + "|"
                + version + "|" + destination + "|" + size + "|" + sha256 + "|"
                + stagingPath + "|" + name);
        return true;
    }

    private long videoRequest;
    private long videoAnswer;

    @Override public ChannelResult beginPresentationVideo(boolean workspace, long request) {
        if (!beginVideo(workspace)) return ChannelResult.FAILED;
        videoRequest = request;
        return ChannelResult.STARTED;
    }

    @Override public long lastPresentationRequest() {
        return videoAnswer;
    }

    @Override
    public boolean beginVideo(boolean workspace) {
        videoRequest = 0;
        calls.add("beginVideo");
        videoBegins.add(workspace);
        return controlChannel("{\"op\":\"begin_video\",\"workspace\":" + workspace + "}");
    }

    @Override
    public boolean confirmVideoPresented(long surfaceId, long incarnation, long revision) {
        calls.add("confirmVideoPresented");
        videoPresentedCalls.add(surfaceId + ":" + incarnation + ":" + revision);
        return confirmVideoPresentedResult;
    }

    @Override
    public boolean videoSurfaceBlanked(long surfaceId, long incarnation) {
        calls.add("videoSurfaceBlanked");
        videoBlankedCalls.add(surfaceId + ":" + incarnation);
        return true;
    }

    @Override
    public boolean focusSurface(long surfaceId, long incarnation) {
        calls.add("focusSurface");
        focusCalls.add(surfaceId + ":" + incarnation);
        return true;
    }

    @Override
    public boolean beginInput(long surfaceId, long incarnation) {
        calls.add("beginInput");
        inputBegins.add(surfaceId + ":" + incarnation);
        return beginInputResult;
    }

    @Override
    public boolean isVideoLive() {
        return videoLive;
    }

    @Override
    public boolean usesWorkspaceVideo() {
        return true;
    }

    @Override
    public boolean isVideoWorkspace() {
        return videoWorkspace;
    }

    @Override
    public boolean isInputLive() {
        return inputLive;
    }

    @Override
    public boolean isClipboardFilesReadLive() {
        return clipboardFilesReadLive;
    }

    @Override
    public boolean isClipboardFilesWriteLive() {
        return clipboardFilesWriteLive;
    }

    @Override
    public int takeCommittedDownloadFd(long transferId) {
        int fd = committedDownloadFd;
        committedDownloadFd = -1;
        return fd;
    }

    @Override
    public boolean requiresCommittedDownloadFd() {
        return requireCommittedDownloadFd;
    }

    @Override
    public boolean isNegotiationInFlight() {
        return negotiationInFlight;
    }

    @Override
    public boolean isNoWindowOpen() {
        return noWindowOpen;
    }

    @Override
    public int openWindows() {
        return openWindows;
    }

    @Override
    public int windowShown() {
        return windowShown;
    }

    @Override
    public String noPicture() {
        return noPicture;
    }

    @Override
    public boolean isInputHeldBack() {
        return inputHeldBack;
    }

    @Override
    public boolean chooseWindow() {
        chosenWindows++;
        inputHeldBack = false;
        return true;
    }

    @Override
    public String typingNote() {
        return typingNote;
    }

    @Override
    public boolean takeWindowFailing() {
        boolean failing = windowFailing;
        windowFailing = false;
        return failing;
    }

    @Override
    public boolean lastRequestKeyframe() {
        return lastKeyframeFlag;
    }

    @Override
    public String pollTransportEvent() {
        if (transportEvents.isEmpty()) return null;
        String[] next = transportEvents.remove(0);
        lastTransportService = next.length > 1 ? next[1] : null;
        videoAnswer = 0;
        if ("video".equals(lastTransportService)) {
            videoAnswer = videoRequest;
            videoRequest = 0;
        }
        return next[0];
    }

    @Override
    public String lastPollService() {
        return lastTransportService;
    }

    @Override
    public FileEvent pollFileEvent() {
        return fileEvents.isEmpty() ? null : fileEvents.remove(0);
    }

    @Override
    public void releaseInput() {
        inputLive = false;
        releaseInputCount++;
        calls.add("releaseInput");
        if (releaseInputResetsClipboard) {
            clipboardFilesReadLive = false;
            clipboardFilesWriteLive = false;
        }
    }

    @Override
    public void setPresentationMode(@NonNull PresentationMode mode) {
        calls.add("setPresentationMode");
        presentationModes.add(mode);
    }

    @Override
    public boolean isConnected() {
        return connected;
    }

    void forgetAttached() {
        connected = false;
        attachedTicket = null;
    }
}
